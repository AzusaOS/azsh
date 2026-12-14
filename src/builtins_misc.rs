//! More builtins: `alias`, `unalias`, `getopts`, `pushd`, `popd`, `dirs`,
//! `help`, `enable`, `caller`, `logout`; and what runs the `time`,
//! `select` and `coproc` commands.

use std::collections::HashSet;
use std::time::Duration;

use crate::ast::{Command, Pipeline};
use crate::parser::Aliases;
use crate::shell::{Exec, Shell, lossy};
use crate::sys;

/// State of the builtins of this module, kept in the shell.
#[derive(Debug, Default)]
pub struct MiscState {
    /// `alias` definitions.
    pub aliases: Aliases,
    /// `pushd`'s stack, without the current directory (which is entry 0
    /// for `dirs`): the most recent first.
    pub dirstack: Vec<Vec<u8>>,
    /// Builtins turned off with `enable -n`.
    pub disabled: HashSet<Vec<u8>>,
    /// `getopts`: the position in the current bundle of options.
    pub getopts_char: usize,
    /// `getopts`: the `OPTIND` it set last, to see a reset.
    pub getopts_optind: usize,
    /// Running a `-c` string (for error messages).
    pub command_string: bool,
    /// Reading commands from standard input (`s` in `$-`).
    pub stdin_commands: bool,
}

fn out(s: &[u8]) -> i32 {
    match sys::write_all(1, s) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

/// Quotes a value the way bash shows it in `alias` and `set` output:
/// single quotes, `'` as `'\''`.
pub fn single_quote(v: &[u8]) -> Vec<u8> {
    let mut q = vec![b'\''];
    for &c in v {
        if c == b'\'' {
            q.extend_from_slice(b"'\\''");
        } else {
            q.push(c);
        }
    }
    q.push(b'\'');
    q
}

// ---- alias ----------------------------------------------------------------

pub(crate) fn set_alias(sh: &mut Shell, name: &[u8], value: &[u8]) {
    if sh
        .misc
        .aliases
        .insert(name.to_vec(), value.to_vec())
        .is_none()
    {
        sh.specials.alias_order.push(name.to_vec());
    }
}

fn alias_line(name: &[u8], value: &[u8]) -> Vec<u8> {
    let mut l = b"alias ".to_vec();
    l.extend_from_slice(name);
    l.push(b'=');
    l.extend_from_slice(&single_quote(value));
    l.push(b'\n');
    l
}

pub(crate) fn valid_alias_name(n: &[u8]) -> bool {
    !n.is_empty()
        && n.iter().all(|&c| {
            !matches!(
                c,
                b'/' | b'$'
                    | b'`'
                    | b'='
                    | b'\''
                    | b'"'
                    | b'\\'
                    | b' '
                    | b'\t'
                    | b'\n'
                    | b';'
                    | b'&'
                    | b'|'
                    | b'<'
                    | b'>'
                    | b'('
                    | b')'
            )
        })
}

/// `alias [-p] [name[=value] ...]`
pub fn alias(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut args = &a[1..];
    let mut print_all = args.is_empty();
    while let Some(o) = args.first() {
        match o.as_slice() {
            b"-p" => print_all = true,
            b"--" => {
                args = &args[1..];
                break;
            }
            o if o.starts_with(b"-") && o.len() > 1 => {
                sh.error(format!("alias: {}: invalid option", lossy(o)));
                crate::builtins::usage("alias: usage: alias [-p] [name[=value] ... ]");
                return Ok(2);
            }
            _ => break,
        }
        args = &args[1..];
    }
    let mut buf = Vec::new();
    if print_all {
        let mut list: Vec<_> = sh.misc.aliases.iter().collect();
        list.sort();
        for (k, v) in list {
            buf.extend_from_slice(&alias_line(k, v));
        }
    }
    let mut status = 0;
    for arg in args {
        match arg.iter().position(|&b| b == b'=') {
            Some(i) if i > 0 => {
                let (name, value) = (&arg[..i], &arg[i + 1..]);
                if !valid_alias_name(name) {
                    sh.error(format!("alias: `{}': invalid alias name", lossy(name)));
                    status = 1;
                    continue;
                }
                set_alias(sh, name, value);
            }
            _ => match sh.misc.aliases.get(arg.as_slice()) {
                Some(v) => buf.extend_from_slice(&alias_line(arg, v)),
                None => {
                    sh.error(format!("alias: {}: not found", lossy(arg)));
                    status = 1;
                }
            },
        }
    }
    out(&buf);
    Ok(status)
}

/// `unalias [-a] name ...`
pub fn unalias(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut args = &a[1..];
    if let Some(o) = args.first() {
        match o.as_slice() {
            b"-a" => {
                sh.misc.aliases.clear();
                sh.specials.alias_order.clear();
                return Ok(0);
            }
            b"--" => args = &args[1..],
            o if o.starts_with(b"-") && o.len() > 1 => {
                sh.error(format!("unalias: {}: invalid option", lossy(o)));
                crate::builtins::usage("unalias: usage: unalias [-a] name [name ...]");
                return Ok(2);
            }
            _ => {}
        }
    }
    if args.is_empty() {
        crate::builtins::usage("unalias: usage: unalias [-a] name [name ...]");
        return Ok(2);
    }
    let mut status = 0;
    for name in args {
        if sh.misc.aliases.remove(name.as_slice()).is_none() {
            sh.error(format!("unalias: {}: not found", lossy(name)));
            status = 1;
        } else {
            sh.specials.alias_order.retain(|key| key != name);
        }
    }
    Ok(status)
}

// ---- getopts --------------------------------------------------------------

/// `getopts optstring name [arg ...]`
pub fn getopts(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let a = match a.get(1).map(Vec::as_slice) {
        Some(b"--") => &a[1..],
        Some([b'-', c, ..]) => {
            sh.error(format!("getopts: -{}: invalid option", *c as char));
            crate::builtins::usage("getopts: usage: getopts optstring name [arg ...]");
            return Ok(2);
        }
        _ => a,
    };
    if a.len() < 3 {
        crate::builtins::usage("getopts: usage: getopts optstring name [arg ...]");
        return Ok(2);
    }
    let optstring = a[1].clone();
    let name = a[2].clone();
    let args: Vec<Vec<u8>> = if a.len() > 3 {
        a[3..].to_vec()
    } else {
        sh.positional.clone()
    };
    let (silent, spec) = match optstring.strip_prefix(b":") {
        Some(s) => (true, s.to_vec()),
        None => (false, optstring.clone()),
    };
    let opterr = sh.vars.get(b"OPTERR") != Some(b"0");
    let mut optind = sh
        .vars
        .get(b"OPTIND")
        .and_then(|v| std::str::from_utf8(v).ok()?.trim().parse::<i64>().ok())
        .unwrap_or(1)
        .max(1) as usize;
    // A reset of OPTIND, or arguments shifted away under getopts.
    if optind != sh.misc.getopts_optind
        || args
            .get(optind - 1)
            .is_none_or(|a| sh.misc.getopts_char >= a.len())
    {
        sh.misc.getopts_char = 0;
    }
    let me = sh.arg0.clone();
    let finish = |sh: &mut Shell, optind: usize, opt: &[u8], optarg: Option<Vec<u8>>| -> Exec {
        sh.misc.getopts_optind = optind;
        let at = sh.misc.getopts_char;
        sh.set_var(b"OPTIND", optind.to_string())?;
        sh.misc.getopts_char = at;
        match optarg {
            // A read-only OPTARG is reported; the option is still set.
            Some(v) => {
                if let Err(crate::shell::Flow::Exit(n)) = sh.set_var(b"OPTARG", v) {
                    return Err(crate::shell::Flow::Exit(n));
                }
            }
            None if opt == b"?" => sh.vars.remove_transient(b"OPTARG"),
            None => {
                let target = sh.vars.resolve(b"OPTARG").to_vec();
                let var = sh.vars.entry(&target);
                if var.readonly {
                    sh.error("OPTARG: readonly variable");
                } else {
                    var.value = None;
                }
            }
        }
        if !crate::parser::is_name(&name) {
            sh.error(format!(
                "getopts: `{}': not a valid identifier",
                lossy(&name)
            ));
            return Ok(1);
        }
        sh.assigning_builtin("getopts", |sh| sh.set_var(&name, opt.to_vec()))?;
        Ok(0)
    };
    if sh.misc.getopts_char == 0 {
        let arg = match args.get(optind - 1) {
            Some(arg) if arg.len() > 1 && arg[0] == b'-' => arg,
            _ => {
                finish(sh, optind, b"?", None)?;
                return Ok(1);
            }
        };
        if arg == b"--" {
            finish(sh, optind + 1, b"?", None)?;
            return Ok(1);
        }
        sh.misc.getopts_char = 1;
    }
    let arg = args[optind - 1].clone();
    let c = arg[sh.misc.getopts_char];
    sh.misc.getopts_char += 1;
    let rest_start = sh.misc.getopts_char;
    if sh.misc.getopts_char >= arg.len() {
        optind += 1;
        sh.misc.getopts_char = 0;
    }
    let pos = spec.iter().position(|&s| s == c).filter(|_| c != b':');
    let Some(pos) = pos else {
        if silent {
            return finish(sh, optind, b"?", Some(vec![c]));
        }
        if opterr {
            let _ = sys::write_all(
                2,
                format!("{}: illegal option -- {}\n", lossy(&me), c as char).as_bytes(),
            );
        }
        return finish(sh, optind, b"?", None);
    };
    if spec.get(pos + 1) == Some(&b':') {
        if sh.misc.getopts_char != 0 {
            let v = arg[rest_start..].to_vec();
            sh.misc.getopts_char = 0;
            return finish(sh, optind + 1, &[c], Some(v));
        }
        if let Some(v) = args.get(optind - 1) {
            let v = v.clone();
            return finish(sh, optind + 1, &[c], Some(v));
        }
        if silent {
            return finish(sh, optind, b":", Some(vec![c]));
        }
        if opterr {
            let _ = sys::write_all(
                2,
                format!(
                    "{}: option requires an argument -- {}\n",
                    lossy(&me),
                    c as char
                )
                .as_bytes(),
            );
        }
        return finish(sh, optind, b"?", None);
    }
    finish(sh, optind, &[c], None)
}

// ---- directory stack -------------------------------------------------------

fn home_tilde(sh: &Shell, d: &[u8]) -> Vec<u8> {
    if let Some(home) = sh.vars.get(b"HOME")
        && !home.is_empty()
        && home != b"/"
        && d.starts_with(home)
        && (d.len() == home.len() || d[home.len()] == b'/')
    {
        let mut s = b"~".to_vec();
        s.extend_from_slice(&d[home.len()..]);
        return s;
    }
    d.to_vec()
}

/// The current directory, as `dirs` shows it first.
pub fn current_dir(sh: &Shell) -> Vec<u8> {
    match sh.vars.get(b"PWD") {
        Some(p) if !p.is_empty() => p.to_vec(),
        _ => sys::getcwd().unwrap_or_else(|_| b".".to_vec()),
    }
}

/// The whole stack, the current directory first.
fn full_stack(sh: &Shell) -> Vec<Vec<u8>> {
    let mut v = vec![current_dir(sh)];
    v.extend(sh.misc.dirstack.iter().cloned());
    v
}

/// Parses `+N`/`-N` into an index of the full stack of `len` entries.
fn stack_index(arg: &[u8], len: usize) -> Option<Result<usize, ()>> {
    let (from_left, digits) = match arg.first() {
        Some(b'+') => (true, &arg[1..]),
        Some(b'-') => (false, &arg[1..]),
        _ => return None,
    };
    let n: usize = std::str::from_utf8(digits).ok()?.parse().ok()?;
    if n >= len {
        return Some(Err(()));
    }
    Some(Ok(if from_left { n } else { len - 1 - n }))
}

/// `~N`, `~+N` and `~-N`: entry `N` of the directory stack, `None`
/// when `user` is not of that form, `Some(None)` when it is out of range.
pub fn stack_tilde(sh: &Shell, user: &[u8]) -> Option<Option<Vec<u8>>> {
    let arg = match user.first() {
        Some(b'+' | b'-') => user.to_vec(),
        Some(c) if c.is_ascii_digit() => [b"+", user].concat(),
        _ => return None,
    };
    if arg.len() < 2 || !arg[1..].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let stack = full_stack(sh);
    match stack_index(&arg, stack.len()) {
        Some(Ok(i)) => Some(Some(stack[i].clone())),
        _ => Some(None),
    }
}

fn print_stack(sh: &Shell, long: bool, per_line: bool, numbered: bool) -> i32 {
    let mut buf = Vec::new();
    for (i, d) in full_stack(sh).iter().enumerate() {
        let shown = if long { d.clone() } else { home_tilde(sh, d) };
        if numbered {
            buf.extend_from_slice(format!("{i:2}  ").as_bytes());
            buf.extend_from_slice(&shown);
            buf.push(b'\n');
        } else if per_line {
            buf.extend_from_slice(&shown);
            buf.push(b'\n');
        } else {
            if i > 0 {
                buf.push(b' ');
            }
            buf.extend_from_slice(&shown);
        }
    }
    if !numbered && !per_line {
        buf.push(b'\n');
    }
    out(&buf)
}

fn stack_range_error(sh: &Shell, name: &str, arg: &[u8]) -> Exec {
    if sh.misc.dirstack.is_empty() {
        sh.error(format!("{name}: directory stack empty"));
    } else {
        let shown = if name == "dirs" { &arg[1..] } else { arg };
        sh.error(format!(
            "{name}: {}: directory stack index out of range",
            lossy(shown)
        ));
    }
    Ok(1)
}

fn stack_arg_error(sh: &Shell, name: &str, arg: &[u8]) -> Exec {
    let what = if matches!(arg.first(), Some(b'-' | b'+')) {
        "number"
    } else if name == "dirs" {
        "option"
    } else {
        "argument"
    };
    sh.error(format!("{name}: {}: invalid {what}", lossy(arg)));
    crate::builtins::usage(match name {
        "dirs" => "dirs: usage: dirs [-clpv] [+N] [-N]",
        "pushd" => "pushd: usage: pushd [-n] [+N | -N | dir]",
        _ => "popd: usage: popd [-n] [+N | -N]",
    });
    Ok(2)
}

/// `dirs [-clpv] [+N] [-N]`
pub fn dirs(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let (mut long, mut per_line, mut numbered, mut clear) = (false, false, false, false);
    let mut which = None;
    for arg in &a[1..] {
        match arg.as_slice() {
            b"--" => break,
            b"-c" => clear = true,
            b"-l" => long = true,
            b"-p" => per_line = true,
            b"-v" => {
                per_line = true;
                numbered = true;
            }
            _ => match stack_index(arg, sh.misc.dirstack.len() + 1) {
                Some(r) => which = Some((arg, r)),
                None => return stack_arg_error(sh, "dirs", arg),
            },
        }
    }
    if clear {
        sh.misc.dirstack.clear();
        return Ok(0);
    }
    if let Some((arg, r)) = which {
        let Ok(i) = r else {
            return stack_range_error(sh, "dirs", arg);
        };
        let d = &full_stack(sh)[i];
        let mut shown = if numbered {
            format!("{i:2}  ").into_bytes()
        } else {
            Vec::new()
        };
        shown.extend(if long { d.clone() } else { home_tilde(sh, d) });
        shown.push(b'\n');
        return Ok(out(&shown));
    }
    Ok(print_stack(sh, long, per_line, numbered))
}

/// Changes to `dir` as `cd` does (no `CDPATH`, no output).
fn chdir_quiet(sh: &mut Shell, who: &str, dir: &[u8]) -> Exec {
    let physical = sh.opts.physical;
    crate::builtins::change_dir_as(sh, who, dir, physical, false)
}

/// `pushd [-n] [+N | -N | dir]`
pub fn pushd(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut no_cd = false;
    let mut rotation = None;
    let mut i = 1;
    while let Some(arg) = a.get(i) {
        match arg.as_slice() {
            b"-n" => no_cd = true,
            b"--" => {
                i += 1;
                break;
            }
            b"-" => break,
            [b'+' | b'-', ..] => match stack_index(arg, sh.misc.dirstack.len() + 1) {
                Some(Ok(index)) => rotation = Some(index),
                Some(Err(())) => return stack_range_error(sh, "pushd", arg),
                None => return stack_arg_error(sh, "pushd", arg),
            },
            _ => break,
        }
        i += 1;
    }
    if let Some(index) = rotation {
        let mut full = full_stack(sh);
        full.rotate_left(index);
        // The new top leaves the stack even if changing directory fails.
        sh.misc.dirstack = full[1..].to_vec();
        if no_cd {
            return Ok(0);
        }
        if index != 0 && chdir_quiet(sh, "pushd", &full[0])? != 0 {
            return Ok(1);
        }
        return Ok(print_stack(sh, false, false, false));
    }
    match &a[i..] {
        [] if no_cd => return Ok(0),
        [] if sh.misc.dirstack.is_empty() => {
            sh.error("pushd: no other directory");
            return Ok(1);
        }
        [] => {
            // Swaps the top two; as bash, the current directory takes
            // the place of the other even if the cd fails.
            let cur = current_dir(sh);
            let top = std::mem::replace(&mut sh.misc.dirstack[0], cur);
            if chdir_quiet(sh, "pushd", &top)? != 0 {
                return Ok(1);
            }
        }
        [dir] if no_cd => sh.misc.dirstack.insert(0, dir.clone()),
        [dir] => {
            let cur = current_dir(sh);
            let status = if dir == b"-" {
                let Some(old) = sh.vars.get(b"OLDPWD").map(<[u8]>::to_vec) else {
                    sh.error("pushd: OLDPWD not set");
                    return Ok(1);
                };
                crate::builtins::change_dir_as(sh, "pushd", &old, sh.opts.physical, true)?
            } else {
                chdir_quiet(sh, "pushd", dir)?
            };
            if status != 0 {
                return Ok(status);
            }
            sh.misc.dirstack.insert(0, cur);
        }
        _ => {
            sh.error("pushd: too many arguments");
            return Ok(1);
        }
    }
    Ok(print_stack(sh, false, false, false))
}

/// `popd [-n] [+N | -N]`
pub fn popd(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut no_cd = false;
    let mut which = None;
    let len = sh.misc.dirstack.len() + 1;
    for arg in &a[1..] {
        match arg.as_slice() {
            b"--" => break,
            b"-n" => no_cd = true,
            _ => match stack_index(arg, len) {
                Some(Ok(i)) => which = Some(i),
                Some(Err(())) => return stack_range_error(sh, "popd", arg),
                None => return stack_arg_error(sh, "popd", arg),
            },
        }
    }
    if sh.misc.dirstack.is_empty() {
        sh.error("popd: directory stack empty");
        return Ok(1);
    }
    match which.unwrap_or(0) {
        0 if no_cd => {
            sh.misc.dirstack.remove(0);
        }
        0 => {
            let top = sh.misc.dirstack[0].clone();
            if chdir_quiet(sh, "popd", &top)? != 0 {
                return Ok(1);
            }
            sh.misc.dirstack.remove(0);
        }
        i => {
            sh.misc.dirstack.remove(i - 1);
        }
    }
    Ok(print_stack(sh, false, false, false))
}

// ---- help, enable, caller, logout -----------------------------------------

/// `help [-dms] [pattern ...]`: the texts of [`crate::help`].
pub fn help(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let (mut short, mut desc, mut man) = (false, false, false);
    let mut pats = Vec::new();
    let mut opts_done = false;
    for arg in &a[1..] {
        if !opts_done && arg.len() > 1 && arg[0] == b'-' {
            if arg == b"--" {
                opts_done = true;
                continue;
            }
            for &c in &arg[1..] {
                match c {
                    b's' => short = true,
                    b'd' => desc = true,
                    b'm' => man = true,
                    _ => {
                        sh.error(format!("help: -{}: invalid option", c as char));
                        crate::builtins::usage("help: usage: help [-dms] [pattern ...]");
                        return Ok(2);
                    }
                }
            }
            continue;
        }
        opts_done = true;
        pats.push(arg.clone());
    }
    let topics = crate::help::TOPICS;
    let mut buf = String::new();
    if pats.is_empty() {
        buf.push_str(&format!(
            "azsh, version {}\n\
             These commands are built into the shell. `help NAME' describes NAME;\n\
             `help -m NAME' shows it as a manual page, `help -s NAME' its usage.\n\n",
            crate::VERSION
        ));
        let width = topics.iter().map(|t| t.name.len()).max().unwrap_or(0);
        for t in topics {
            buf.push_str(&format!("  {:width$}  {}\n", t.name, t.summary));
        }
        return Ok(out(buf.as_bytes()));
    }
    let mut status = 0;
    let mut first = true;
    for p in &pats {
        let hits: Vec<_> = topics
            .iter()
            .filter(|t| crate::glob::matches(p, t.name.as_bytes()))
            .collect();
        if hits.is_empty() {
            sh.error(format!(
                "help: no help topics match `{}'.  Try `help help' or `man -k {}' or `info {}'.",
                lossy(p),
                lossy(p),
                lossy(p)
            ));
            status = 1;
            continue;
        }
        for t in hits {
            if short {
                buf.push_str(&format!("{}: {}\n", t.name, t.synopsis));
            } else if desc {
                buf.push_str(&format!("{} - {}\n", t.name, t.summary));
            } else {
                if !first {
                    buf.push('\n');
                }
                buf.push_str(&if man {
                    crate::help::manual(t)
                } else {
                    crate::help::page(t)
                });
            }
            first = false;
        }
    }
    if out(buf.as_bytes()) != 0 {
        status = 1;
    }
    Ok(status)
}

/// `enable [-a] [-n] [-p] [-s] [name ...]`
pub fn enable(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let (mut all, mut disable, mut special_only) = (false, false, false);
    let mut names = Vec::new();
    const USAGE: &str = "enable: usage: enable [-a] [-dnps] [-f filename] [name ...]";
    let mut args = a[1..].iter();
    while let Some(arg) = args.next() {
        if names.is_empty() && arg == b"--" {
            names.extend(args.cloned());
            break;
        }
        if arg.len() > 1 && arg[0] == b'-' && names.is_empty() {
            for (k, &c) in arg.iter().enumerate().skip(1) {
                match c {
                    b'a' => all = true,
                    b'n' => disable = true,
                    b'p' => {}
                    b's' => special_only = true,
                    // As a bash built without loadable builtins.
                    b'f' => {
                        if k + 1 == arg.len() && args.next().is_none() {
                            sh.error("enable: -f: option requires an argument");
                            crate::builtins::usage(USAGE);
                            return Ok(2);
                        }
                        sh.error("enable: dynamic loading not available");
                        return Ok(2);
                    }
                    b'd' => {
                        crate::builtins::usage(USAGE);
                        return Ok(2);
                    }
                    _ => {
                        sh.error(format!("enable: -{}: invalid option", c as char));
                        crate::builtins::usage(USAGE);
                        return Ok(2);
                    }
                }
            }
        } else {
            names.push(arg.clone());
        }
    }
    if names.is_empty() {
        let mut buf = Vec::new();
        for n in crate::builtins::NAMES {
            let nb = n.as_bytes();
            if special_only
                && crate::builtins::special(nb).is_none()
                && !matches!(*n, "exec" | "source" | "times")
            {
                continue;
            }
            let off = sh.misc.disabled.contains(nb);
            if !(all || off == disable) {
                continue;
            }
            buf.extend_from_slice(if off { b"enable -n " } else { b"enable " });
            buf.extend_from_slice(nb);
            buf.push(b'\n');
        }
        return Ok(out(&buf));
    }
    let mut status = 0;
    for n in names {
        if !crate::builtins::NAMES
            .iter()
            .any(|b| b.as_bytes() == n.as_slice())
        {
            sh.error(format!("enable: {}: not a shell builtin", lossy(&n)));
            status = 1;
            continue;
        }
        if disable {
            sh.misc.disabled.insert(n);
        } else if sh.opts.restricted {
            sh.error("enable: restricted");
            status = 1;
        } else {
            sh.misc.disabled.remove(&n);
        }
    }
    Ok(status)
}

/// `caller [expr]`: `line file` of the current call, or `line function
/// file` of frame `expr`.
pub fn caller(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let funcs = sh.call_stack(b"FUNCNAME");
    let lines = sh.call_stack(b"BASH_LINENO");
    let sources = sh.call_stack(b"BASH_SOURCE");
    if funcs.is_empty() {
        return Ok(1);
    }
    let file = |i: usize| -> Vec<u8> {
        match sources.get(i) {
            Some(s) if !s.is_empty() => s.clone(),
            _ => b"NULL".to_vec(),
        }
    };
    let line = |i: usize| lines.get(i).cloned().unwrap_or_else(|| b"0".to_vec());
    let mut buf = Vec::new();
    let arg = match a.get(1).map(Vec::as_slice) {
        Some(b"--") => a.get(2),
        Some([b'-', c, ..]) => {
            sh.error(format!("caller: -{}: invalid option", *c as char));
            crate::builtins::usage("caller: usage: caller [expr]");
            return Ok(2);
        }
        _ => a.get(1),
    };
    match arg {
        None => {
            buf.extend_from_slice(&line(0));
            buf.push(b' ');
            buf.extend_from_slice(&file(1));
        }
        Some(n) => {
            let Some(n) = std::str::from_utf8(n)
                .ok()
                .and_then(|s| s.trim().parse::<i64>().ok())
            else {
                sh.error(format!("caller: {}: invalid number", lossy(n)));
                crate::builtins::usage("caller: usage: caller [expr]");
                return Ok(2);
            };
            let Ok(n) = usize::try_from(n) else {
                return Ok(1);
            };
            let Some(f) = n.checked_add(1).and_then(|i| funcs.get(i)) else {
                return Ok(1);
            };
            buf.extend_from_slice(&line(n));
            buf.push(b' ');
            buf.extend_from_slice(f);
            buf.push(b' ');
            // As bash: with no file (`-c`), `$0`.
            match sources.get(n + 1) {
                Some(s) if !s.is_empty() => buf.extend_from_slice(s),
                _ => buf.extend_from_slice(&sh.arg0),
            }
        }
    }
    buf.push(b'\n');
    Ok(out(&buf))
}

/// `logout [n]`
pub fn logout(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if !sh.shopt.login_shell && !sh.arg0.starts_with(b"-") {
        sh.error("logout: not login shell: use `exit'");
        return Ok(1);
    }
    crate::builtins::special(b"exit").map_or(Ok(0), |f| f(sh, a))
}

// ---- select ---------------------------------------------------------------

fn number_len(n: usize) -> usize {
    n.to_string().len()
}

/// The menu `select` shows, laid out in columns as bash does.
pub fn select_menu(items: &[Vec<u8>], columns: usize) -> Vec<u8> {
    let len = items.len();
    let indices_len = number_len(len);
    let max_elem = items.iter().map(|i| displen(i)).max().unwrap_or(0) + indices_len + 2 + 2;
    let mut cols = (columns / max_elem).max(1);
    let mut rows = len / cols + usize::from(!len.is_multiple_of(cols));
    cols = len / rows + usize::from(!len.is_multiple_of(rows));
    if rows == 1 {
        rows = cols;
    }
    let first_len = number_len(rows);
    let mut buf = Vec::new();
    for row in 0..rows {
        let mut ind = row;
        let mut pos = 0;
        loop {
            let width = if pos == 0 { first_len } else { indices_len };
            buf.extend_from_slice(format!("{:>width$}) ", ind + 1).as_bytes());
            buf.extend_from_slice(&items[ind]);
            let elem_len = displen(&items[ind]) + width + 2;
            ind += rows;
            if ind >= len {
                break;
            }
            // Pad to the next column with tabs, then spaces.
            let (mut from, to) = (pos + elem_len, pos + max_elem);
            while from < to {
                if to / 8 > from / 8 {
                    buf.push(b'\t');
                    from += 8 - from % 8;
                } else {
                    buf.push(b' ');
                    from += 1;
                }
            }
            pos += max_elem;
        }
        buf.push(b'\n');
    }
    buf
}

/// Display width: characters, counting UTF-8 sequences once.
fn displen(s: &[u8]) -> usize {
    s.iter().filter(|&&b| b & 0xc0 != 0x80).count()
}

// ---- time -----------------------------------------------------------------

/// User and system time of the shell and its waited-for children.
fn cpu_times() -> (Duration, Duration) {
    let mut total = (Duration::ZERO, Duration::ZERO);
    for who in [0isize, -1] {
        let mut ru = [0isize; 18];
        // SAFETY: getrusage writes one `struct rusage` (18 longs) to `ru`.
        if unsafe { oscall::raw::linux::syscall!(GETRUSAGE, who, ru.as_mut_ptr()) }.is_ok() {
            let tv = |s: isize, us: isize| {
                Duration::from_secs(s.max(0) as u64) + Duration::from_micros(us.max(0) as u64)
            };
            total.0 += tv(ru[0], ru[1]);
            total.1 += tv(ru[2], ru[3]);
        }
    }
    total
}

/// The monotonic clock.
pub fn monotonic_now() -> Duration {
    oscall::time::Clock::Monotonic
        .now()
        .unwrap_or(Duration::ZERO)
}

/// Formats seconds as bash's `time` does: `prec` decimals (rounded to
/// the millisecond, then cut), `long` as `XmY.YYYs`.
fn fmt_secs(d: Duration, prec: usize, long: bool) -> String {
    let mut ms = (d.as_micros() + 500) / 1000;
    let mut s = String::new();
    let mut secs = ms / 1000;
    ms %= 1000;
    if long {
        s.push_str(&format!("{}m", secs / 60));
        secs %= 60;
    }
    s.push_str(&secs.to_string());
    if prec > 0 {
        s.push('.');
        let frac = format!("{ms:03}");
        s.push_str(&frac[..prec]);
    }
    if long {
        s.push('s');
    }
    s
}

/// Expands a `TIMEFORMAT`. `None` on an invalid format character.
fn time_format(fmt: &[u8], real: Duration, user: Duration, sys: Duration) -> Result<Vec<u8>, u8> {
    let mut o = Vec::new();
    let mut i = 0;
    while i < fmt.len() {
        let c = fmt[i];
        i += 1;
        if c != b'%' {
            o.push(c);
            continue;
        }
        if fmt.get(i) == Some(&b'%') {
            o.push(b'%');
            i += 1;
            continue;
        }
        let mut prec = 3;
        let mut long = false;
        if let Some(d @ b'0'..=b'9') = fmt.get(i) {
            prec = usize::from(d - b'0').min(3);
            i += 1;
        }
        if fmt.get(i) == Some(&b'l') {
            long = true;
            i += 1;
        }
        let Some(&k) = fmt.get(i) else {
            o.push(b'%');
            break;
        };
        i += 1;
        let text = match k {
            b'R' => fmt_secs(real, prec, long),
            b'U' => fmt_secs(user, prec, long),
            b'S' => fmt_secs(sys, prec, long),
            b'P' => {
                let r = real.as_micros().max(1);
                let pct = (user + sys).as_micros() * 10000 / r;
                format!("{}.{:02}", pct / 100, pct % 100)
            }
            other => return Err(other),
        };
        o.extend_from_slice(text.as_bytes());
    }
    Ok(o)
}

/// Runs `time [-p] pipeline`.
pub fn time_pipeline(sh: &mut Shell, posix: bool, pl: Option<&Pipeline>) -> Exec {
    // `time ( ... ) 2>file`: bash times a lone subshell inside it, after
    // its redirections, so they apply to the report too.
    if let Some(p) = pl
        && !p.negate
        && let [crate::ast::Command::Compound(c, redirs)] = p.commands.as_slice()
        && matches!(**c, crate::ast::Compound::Subshell(_))
        && !redirs.is_empty()
    {
        let saved = match sh.apply_redirects(redirs, true) {
            Ok(s) => s,
            Err(f) => return crate::shell::flow_status(f),
        };
        let inner = Pipeline {
            negate: false,
            commands: vec![crate::ast::Command::Compound(c.clone(), Vec::new())],
        };
        let r = time_pipeline(sh, posix, Some(&inner));
        sh.restore_redirects(saved);
        return r;
    }
    let t0 = monotonic_now();
    let (u0, s0) = cpu_times();
    let r = match pl {
        Some(p) => sh.run_pipeline_pub(p),
        None => Ok(0),
    };
    let real = monotonic_now().saturating_sub(t0);
    let (u1, s1) = cpu_times();
    let (user, sys_t) = (u1.saturating_sub(u0), s1.saturating_sub(s0));
    let fmt: Vec<u8> = if posix {
        b"real %2R\nuser %2U\nsys %2S".to_vec()
    } else {
        match sh.vars.get(b"TIMEFORMAT") {
            Some(f) => f.to_vec(),
            None => b"\nreal\t%3lR\nuser\t%3lU\nsys\t%3lS".to_vec(),
        }
    };
    if !fmt.is_empty() {
        match time_format(&fmt, real, user, sys_t) {
            Ok(mut text) => {
                text.push(b'\n');
                let _ = sys::write_all(2, &text);
            }
            Err(c) => sh.error(format!(
                "TIMEFORMAT: `{}': invalid format character",
                c as char
            )),
        }
    }
    r
}

// ---- coproc ---------------------------------------------------------------

/// Starts `coproc NAME command`: the command runs in the background with
/// its input and output connected to the shell by pipes.
///
/// `NAME` becomes an array of the shell's ends of the pipes (`[0]` to
/// read from, `[1]` to write to), and `NAME_PID` the process id.
pub fn coproc(sh: &mut Shell, name: &[u8], body: &Command) -> Exec {
    if !crate::parser::is_name(name) {
        sh.error(format!("`{}': not a valid identifier", lossy(name)));
        return Ok(1);
    }
    // As bash: each end moved to the highest free descriptor under 64.
    let high = |(r, w): (i32, i32)| (below_64(r), below_64(w));
    let (from_child, to_child) = match (sys::pipe().map(high), sys::pipe().map(high)) {
        (Ok(a), Ok(b)) => (a, b),
        (a, b) => {
            for (r, w) in [a, b].into_iter().flatten() {
                sys::close(r);
                sys::close(w);
            }
            sh.error("coproc: cannot make pipe");
            return Ok(1);
        }
    };
    let mut pgid = 0;
    match sh.fork_job(&mut pgid, false) {
        Err(e) => {
            for fd in [to_child.0, to_child.1, from_child.0, from_child.1] {
                sys::close(fd);
            }
            sh.error(format!("fork: {}", sys::strerror(e)));
            Ok(1)
        }
        Ok(None) => {
            let _ = sys::dup2(to_child.0, 0);
            let _ = sys::dup2(from_child.1, 1);
            for fd in [to_child.0, to_child.1, from_child.0, from_child.1] {
                if fd > 2 {
                    sys::close(fd);
                }
            }
            let status = sh.run_command_last(body);
            sh.exit_child(status)
        }
        Ok(Some(pid)) => {
            sys::close(to_child.0);
            sys::close(from_child.1);
            let (rd, wr) = (from_child.0, to_child.1);
            // Not for the commands the shell runs.
            let _ = sys::set_cloexec(rd, true);
            let _ = sys::set_cloexec(wr, true);
            let text = crate::print::compound(&crate::ast::Compound::Coproc {
                name: name.to_vec(),
                body: Box::new(body.clone()),
            });
            let job = crate::jobs::Job::new(
                pgid,
                vec![crate::jobs::Proc {
                    pid,
                    state: crate::jobs::ProcState::Running,
                    text,
                }],
                true,
                false,
            );
            sh.add_background(job);
            // A failed variable binding does not undo the fork. Register
            // both descriptors for cleanup before trying either binding.
            sh.coprocs.push(crate::shell::Coproc {
                name: name.to_vec(),
                pid,
                fds: [rd, wr],
            });
            if sh
                .vars
                .var(sh.vars.resolve(name))
                .is_some_and(|v| v.readonly)
            {
                return sh
                    .report_error(format!("{}: readonly variable", lossy(name)))
                    .map_or(Ok(0), Err);
            }
            let bound = sh
                .set_array_var(
                    name,
                    vec![rd.to_string().into_bytes(), wr.to_string().into_bytes()],
                )
                .and_then(|()| {
                    let mut var = name.to_vec();
                    var.extend_from_slice(b"_PID");
                    sh.set_var(&var, pid.to_string())
                });
            match bound {
                Ok(()) | Err(crate::shell::Flow::Error(_)) => Ok(0),
                Err(flow) => Err(flow),
            }
        }
    }
}

/// Moves `fd` to the highest free descriptor under 64 (bash's
/// `move_to_high_fd`); `fd` itself when there is none.
fn below_64(fd: i32) -> i32 {
    for n in (4..64).rev() {
        if n == fd {
            return fd;
        }
        if !sys::is_open(n) && sys::dup2(fd, n).is_ok() {
            sys::close(fd);
            return n;
        }
    }
    fd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_formats() {
        let d = Duration::from_millis(61_234);
        assert_eq!(fmt_secs(d, 3, true), "1m1.234s");
        assert_eq!(fmt_secs(d, 1, false), "61.2");
        assert_eq!(fmt_secs(d, 0, false), "61");
        assert_eq!(
            time_format(b"%R %%", d, d, d).unwrap(),
            b"61.234 %".to_vec()
        );
        assert_eq!(time_format(b"%x", d, d, d), Err(b'x'));
    }

    #[test]
    fn menu_layout() {
        let items: Vec<Vec<u8>> = ["a", "b"].iter().map(|s| s.as_bytes().to_vec()).collect();
        assert_eq!(select_menu(&items, 80), b"1) a\n2) b\n".to_vec());
    }
}
