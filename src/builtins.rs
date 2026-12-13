//! Builtin commands.
//!
//! Special builtins (POSIX's list) keep the assignments written before
//! them and are found before functions; regular ones come after
//! functions. Both run in the shell process with redirections applied to
//! its own descriptors, and write straight to descriptors 1 and 2.

use crate::applets;
use crate::parser::is_name;
use crate::shell::{Exec, Flow, Shell, lossy};
use crate::sys;

/// A builtin: gets its whole `argv`, name included.
pub type Builtin = fn(&mut Shell, &[Vec<u8>]) -> Exec;

/// The special builtin `name`.
pub fn special(name: &[u8]) -> Option<Builtin> {
    Some(match name {
        b":" => |_, _| Ok(0),
        b"." => dot,
        b"break" => break_,
        b"continue" => continue_,
        b"eval" => eval,
        b"exit" => exit,
        b"export" => crate::builtins_vars::export,
        b"readonly" => crate::builtins_vars::readonly,
        b"return" => return_,
        b"set" => set,
        b"shift" => shift,
        b"trap" => crate::trap::trap,
        b"unset" => crate::builtins_vars::unset,
        _ => return None,
    })
}

/// The regular builtin `name`.
pub fn regular(name: &[u8]) -> Option<Builtin> {
    Some(match name {
        b"true" => |_, _| Ok(0),
        b"false" => |_, _| Ok(1),
        b"cd" => cd,
        b"pwd" => pwd,
        b"echo" => echo,
        b"printf" => crate::printf::printf,
        b"alias" => crate::builtins_misc::alias,
        b"unalias" => crate::builtins_misc::unalias,
        b"getopts" => crate::builtins_misc::getopts,
        b"pushd" => crate::builtins_misc::pushd,
        b"popd" => crate::builtins_misc::popd,
        b"dirs" => crate::builtins_misc::dirs,
        b"help" => crate::builtins_misc::help,
        b"enable" => crate::builtins_misc::enable,
        b"caller" => crate::builtins_misc::caller,
        b"logout" => crate::builtins_misc::logout,
        b"test" => |sh, a| Ok(crate::test::test(sh, &a[1..])),
        b"[" => bracket,
        b"type" => type_,
        b"hash" => hash,
        b"read" => read,
        b"local" => crate::builtins_vars::local,
        b"declare" | b"typeset" => crate::builtins_vars::declare,
        b"let" => crate::builtins_vars::let_,
        b"mapfile" | b"readarray" => crate::builtins_vars::mapfile,
        b"wait" => crate::builtins_jobs::wait,
        b"jobs" => crate::builtins_jobs::jobs,
        b"fg" => crate::builtins_jobs::fg,
        b"bg" => crate::builtins_jobs::bg,
        b"disown" => crate::builtins_jobs::disown,
        b"suspend" => crate::builtins_jobs::suspend,
        b"kill" => crate::builtins_jobs::kill,
        b"ulimit" => crate::builtins_jobs::ulimit,
        b"times" => crate::builtins_jobs::times,
        b"command" => command,
        b"builtin" => builtin,
        b"source" => dot,
        b"umask" => umask,
        b"shopt" => crate::shopt::shopt,
        b"history" => crate::builtins_interactive::history,
        b"bind" => crate::builtins_interactive::bind,
        b"fc" => crate::builtins_interactive::fc,
        b"complete" => crate::builtins_interactive::complete,
        b"compgen" => crate::builtins_interactive::compgen,
        b"compopt" => crate::builtins_interactive::compopt,
        _ => return None,
    })
}

/// Names of every builtin, for `type` and completion.
pub const NAMES: &[&str] = &[
    ".",
    ":",
    "[",
    "alias",
    "bg",
    "bind",
    "break",
    "builtin",
    "caller",
    "cd",
    "command",
    "compgen",
    "complete",
    "compopt",
    "continue",
    "declare",
    "dirs",
    "disown",
    "echo",
    "enable",
    "eval",
    "exec",
    "exit",
    "export",
    "false",
    "fc",
    "fg",
    "getopts",
    "hash",
    "help",
    "history",
    "jobs",
    "kill",
    "let",
    "local",
    "logout",
    "mapfile",
    "popd",
    "printf",
    "pushd",
    "pwd",
    "read",
    "readarray",
    "readonly",
    "return",
    "set",
    "shift",
    "shopt",
    "source",
    "suspend",
    "test",
    "times",
    "trap",
    "true",
    "type",
    "typeset",
    "ulimit",
    "umask",
    "unalias",
    "unset",
    "wait",
];

/// The special builtin `name`, unless `enable -n` turned it off.
pub fn special_enabled(sh: &Shell, name: &[u8]) -> Option<Builtin> {
    special(name).filter(|_| !sh.misc.disabled.contains(name))
}

/// The regular builtin `name`, unless `enable -n` turned it off.
pub fn regular_enabled(sh: &Shell, name: &[u8]) -> Option<Builtin> {
    regular(name).filter(|_| !sh.misc.disabled.contains(name))
}

/// Runs builtin `b`: as bash, the builtins that print report a failed
/// write to standard output (`echo: write error: No space left on
/// device`) and fail.
pub fn call(sh: &mut Shell, b: Builtin, args: &[Vec<u8>]) -> Exec {
    // The builtins that take no options, as bash's `no_options`.
    if matches!(
        args[0].as_slice(),
        b"builtin" | b"caller" | b"eval" | b"getopts" | b"times"
    ) && let Some(arg) = args.get(1)
        && arg.len() > 1
        && arg[0] == b'-'
    {
        if arg == b"--" {
            let mut rest = args.to_vec();
            rest.remove(1);
            return call(sh, b, &rest);
        }
        invalid_option(sh, &lossy(&args[0]), &lossy(&arg[..2]));
        return Ok(2);
    }
    sys::take_stdout_error();
    let r = b(sh, args);
    let checked = matches!(
        args[0].as_slice(),
        b"alias"
            | b"bind"
            | b"cd"
            | b"pwd"
            | b"complete"
            | b"compgen"
            | b"compopt"
            | b"declare"
            | b"typeset"
            | b"local"
            | b"echo"
            | b"enable"
            | b"fc"
            | b"hash"
            | b"help"
            | b"history"
            | b"printf"
            | b"pushd"
            | b"popd"
            | b"dirs"
            | b"set"
            | b"export"
            | b"readonly"
            | b"shopt"
            | b"times"
            | b"trap"
            | b"type"
            | b"ulimit"
            | b"umask"
    );
    match sys::take_stdout_error() {
        Some(e) if checked => {
            sh.error(format!(
                "{}: write error: {}",
                lossy(&args[0]),
                sys::strerror(sys::Error::from_raw_os_error(e))
            ));
            match r {
                Ok(_) => Ok(1),
                r => r,
            }
        }
        _ => r,
    }
}

/// The synopsis of a builtin, as its usage line shows it.
pub fn synopsis(name: &str) -> Option<&'static str> {
    Some(match name {
        "alias" => "alias [-p] [name[=value] ... ]",
        "unalias" => "unalias [-a] name [name ...]",
        "eval" => "eval [arg ...]",
        "hash" => "hash [-lr] [-p pathname] [-dt] [name ...]",
        "caller" => "caller [expr]",
        "command" => "command [-pVv] command [arg ...]",
        "builtin" => "builtin [shell-builtin [arg ...]]",
        "cd" => "cd [-L|[-P [-e]]] [-@] [dir]",
        "pwd" => "pwd [-LP]",
        "enable" => "enable [-a] [-dnps] [-f filename] [name ...]",
        "mapfile" => {
            "mapfile [-d delim] [-n count] [-O origin] [-s count] [-t] [-u fd] [-C callback] [-c quantum] [array]"
        }
        "readarray" => {
            "readarray [-d delim] [-n count] [-O origin] [-s count] [-t] [-u fd] [-C callback] [-c quantum] [array]"
        }
        "help" => "help [-dms] [pattern ...]",
        "getopts" => "getopts optstring name [arg ...]",
        "complete" => {
            "complete [-abcdefgjksuv] [-pr] [-DEI] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [name ...]"
        }
        "compgen" => {
            "compgen [-V varname] [-abcdefgjksuv] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [word]"
        }
        "compopt" => "compopt [-o|+o option] [-DEI] [name ...]",
        "declare" => {
            "declare [-aAfFgiIlnrtux] [name[=value] ...] or declare -p [-aAfFilnrtux] [name ...]"
        }
        "typeset" => {
            "typeset [-aAfFgiIlnrtux] name[=value] ... or typeset -p [-aAfFilnrtux] [name ...]"
        }
        "local" => "local [option] name[=value] ...",
        "unset" => "unset [-f] [-v] [-n] [name ...]",
        "export" => "export [-fn] [name[=value] ...] or export -p [-f]",
        "readonly" => "readonly [-aAf] [name[=value] ...] or readonly -p",
        "times" => "times",
        "type" => "type [-afptP] name [name ...]",
        "umask" => "umask [-p] [-S] [mode]",
        "shopt" => "shopt [-pqsu] [-o] [optname ...]",
        _ => {
            return crate::builtins_misc::HELP
                .iter()
                .find(|h| h.0 == name)
                .map(|h| h.1);
        }
    })
}

/// bash's `builtin_usage`: `name: usage: synopsis` on standard error.
pub fn builtin_usage(name: &str) {
    if let Some(s) = synopsis(name) {
        usage(&format!("{name}: usage: {s}"));
    }
}

/// `name: -x: invalid option`, then the usage line.
pub fn invalid_option(sh: &Shell, name: &str, opt: &str) {
    sh.error(format!("{name}: {opt}: invalid option"));
    builtin_usage(name);
}

/// Writes a usage line to standard error, as bash does (no prefix).
pub fn usage(s: &str) {
    let _ = sys::write_all(2, format!("{s}\n").as_bytes());
}

fn out(s: &[u8]) -> i32 {
    match sys::write_all(1, s) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

fn num_arg(sh: &Shell, name: &str, a: Option<&Vec<u8>>, default: i64) -> Result<i64, Flow> {
    match a {
        None => Ok(default),
        Some(s) => std::str::from_utf8(s)
            .ok()
            .and_then(|x| x.parse().ok())
            .ok_or_else(|| {
                sh.error(format!("{name}: {}: numeric argument required", lossy(s)));
                Flow::Error(2)
            }),
    }
}

fn exit(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if sh.opts.interactive && !sh.is_child {
        let word: &[u8] = if sh.edit.login {
            b"logout\n"
        } else {
            b"exit\n"
        };
        let _ = sys::write_all(2, word);
    }
    if sh.exit_blocked(false) {
        return Ok(1);
    }
    sh.edit.exit_called = true;
    match exit_status_arg(sh, "exit", a) {
        Ok(n) => Err(Flow::Exit(n)),
        // As bash 5.3: the error does not exit.
        Err(e) => e,
    }
}

/// bash's `legal_number`: a decimal integer, blanks around it allowed.
pub fn legal_number(s: &[u8]) -> Option<i64> {
    let t = std::str::from_utf8(s).ok()?;
    let t = t.trim_matches([' ', '\t', '\n']);
    let t = t.strip_prefix('+').unwrap_or(t);
    if t.is_empty() || t.starts_with(['+', ' ']) {
        return None;
    }
    t.parse().ok()
}

/// The status argument of `exit` and `return`, as bash's
/// `get_exitstat`: `Err` after an error, with the status to use.
fn exit_status_arg(sh: &mut Shell, name: &str, a: &[Vec<u8>]) -> Result<i32, Exec> {
    let a = if a.get(1).is_some_and(|x| x == b"--") {
        &a[1..]
    } else {
        a
    };
    let Some(arg) = a.get(1) else {
        // In a trap: `$?` from before it; in a `RETURN` trap, `return`
        // takes `$?` as it is (as bash).
        if name == "return" && sh.traps.in_return {
            return Ok(sh.status);
        }
        return Ok(sh.default_exit_status());
    };
    let Some(n) = legal_number(arg) else {
        sh.error(format!("{name}: {}: numeric argument required", lossy(arg)));
        return Err(Ok(2));
    };
    if a.len() > 2 {
        // bash abandons the command line, with status 2.
        sh.error(format!("{name}: too many arguments"));
        sh.misc.discard_status = Some(2);
        return Err(Err(Flow::Discard(false)));
    }
    Ok((n & 0xff) as i32)
}

fn return_(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let n = match exit_status_arg(sh, "return", a) {
        Ok(n) => n,
        Err(Ok(2)) if sh.func_depth > 0 || sh.source_depth > 0 => 2,
        Err(Ok(_)) => {
            sh.error("return: can only `return' from a function or sourced script");
            return Ok(2);
        }
        Err(e) => return e,
    };
    if sh.func_depth == 0 && sh.source_depth == 0 {
        sh.error("return: can only `return' from a function or sourced script");
        return Ok(2);
    }
    Err(Flow::Return(n))
}

fn loop_count(sh: &mut Shell, name: &str, a: &[Vec<u8>]) -> Result<u32, Flow> {
    let n = count_arg(sh, name, a, 1)?;
    if n < 1 {
        sh.error(format!("{name}: {n}: loop count out of range"));
        return Err(Flow::Error(1));
    }
    Ok((n as u32).min(sh.loop_depth.max(1)))
}

fn break_(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if sh.loop_depth == 0 {
        if !sh.opts.posix {
            sh.error("break: only meaningful in a `for', `while', or `until' loop");
        }
        return Ok(0);
    }
    Err(Flow::Break(loop_count(sh, "break", a)?))
}

fn continue_(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if sh.loop_depth == 0 {
        if !sh.opts.posix {
            sh.error("continue: only meaningful in a `for', `while', or `until' loop");
        }
        return Ok(0);
    }
    Err(Flow::Continue(loop_count(sh, "continue", a)?))
}

fn eval(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let src = a[1..].join(&b' ');
    let line = sh.specials.lineno;
    sh.trace_level += 1;
    let r = sh.run_source_as(&src, b"eval", line);
    sh.trace_level -= 1;
    r
}

/// `. [-p path] file [args]`, `source`.
fn dot(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let name = lossy(&a[0]).into_owned();
    let usage_line = || {
        usage(&format!(
            "{name}: usage: {name} [-p path] filename [arguments]"
        ))
    };
    let mut i = 1;
    let mut search: Option<Vec<u8>> = None;
    while let Some(arg) = a.get(i) {
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' {
            break;
        }
        if arg[1] != b'p' {
            sh.error(format!("{name}: -{}: invalid option", arg[1] as char));
            usage_line();
            return Ok(2);
        }
        if arg.len() > 2 {
            search = Some(arg[2..].to_vec());
        } else if let Some(p) = a.get(i + 1) {
            search = Some(p.clone());
            i += 1;
        } else {
            sh.error(format!("{name}: -p: option requires an argument"));
            usage_line();
            return Ok(2);
        }
        i += 1;
    }
    let a = &a[i - 1..];
    let Some(file) = a.get(1) else {
        sh.error(format!("{name}: filename argument required"));
        usage_line();
        return Ok(2);
    };
    if sh.opts.restricted && (file.contains(&b'/') || search.is_some()) {
        sh.error(format!("{name}: {}: restricted", lossy(file)));
        return Ok(1);
    }
    let path = if file.contains(&b'/') || (search.is_none() && !sh.shopt.sourcepath) {
        file.clone()
    } else {
        let p = match &search {
            Some(p) if p.is_empty() => b".".to_vec(),
            Some(p) => p.clone(),
            None => sh.vars.get(b"PATH").unwrap_or_default().to_vec(),
        };
        let found = p
            .split(|&b| b == b':')
            .filter(|d| !d.starts_with(b"@"))
            .find_map(|d| {
                let mut full = if d.is_empty() {
                    b".".to_vec()
                } else {
                    d.to_vec()
                };
                full.push(b'/');
                full.extend_from_slice(file);
                oscall::fs::metadata(&full[..])
                    .is_ok_and(|m| m.is_file())
                    .then_some(full)
            });
        match found {
            Some(f) => f,
            // bash looks in the current directory last, except with `-p`
            // or in POSIX mode.
            None if search.is_none() && !sh.opts.posix => file.clone(),
            None => {
                sh.error(format!("{name}: {}: file not found", lossy(file)));
                if sh.opts.posix && !sh.specials.interactive_shell {
                    return Err(Flow::Exit(1));
                }
                return Ok(1);
            }
        }
    };

    if oscall::fs::metadata(&path[..]).is_ok_and(|m| m.is_dir()) {
        sh.error(format!("{name}: {}: is a directory", lossy(&path)));
        return Ok(1);
    }
    let args = (a.len() > 2).then(|| a[2..].to_vec());
    sh.source_file_as(&name, &path, args)
}

/// bash's `get_numeric_arg`: the count argument of `shift`, `break` and
/// `continue` (after an optional `--`); `default` when there is none.
fn count_arg(sh: &mut Shell, name: &str, a: &[Vec<u8>], default: i64) -> Result<i64, Flow> {
    let a = if a.get(1).is_some_and(|x| x == b"--") {
        &a[1..]
    } else {
        a
    };
    let n = num_arg(sh, name, a.get(1), default)?;
    if a.len() > 2 {
        // bash abandons the command line, with status 2.
        sh.error(format!("{name}: too many arguments"));
        sh.misc.discard_status = Some(2);
        return Err(Flow::Discard(false));
    }
    Ok(n)
}

fn shift(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let n = count_arg(sh, "shift", a, 1)?;
    if n < 0 || n as usize > sh.positional.len() {
        // Bash says so when the count is negative, or with
        // `shift_verbose` (set in POSIX mode).
        if n < 0 || sh.shopt.shift_verbose {
            let given = a.len() > 1 && !(a.len() == 2 && a[1] == b"--");
            let count = if given {
                format!("{n}: ")
            } else {
                String::new()
            };
            sh.error(format!("shift: {count}shift count out of range"));
        }
        return Ok(1);
    }
    sh.positional.drain(..n as usize);
    Ok(0)
}

/// A `set -o` option: name, flag letter (or 0), how to read and set it.
type ShellOption = (&'static str, u8, fn(&Shell) -> bool, fn(&mut Shell, bool));

/// `set -o posix`: also sets `POSIXLY_CORRECT` (`set +o posix` unsets
/// it), as bash does.
pub fn set_posix(sh: &mut Shell, on: bool) {
    posix_mode(sh, on);
    if on {
        let _ = sh.vars.set(b"POSIXLY_CORRECT", b"y".to_vec());
    } else {
        let _ = sh.vars.unset(b"POSIXLY_CORRECT");
    }
}

/// The value of every `set -o` option, for `local -`.
pub fn save_options(sh: &Shell) -> Vec<bool> {
    LONG_OPTIONS.iter().map(|o| (o.2)(sh)).collect()
}

/// `$SHELLOPTS`: the `set -o` options that are on, joined with `:`.
pub fn shellopts(sh: &Shell) -> String {
    let on: Vec<&str> = LONG_OPTIONS
        .iter()
        .filter(|o| (o.2)(sh))
        .map(|o| o.0)
        .collect();
    on.join(":")
}

/// Turns on the `set -o` option `name`, if it is one (`$SHELLOPTS`
/// from the environment).
pub fn enable_option(sh: &mut Shell, name: &[u8]) {
    set_long_option(sh, name, true);
}

/// Sets back the options [`save_options`] saved (those that changed).
pub fn restore_options(sh: &mut Shell, saved: &[bool]) {
    for (o, &on) in LONG_OPTIONS.iter().zip(saved) {
        if (o.2)(sh) != on {
            (o.3)(sh, on);
        }
    }
}

/// Turns POSIX mode on or off, with the options it sets (bash's
/// `posix_initialize`): `POSIXLY_CORRECT` is left as it is.
pub fn posix_mode(sh: &mut Shell, on: bool) {
    sh.opts.posix = on;
    if on {
        sh.shopt.interactive_comments = true;
        sh.shopt.sourcepath = true;
        sh.shopt.expand_aliases = true;
        sh.shopt.inherit_errexit = true;
        sh.shopt.shift_verbose = true;
    } else {
        sh.shopt.expand_aliases = sh.specials.interactive_shell;
        sh.shopt.shift_verbose = false;
    }
}

const LONG_OPTIONS: &[ShellOption] = &[
    (
        "allexport",
        b'a',
        |s| s.opts.allexport,
        |s, on| s.opts.allexport = on,
    ),
    (
        "braceexpand",
        b'B',
        |s| s.opts.braceexpand,
        |s, on| s.opts.braceexpand = on,
    ),
    (
        "emacs",
        0,
        |s| s.edit.editing && !s.opts.vi,
        // Off only turns editing off in emacs mode, as in bash.
        |s, on| {
            if on {
                s.edit.editing = true;
                s.opts.vi = false;
            } else if !s.opts.vi {
                s.edit.editing = false;
            }
        },
    ),
    (
        "errexit",
        b'e',
        |s| s.opts.errexit,
        |s, on| s.opts.errexit = on,
    ),
    (
        "errtrace",
        b'E',
        |s| s.opts.errtrace,
        |s, on| s.opts.errtrace = on,
    ),
    (
        "functrace",
        b'T',
        |s| s.opts.functrace,
        |s, on| s.opts.functrace = on,
    ),
    (
        "hashall",
        b'h',
        |s| s.opts.hashall,
        |s, on| s.opts.hashall = on,
    ),
    (
        "histexpand",
        b'H',
        |s| s.edit.hist_expand,
        |s, on| s.edit.hist_expand = on,
    ),
    (
        "history",
        0,
        |s| s.edit.history_on,
        crate::edit::set_history,
    ),
    (
        "ignoreeof",
        0,
        // As bash: the option is whether `IGNOREEOF` is set.
        |s| s.vars.get(b"IGNOREEOF").is_some(),
        |s, on| {
            s.opts.ignoreeof = on;
            if on {
                let _ = s.vars.set(b"IGNOREEOF", b"10".to_vec());
            } else {
                let _ = s.vars.unset(b"IGNOREEOF");
            }
        },
    ),
    (
        "interactive-comments",
        0,
        |s| s.opts.interactive_comments,
        |s, on| s.opts.interactive_comments = on,
    ),
    (
        "keyword",
        b'k',
        |s| s.opts.keyword,
        |s, on| s.opts.keyword = on,
    ),
    (
        "monitor",
        b'm',
        |s| s.opts.monitor,
        |s, on| {
            s.set_monitor(on, false);
        },
    ),
    (
        "noclobber",
        b'C',
        |s| s.opts.noclobber,
        |s, on| s.opts.noclobber = on,
    ),
    (
        "noexec",
        b'n',
        |s| s.opts.noexec,
        |s, on| s.opts.noexec = on,
    ),
    (
        "noglob",
        b'f',
        |s| s.opts.noglob,
        |s, on| s.opts.noglob = on,
    ),
    ("nolog", 0, |s| s.opts.nolog, |s, on| s.opts.nolog = on),
    (
        "notify",
        b'b',
        |s| s.opts.notify,
        |s, on| s.opts.notify = on,
    ),
    (
        "nounset",
        b'u',
        |s| s.opts.nounset,
        |s, on| s.opts.nounset = on,
    ),
    (
        "onecmd",
        b't',
        |s| s.opts.onecmd,
        |s, on| s.opts.onecmd = on,
    ),
    (
        "physical",
        b'P',
        |s| s.opts.physical,
        |s, on| s.opts.physical = on,
    ),
    (
        "pipefail",
        0,
        |s| s.opts.pipefail,
        |s, on| s.opts.pipefail = on,
    ),
    ("posix", 0, |s| s.opts.posix, set_posix),
    (
        "privileged",
        b'p',
        |s| s.opts.privileged,
        |s, on| s.opts.privileged = on,
    ),
    (
        "verbose",
        b'v',
        |s| s.opts.verbose,
        |s, on| s.opts.verbose = on,
    ),
    (
        "vi",
        0,
        |s| s.edit.editing && s.opts.vi,
        // Off only turns editing off in vi mode, as in bash.
        |s, on| {
            if on {
                s.edit.editing = true;
                s.opts.vi = true;
            } else if s.opts.vi {
                s.edit.editing = false;
            }
        },
    ),
    (
        "xtrace",
        b'x',
        |s| s.opts.xtrace,
        |s, on| s.opts.xtrace = on,
    ),
];

/// Makes the shell restricted (`set -r`): the variables it may not
/// change become read-only.
pub fn set_restricted(sh: &mut Shell) {
    sh.opts.restricted = true;
    for v in [&b"PATH"[..], b"SHELL", b"ENV", b"BASH_ENV", b"HISTFILE"] {
        sh.vars.set_readonly(v);
    }
}

/// The value of `$-`.
pub fn dash_flags(sh: &Shell) -> Vec<u8> {
    let mut s = Vec::new();
    for c in b"abefhikmnptuvxBCEHPT" {
        let on = if *c == b'i' {
            sh.opts.interactive
        } else {
            LONG_OPTIONS
                .iter()
                .find(|(_, f, _, _)| f == c)
                .is_some_and(|(_, _, get, _)| get(sh))
        };
        if on {
            s.push(*c);
        }
        if *c == b'p' && sh.opts.restricted {
            s.push(b'r');
        }
    }
    if sh.misc.command_string {
        s.push(b'c');
    }
    if sh.misc.stdin_commands {
        s.push(b's');
    }
    s
}

fn set_option(sh: &mut Shell, c: u8, on: bool) -> bool {
    match LONG_OPTIONS.iter().find(|(_, f, _, _)| *f == c) {
        Some((_, _, _, set)) => {
            set(sh, on);
            true
        }
        None => false,
    }
}

fn set_long_option(sh: &mut Shell, name: &[u8], on: bool) -> bool {
    match LONG_OPTIONS
        .iter()
        .find(|(n, _, _, _)| n.as_bytes() == name)
    {
        Some((_, _, _, set)) => {
            set(sh, on);
            true
        }
        None => false,
    }
}

/// Whether `name` is a `set -o` option.
pub fn is_option_name(name: &[u8]) -> bool {
    LONG_OPTIONS.iter().any(|(n, _, _, _)| n.as_bytes() == name)
}

/// Whether the `set -o` option `name` is on (for `test -o`).
pub fn option_is_set(sh: &Shell, name: &[u8]) -> bool {
    LONG_OPTIONS
        .iter()
        .find(|(n, _, _, _)| n.as_bytes() == name)
        .is_some_and(|(_, _, get, _)| get(sh))
}

/// `set -o` (`plus`: `set +o`) output.
fn list_options(sh: &Shell, plus: bool) -> Vec<u8> {
    let mut buf = String::new();
    for (n, _, get, _) in LONG_OPTIONS {
        let v = get(sh);
        if plus {
            buf.push_str(&format!("set {}o {n}\n", if v { '-' } else { '+' }));
        } else {
            buf.push_str(&format!("{n:<15}\t{}\n", if v { "on" } else { "off" }));
        }
    }
    buf.into_bytes()
}

fn set(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if a.len() == 1 {
        return Ok(crate::builtins_vars::print_set(sh));
    }
    let mut i = 1;
    while i < a.len() {
        let arg = &a[i];
        if arg == b"--" {
            sh.positional = a[i + 1..].to_vec();
            return Ok(0);
        }
        let on = match arg.first() {
            Some(b'-') => true,
            Some(b'+') => false,
            _ => break,
        };
        if arg.len() == 1 {
            // `set -`: turn off -x and -v, and end the options.
            if on {
                sh.opts.xtrace = false;
                sh.opts.verbose = false;
            }
            i += 1;
            break;
        }
        for (k, &c) in arg[1..].iter().enumerate() {
            // `-r` is not a `set -o` option: it can only be turned on.
            if c == b'r' {
                if on {
                    set_restricted(sh);
                } else if sh.opts.restricted {
                    sh.error("set: +r: invalid option");
                    crate::builtins::usage(
                        "set: usage: set [-abefhkmnptuvxBCEHPT] [-o option-name] [--] [-] [arg ...]",
                    );
                    return Ok(1);
                }
                continue;
            }
            if c == b'o' {
                // `-o name` (the name is the next argument), or a listing.
                if k + 2 != arg.len() {
                    sh.error(format!(
                        "set: -o: option name must come last in {}",
                        lossy(arg)
                    ));
                }
                match a.get(i + 1) {
                    Some(name) => {
                        i += 1;
                        if !set_long_option(sh, name, on) {
                            sh.error(format!("set: {}: invalid option name", lossy(name)));
                            return Ok(2);
                        }
                    }
                    None => return Ok(out(&list_options(sh, !on))),
                }
            } else if !set_option(sh, c, on) {
                sh.error(format!(
                    "set: {}{}: invalid option",
                    arg[0] as char, c as char
                ));
                crate::builtins::usage(
                    "set: usage: set [-abefhkmnptuvxBCEHPT] [-o option-name] [--] [-] [arg ...]",
                );
                return Ok(2);
            }
        }
        i += 1;
    }
    if i < a.len() {
        sh.positional = a[i..].to_vec();
    }
    Ok(0)
}

/// Makes `dir` absolute (against `$PWD`) and removes `.`, `..` and
/// repeated slashes from it, without looking at the file system.
fn logical_path(sh: &Shell, dir: &[u8]) -> Vec<u8> {
    let mut full = if dir.starts_with(b"/") {
        Vec::new()
    } else {
        let mut p = match sh.vars.get(b"PWD") {
            Some(p) if p.starts_with(b"/") => p.to_vec(),
            _ => sys::getcwd().unwrap_or_else(|_| b"/".to_vec()),
        };
        p.push(b'/');
        p
    };
    full.extend_from_slice(dir);
    let mut parts: Vec<&[u8]> = Vec::new();
    for c in full.split(|&b| b == b'/') {
        match c {
            b"" | b"." => {}
            b".." => {
                parts.pop();
            }
            c => parts.push(c),
        }
    }
    let mut out = Vec::new();
    for p in &parts {
        out.push(b'/');
        out.extend_from_slice(p);
    }
    if out.is_empty() {
        out.push(b'/');
    }
    // POSIX keeps a leading `//`.
    if full.starts_with(b"//") && !full.starts_with(b"///") {
        out.insert(0, b'/');
    }
    out
}

/// Changes the working directory to `dir` and updates `PWD` and
/// `OLDPWD`; `physical` resolves symbolic links (`cd -P`). Prints the new
/// directory when `print`.
pub(crate) fn change_dir(sh: &mut Shell, dir: &[u8], physical: bool, print: bool) -> Exec {
    change_dir_as(sh, "cd", dir, physical, print)
}

/// [`change_dir`], with errors reported as from the builtin `who`.
pub(crate) fn change_dir_as(
    sh: &mut Shell,
    who: &str,
    dir: &[u8],
    physical: bool,
    print: bool,
) -> Exec {
    if sh.opts.restricted {
        sh.error(format!("{who}: restricted"));
        return Ok(1);
    }
    let new_pwd = if physical {
        if let Err(e) = sys::chdir(dir) {
            sh.error(format!("{who}: {}: {}", lossy(dir), sys::strerror(e)));
            return Ok(1);
        }
        sys::getcwd().unwrap_or_else(|_| dir.to_vec())
    } else {
        let canon = logical_path(sh, dir);
        if sys::chdir(&canon).is_ok() {
            canon
        } else {
            // As bash: try the name as given, and then take the real path.
            if let Err(e) = sys::chdir(dir) {
                sh.error(format!("{who}: {}: {}", lossy(dir), sys::strerror(e)));
                return Ok(1);
            }
            sys::getcwd().unwrap_or_else(|_| dir.to_vec())
        }
    };
    let old = sh.vars.get(b"PWD").map(<[u8]>::to_vec);
    let _ = sh.set_var(b"OLDPWD", old.unwrap_or_default());
    let _ = sh.set_var(b"PWD", new_pwd.clone());
    if print {
        let mut l = new_pwd;
        l.push(b'\n');
        out(&l);
    }
    Ok(0)
}

fn cd(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if sh.opts.restricted {
        sh.error("cd: restricted");
        return Ok(1);
    }
    let mut physical = sh.opts.physical;
    let mut i = 1;
    while let Some(arg) = a.get(i) {
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' {
            break;
        }
        for &c in &arg[1..] {
            match c {
                b'L' => physical = false,
                b'P' => physical = true,
                b'e' | b'@' => {}
                _ => {
                    sh.error(format!("cd: -{}: invalid option", c as char));
                    crate::builtins::usage("cd: usage: cd [-L|[-P [-e]]] [-@] [dir]");
                    return Ok(2);
                }
            }
        }
        i += 1;
    }
    let args = &a[i..];
    if args.len() > 1 {
        sh.error("cd: too many arguments");
        return Ok(2);
    }
    let mut print = false;
    let target = match args.first() {
        None => match sh.vars.get(b"HOME") {
            Some(h) => h.to_vec(),
            None => {
                sh.error("cd: HOME not set");
                return Ok(1);
            }
        },
        Some(d) if d.as_slice() == b"-" => match sh.vars.get(b"OLDPWD") {
            Some(o) => {
                print = true;
                o.to_vec()
            }
            None => {
                sh.error("cd: OLDPWD not set");
                return Ok(1);
            }
        },
        Some(d) => d.clone(),
    };
    if target.is_empty() {
        if print {
            out(b"\n");
        }
        return Ok(0);
    }
    let relative = !target.starts_with(b"/")
        && !matches!(target.as_slice(), b"." | b"..")
        && !target.starts_with(b"./")
        && !target.starts_with(b"../");
    if relative && let Some(cdpath) = sh.vars.get(b"CDPATH").map(<[u8]>::to_vec) {
        for entry in cdpath.split(|&b| b == b':') {
            let mut cand = if entry.is_empty() {
                b".".to_vec()
            } else {
                entry.to_vec()
            };
            if !cand.ends_with(b"/") {
                cand.push(b'/');
            }
            cand.extend_from_slice(&target);
            if oscall::fs::metadata(&cand[..]).is_ok_and(|m| m.is_dir()) {
                return change_dir(sh, &cand, physical, print || !entry.is_empty());
            }
        }
    }
    change_dir(sh, &target, physical, print)
}

fn pwd(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut physical = sh.opts.physical;
    for arg in &a[1..] {
        match arg.as_slice() {
            b"-L" => physical = false,
            b"-P" => physical = true,
            b"-LP" | b"-PL" => physical = arg.ends_with(b"P"),
            b"--" => break,
            o if o.starts_with(b"-") && o.len() > 1 => {
                sh.error(format!("pwd: {}: invalid option", lossy(&o[..2])));
                crate::builtins::usage("pwd: usage: pwd [-LP]");
                return Ok(2);
            }
            _ => {}
        }
    }
    if !physical
        && let Some(p) = sh.vars.get(b"PWD")
        && p.starts_with(b"/")
        && same_file(p, b".")
    {
        let mut l = p.to_vec();
        l.push(b'\n');
        return Ok(out(&l));
    }
    match sys::getcwd() {
        Ok(mut cwd) => {
            cwd.push(b'\n');
            Ok(out(&cwd))
        }
        Err(e) => {
            sh.error(format!(
                "pwd: error retrieving current directory: getcwd: cannot access parent directories: {}",
                sys::strerror(e)
            ));
            Ok(1)
        }
    }
}

/// Whether two paths name the same file.
fn same_file(a: &[u8], b: &[u8]) -> bool {
    match (oscall::fs::metadata(a), oscall::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.device() == y.device() && x.inode() == y.inode(),
        _ => false,
    }
}

/// Interprets the backslash escapes of `echo -e`.
/// Returns `false` when `\c` asked to stop all output.
pub fn escapes(s: &[u8], out: &mut Vec<u8>) -> bool {
    crate::printf::expand_escapes(s, crate::printf::EscapeMode::Echo, out)
}

fn echo(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut newline = true;
    let mut interpret = sh.shopt.xpg_echo;
    let mut i = 1;
    while let Some(arg) = a.get(i) {
        if arg.len() < 2
            || arg[0] != b'-'
            || !arg[1..].iter().all(|c| matches!(c, b'n' | b'e' | b'E'))
        {
            break;
        }
        for &c in &arg[1..] {
            match c {
                b'n' => newline = false,
                b'e' => interpret = true,
                _ => interpret = false,
            }
        }
        i += 1;
    }
    let mut buf = Vec::new();
    for (n, arg) in a[i..].iter().enumerate() {
        if n > 0 {
            buf.push(b' ');
        }
        if interpret {
            if !escapes(arg, &mut buf) {
                return Ok(out(&buf));
            }
        } else {
            buf.extend_from_slice(arg);
        }
    }
    if newline {
        buf.push(b'\n');
    }
    Ok(out(&buf))
}

fn bracket(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if a.last().map(Vec::as_slice) != Some(b"]") {
        sh.error("[: missing `]'");
        return Ok(2);
    }
    Ok(crate::test::test_named(sh, "[", &a[1..a.len() - 1]))
}

/// What a command name is, for `type` and `command -v`.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Alias(Vec<u8>),
    Keyword,
    Function,
    Special,
    Builtin,
    File(Vec<u8>),
    Applet,
}

const KEYWORDS: &[&[u8]] = &[
    b"if",
    b"then",
    b"else",
    b"elif",
    b"fi",
    b"case",
    b"esac",
    b"for",
    b"select",
    b"while",
    b"until",
    b"do",
    b"done",
    b"function",
    b"time",
    b"coproc",
    b"{",
    b"}",
    b"!",
    b"[[",
    b"]]",
    b"in",
];

/// Every meaning of `name`, in the order they are looked up. `all`: go
/// on past the first, and list every file in `PATH`.
fn classify_all(
    sh: &mut Shell,
    name: &[u8],
    all: bool,
    funcs: bool,
    files_only: bool,
) -> Vec<Kind> {
    let mut found = Vec::new();
    if !files_only {
        // Aliases count only while they are expanded (bash).
        if let Some(v) = sh.misc.aliases.get(name)
            && sh.shopt.expand_aliases
        {
            found.push(Kind::Alias(v.clone()));
        }
        if KEYWORDS.contains(&name) {
            found.push(Kind::Keyword);
        }
        let special = special_enabled(sh, name).is_some() || name == b"exec";
        // In POSIX mode, special builtins come before functions.
        if special && sh.opts.posix {
            found.push(Kind::Special);
        }
        if funcs && sh.funcs.contains_key(name) {
            found.push(Kind::Function);
        }
        if special && !sh.opts.posix {
            found.push(Kind::Special);
        } else if !special && regular_enabled(sh, name).is_some() {
            found.push(Kind::Builtin);
        }
        if !all && !found.is_empty() {
            found.truncate(1);
            return found;
        }
    }
    if name.contains(&b'/') {
        if sys::is_executable(name) {
            found.push(Kind::File(name.to_vec()));
        }
        return found;
    }
    let p = sh
        .vars
        .get(b"PATH")
        .unwrap_or(crate::path::DEFAULT_PATH)
        .to_vec();
    if all {
        // Every match in PATH, not only the first.
        for dir in p.split(|&b| b == b':') {
            let one = if dir.is_empty() {
                b".".to_vec()
            } else {
                dir.to_vec()
            };
            if let Some(f) = sh.resolver.search(name, &one)
                && !found.contains(&Kind::File(f.clone()))
            {
                found.push(Kind::File(f));
            }
        }
    } else if let Some(f) = sh.resolver.get(name) {
        // A hashed name is reported as hashed, and counts as a hit, as
        // bash's `type` does.
        let hits = sh.resolver.hits(name);
        sh.resolver.set_hits(name, hits + 1);
        found.push(Kind::File(f));
    } else if let Some(f) = sh.resolver.search(name, &p) {
        found.push(Kind::File(f));
    }
    if found.is_empty() && applets::find(name).is_some() {
        found.push(Kind::Applet);
    }
    if !all {
        found.truncate(1);
    }
    found
}

fn classify(sh: &mut Shell, name: &[u8]) -> Option<Kind> {
    classify_all(sh, name, false, true, false).pop()
}

fn type_(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let (mut all, mut terse, mut path_only, mut force_path, mut no_funcs) =
        (false, false, false, false, false);
    let mut i = 1;
    while let Some(arg) = a.get(i) {
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' {
            break;
        }
        for &c in &arg[1..] {
            match c {
                b'a' => all = true,
                b't' => terse = true,
                b'p' => path_only = true,
                b'P' => force_path = true,
                b'f' => no_funcs = true,
                _ => {
                    sh.error(format!("type: -{}: invalid option", c as char));
                    crate::builtins::usage("type: usage: type [-afptP] name [name ...]");
                    return Ok(2);
                }
            }
        }
        i += 1;
    }
    let mut status = 0;
    let mut buf = Vec::new();
    for name in &a[i..] {
        let n = lossy(name).into_owned();
        let kinds = classify_all(sh, name, all, !no_funcs, force_path);
        if kinds.is_empty() {
            if !terse && !path_only && !force_path {
                sh.error(format!("type: {n}: not found"));
            }
            status = 1;
            continue;
        }
        let mut printed = false;
        for k in kinds {
            let line = if terse {
                match k {
                    Kind::Alias(_) => "alias\n".to_string(),
                    Kind::Keyword => "keyword\n".into(),
                    Kind::Function => "function\n".into(),
                    Kind::Special | Kind::Builtin => "builtin\n".into(),
                    Kind::File(_) | Kind::Applet => "file\n".into(),
                }
            } else if path_only || force_path {
                match k {
                    Kind::File(f) => format!("{}\n", lossy(&f)),
                    // `type -p` of a builtin prints nothing.
                    _ if path_only && !all => break,
                    _ => continue,
                }
            } else {
                match k {
                    Kind::Alias(v) => format!("{n} is aliased to `{}'\n", lossy(&v)),
                    Kind::Keyword => format!("{n} is a shell keyword\n"),
                    // "special" only in posix mode (bash).
                    Kind::Special if sh.opts.posix => format!("{n} is a special shell builtin\n"),
                    Kind::Special => format!("{n} is a shell builtin\n"),
                    Kind::Function => {
                        let mut t = format!("{n} is a function\n");
                        if let Some(b) = sh.funcs.get(name.as_slice()).cloned() {
                            t.push_str(&crate::print::function_in(name, &b, sh.opts.posix));
                        }
                        t
                    }
                    Kind::Builtin => format!("{n} is a shell builtin\n"),
                    Kind::File(f) => {
                        if !all && sh.resolver.entries().any(|(k, v)| k == name && *v == f) {
                            format!("{n} is hashed ({})\n", lossy(&f))
                        } else {
                            format!("{n} is {}\n", lossy(&f))
                        }
                    }
                    Kind::Applet => format!("{n} is an azsh applet\n"),
                }
            };
            printed = true;
            buf.extend_from_slice(line.as_bytes());
        }
        if !printed && force_path {
            status = 1;
        }
        out(&std::mem::take(&mut buf));
    }
    Ok(status)
}

/// Whether `name` (no `/`) is an executable file in `$PATH`: what a
/// restricted shell asks of the commands `hash -p` and `BASH_CMDS` name.
pub(crate) fn restricted_findable(sh: &mut Shell, name: &[u8]) -> bool {
    let p = sh
        .vars
        .get(b"PATH")
        .unwrap_or(crate::path::DEFAULT_PATH)
        .to_vec();
    sh.resolver.search(name, &p).is_some()
}

/// `BASH_CMDS[name]=path` and `BASH_ALIASES[name]=value`: change the
/// hash table or the aliases as well. `false` when refused (a restricted
/// shell's path with `/`, or one not in `$PATH`), not to be stored.
pub(crate) fn table_assign(
    sh: &mut Shell,
    var: &[u8],
    key: &[u8],
    value: &[u8],
    append: bool,
) -> bool {
    if append {
        return true;
    }
    if var == b"BASH_ALIASES" {
        if !crate::builtins_misc::valid_alias_name(key) {
            sh.error(format!("`{}': invalid alias name", lossy(key)));
            return false;
        }
        sh.misc.aliases.insert(key.to_vec(), value.to_vec());
        return true;
    }
    if sh.opts.restricted {
        if value.contains(&b'/') {
            sh.error(format!("{}: restricted", lossy(value)));
            return false;
        }
        if !restricted_findable(sh, value) {
            sh.error(format!("{}: not found", lossy(value)));
            return false;
        }
    }
    sh.resolver.insert(key, value);
    true
}

fn hash(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if !sh.opts.hashall {
        sh.error("hash: hashing disabled");
        return Ok(1);
    }
    let (mut forget, mut delete, mut terse, mut list) = (false, false, false, false);
    let mut path: Option<Vec<u8>> = None;
    let mut i = 1;
    while let Some(arg) = a.get(i) {
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' {
            break;
        }
        let mut k = 1;
        while k < arg.len() {
            match arg[k] {
                b'r' => forget = true,
                b'd' => delete = true,
                b't' => terse = true,
                b'l' => list = true,
                b'p' => {
                    if k + 1 < arg.len() {
                        path = Some(arg[k + 1..].to_vec());
                    } else {
                        i += 1;
                        match a.get(i) {
                            Some(p) => path = Some(p.clone()),
                            None => {
                                sh.error("hash: -p: option requires an argument");
                                return Ok(2);
                            }
                        }
                    }
                    k = arg.len();
                    continue;
                }
                c => {
                    sh.error(format!("hash: -{}: invalid option", c as char));
                    crate::builtins::usage(
                        "hash: usage: hash [-lr] [-p pathname] [-dt] [name ...]",
                    );
                    return Ok(2);
                }
            }
            k += 1;
        }
        i += 1;
    }
    let names = &a[i..];
    if let Some(p) = path.as_deref().filter(|_| sh.opts.restricted) {
        if p.contains(&b'/') {
            sh.error(format!("hash: {}: restricted", lossy(p)));
            return Ok(1);
        }
        if !restricted_findable(sh, p) {
            sh.error(format!("hash: {}: not found", lossy(p)));
            return Ok(1);
        }
    }
    if forget {
        sh.resolver.clear();
    }
    if names.is_empty() {
        if forget {
            return Ok(0);
        }
        let mut list_v: Vec<_> = sh
            .resolver
            .entries()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if list_v.is_empty() {
            out(b"hash: hash table empty\n");
            return Ok(0);
        }
        list_v.sort();
        let mut buf = Vec::new();
        if !list {
            buf.extend_from_slice(b"hits\tcommand\n");
        }
        for (k, v) in list_v {
            if list {
                buf.extend_from_slice(b"builtin hash -p ");
                buf.extend_from_slice(&v);
                buf.push(b' ');
                buf.extend_from_slice(&k);
            } else {
                buf.extend_from_slice(format!("{:4}\t", sh.resolver.hits(&k)).as_bytes());
                buf.extend_from_slice(&v);
            }
            buf.push(b'\n');
        }
        return Ok(out(&buf));
    }
    let mut status = 0;
    let mut buf = Vec::new();
    for name in names {
        if let Some(p) = &path {
            sh.resolver.insert(name, p);
            continue;
        }
        if delete {
            if !sh.resolver.remove(name) {
                sh.error(format!("hash: {}: not found", lossy(name)));
                status = 1;
            }
            continue;
        }
        if terse || list {
            match sh.resolver.get(name) {
                Some(p) => {
                    if list {
                        buf.extend_from_slice(b"builtin hash -p ");
                        buf.extend_from_slice(&p);
                        buf.push(b' ');
                        buf.extend_from_slice(name);
                    } else {
                        // As bash, `hash -t` counts as a use.
                        let n = sh.resolver.hits(name);
                        sh.resolver.set_hits(name, n + 1);
                        if names.len() > 1 {
                            buf.extend_from_slice(name);
                            buf.push(b'\t');
                        }
                        buf.extend_from_slice(&p);
                    }
                    buf.push(b'\n');
                }
                None => {
                    sh.error(format!("hash: {}: not found", lossy(name)));
                    status = 1;
                }
            }
            continue;
        }
        if name.contains(&b'/') || special(name).is_some() || regular(name).is_some() {
            continue;
        }
        let p = sh
            .vars
            .get(b"PATH")
            .unwrap_or(crate::path::DEFAULT_PATH)
            .to_vec();
        if sh.resolver.find(name, &p).is_none() {
            sh.error(format!("hash: {}: not found", lossy(name)));
            status = 1;
        } else {
            sh.resolver.set_hits(name, 0);
        }
    }
    out(&buf);
    Ok(status)
}

/// Terminal settings changed by `read -s`/`-n`, restored on drop.
struct TermGuard {
    fd: i32,
    saved: Option<[u8; 64]>,
}

impl TermGuard {
    const TCGETS: usize = 0x5401;
    const TCSETS: usize = 0x5402;

    /// Turns off echo (`silent`) and line mode (`raw`) on `fd` when it is
    /// a terminal.
    fn new(fd: i32, silent: bool, raw: bool) -> TermGuard {
        let mut g = TermGuard { fd, saved: None };
        if !(silent || raw) || !sys::isatty(fd) {
            return g;
        }
        let mut t = [0u8; 64];
        // SAFETY: TCGETS writes a kernel `struct termios` (under 64 bytes).
        if unsafe { oscall::raw::linux::syscall!(IOCTL, fd, Self::TCGETS, t.as_mut_ptr()) }.is_err()
        {
            return g;
        }
        g.saved = Some(t);
        let mut lflag = u32::from_ne_bytes([t[12], t[13], t[14], t[15]]);
        if silent {
            lflag &= !0o10; // ECHO
        }
        if raw {
            lflag &= !0o2; // ICANON
            t[17 + 6] = 1; // VMIN
            t[17 + 5] = 0; // VTIME
        }
        t[12..16].copy_from_slice(&lflag.to_ne_bytes());
        // SAFETY: TCSETS reads the `struct termios` we filled.
        let _ = unsafe { oscall::raw::linux::syscall!(IOCTL, fd, Self::TCSETS, t.as_ptr()) };
        g
    }
}

impl Drop for TermGuard {
    fn drop(&mut self) {
        if let Some(t) = self.saved {
            // SAFETY: restores the settings read in `new`.
            let _ =
                unsafe { oscall::raw::linux::syscall!(IOCTL, self.fd, Self::TCSETS, t.as_ptr()) };
        }
    }
}

/// Waits until `fd` is readable or `timeout` passes. `false` on timeout.
fn wait_readable(fd: i32, timeout: std::time::Duration) -> bool {
    let mut pfd = [0u8; 8];
    pfd[..4].copy_from_slice(&fd.to_ne_bytes());
    pfd[4..6].copy_from_slice(&1i16.to_ne_bytes()); // POLLIN
    let ts = [timeout.as_secs() as isize, timeout.subsec_nanos() as isize];
    loop {
        // SAFETY: ppoll reads one pollfd and a timespec, writes revents.
        match unsafe {
            oscall::raw::linux::syscall!(
                PPOLL,
                pfd.as_mut_ptr(),
                1usize,
                ts.as_ptr(),
                0usize,
                0usize
            )
        } {
            Ok(n) => return n > 0,
            Err(e) if e.raw_os_error() == oscall::raw::linux::errno::EINTR => {}
            Err(_) => return true,
        }
    }
}

/// Parses a `read -t` timeout: seconds, maybe with a fraction.
fn parse_timeout(s: &[u8]) -> Option<std::time::Duration> {
    let t = std::str::from_utf8(s).ok()?;
    if t.is_empty() || t.starts_with('-') || t.starts_with('+') {
        return None;
    }
    let (int, frac) = t.split_once('.').unwrap_or((t, ""));
    if !int.bytes().all(|c| c.is_ascii_digit()) || !frac.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let secs: u64 = if int.is_empty() { 0 } else { int.parse().ok()? };
    let mut nanos = 0u32;
    for (k, d) in frac.bytes().take(9).enumerate() {
        nanos += u32::from(d - b'0') * 10u32.pow(8 - k as u32);
    }
    Some(std::time::Duration::new(secs, nanos))
}

/// `read [-rs] [-d delim] [-n nchars] [-N nchars] [-p prompt] [-t timeout] [-u fd] [name ...]`
pub(crate) fn read(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut raw = false;
    let mut silent = false;
    let mut delim = b'\n';
    let mut nchars: Option<usize> = None;
    let mut exact = false;
    let mut prompt: Option<Vec<u8>> = None;
    let mut timeout: Option<std::time::Duration> = None;
    let mut fd = 0i32;
    let mut array: Option<Vec<u8>> = None;
    let mut editor = false;
    let mut initial: Vec<u8> = Vec::new();
    let mut i = 1;
    let usage = |_: &Shell| {
        crate::builtins::usage(
            "read: usage: read [-Eers] [-a array] [-d delim] [-i text] [-n nchars] [-N nchars] [-p prompt] [-t timeout] [-u fd] [name ...]",
        );
        Ok(2)
    };
    while let Some(arg) = a.get(i) {
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' {
            break;
        }
        let mut k = 1;
        while k < arg.len() {
            let c = arg[k];
            k += 1;
            match c {
                b'r' => raw = true,
                b's' => silent = true,
                b'e' => editor = true,
                b'd' | b'n' | b'N' | b'p' | b't' | b'u' | b'i' | b'a' => {
                    let val = if k < arg.len() {
                        let v = arg[k..].to_vec();
                        k = arg.len();
                        v
                    } else {
                        i += 1;
                        match a.get(i) {
                            Some(v) => v.clone(),
                            None => {
                                sh.error(format!(
                                    "read: -{}: option requires an argument",
                                    c as char
                                ));
                                return usage(sh);
                            }
                        }
                    };
                    match c {
                        b'd' => delim = val.first().copied().unwrap_or(0),
                        b'n' | b'N' => {
                            match std::str::from_utf8(&val)
                                .ok()
                                .and_then(|v| v.parse::<usize>().ok())
                            {
                                Some(n) => nchars = Some(n),
                                None => {
                                    sh.error(format!("read: {}: invalid number", lossy(&val)));
                                    return Ok(1);
                                }
                            }
                            exact = c == b'N';
                        }
                        b'p' => prompt = Some(val),
                        b't' => match parse_timeout(&val) {
                            Some(t) => timeout = Some(t),
                            None => {
                                sh.error(format!(
                                    "read: {}: invalid timeout specification",
                                    lossy(&val)
                                ));
                                return Ok(1);
                            }
                        },
                        b'u' => match std::str::from_utf8(&val)
                            .ok()
                            .and_then(|v| v.parse::<i32>().ok())
                        {
                            Some(n) if n >= 0 && sys::is_open(n) => fd = n,
                            Some(n) if n >= 0 => {
                                sh.error(format!(
                                    "read: {n}: invalid file descriptor: Bad file descriptor"
                                ));
                                return Ok(1);
                            }
                            _ => {
                                sh.error(format!(
                                    "read: {}: invalid file descriptor specification",
                                    lossy(&val)
                                ));
                                return Ok(1);
                            }
                        },
                        b'a' => array = Some(val),
                        _ => initial = val, // -i: with -e
                    }
                }
                _ => {
                    sh.error(format!("read: -{}: invalid option", c as char));
                    return usage(sh);
                }
            }
        }
        i += 1;
    }
    let names: Vec<Vec<u8>> = if i < a.len() {
        a[i..].to_vec()
    } else {
        vec![b"REPLY".to_vec()]
    };
    for name in names.iter().chain(array.as_ref()) {
        if !is_name(name) {
            sh.error(format!("read: `{}': not a valid identifier", lossy(name)));
            return Ok(1);
        }
    }
    // `-e`: the line editor reads the line (the prompt is its own).
    let mut edited: Option<std::collections::VecDeque<u8>> = None;
    if editor && sys::isatty(fd) && nchars.is_none() {
        let p = prompt.take().unwrap_or_default();
        match crate::edit::read_line_edited(sh, fd, &p, &initial) {
            Ok(l) => edited = Some(l.unwrap_or_default().into()),
            Err(n) => {
                // Ctrl-C: the trap runs; the rest of an interactive line
                // is dropped, a script gets the signal.
                let trapped = crate::edit::sigint_trap(sh)?;
                sh.status = n;
                if sh.opts.interactive && !sh.is_child {
                    return Err(Flow::Discard(false));
                }
                if !trapped {
                    crate::trap::set_pending(sys::sig::SIGINT);
                }
                return Ok(n);
            }
        }
    }
    if let Some(p) = &prompt
        && sys::isatty(fd)
    {
        let _ = sys::write_all(2, p);
    }
    if timeout == Some(std::time::Duration::ZERO) {
        // Only tells whether input is waiting.
        return Ok(if wait_readable(fd, std::time::Duration::ZERO) {
            0
        } else {
            1
        });
    }
    if nchars == Some(0) {
        for name in &names {
            sh.set_var(name, Vec::new())?;
        }
        return Ok(0);
    }
    let guard = edited
        .is_none()
        .then(|| TermGuard::new(fd, silent, nchars.is_some()));
    let deadline = timeout.map(|t| crate::builtins_misc::monotonic_now() + t);
    let mut line = Vec::new();
    let mut got_eof = true;
    let mut timed_out = false;
    let mut count = 0usize;
    let mut b = [0u8; 1];
    let read_error = std::cell::Cell::new(None);
    let mut next = |b: &mut [u8; 1]| -> Option<bool> {
        if let Some(q) = edited.as_mut() {
            return Some(match q.pop_front() {
                Some(c) => {
                    b[0] = c;
                    true
                }
                None => false,
            });
        }
        if let Some(d) = deadline {
            let left = d.saturating_sub(crate::builtins_misc::monotonic_now());
            if left.is_zero() || !wait_readable(fd, left) {
                return None;
            }
        }
        Some(match sys::read(fd, b) {
            Ok(n) => n == 1,
            Err(e) => {
                read_error.set(Some(e));
                false
            }
        })
    };
    loop {
        if let Some(n) = nchars
            && count >= n
        {
            got_eof = false;
            break;
        }
        match next(&mut b) {
            None => {
                timed_out = true;
                break;
            }
            Some(false) => break,
            Some(true) => {}
        }
        let c = b[0];
        if c & 0xc0 != 0x80 {
            count += 1;
        }
        if c == b'\\' && !raw && !exact {
            match next(&mut b) {
                None => {
                    timed_out = true;
                    break;
                }
                Some(false) => break,
                Some(true) => {}
            }
            if b[0] != b'\n' {
                line.push(0xff);
                line.push(b[0]);
            } else {
                count -= 1;
            }
            continue;
        }
        if c == delim && !exact {
            got_eof = false;
            break;
        }
        line.push(c);
    }
    drop(guard);
    if let Some(e) = read_error.take() {
        sh.error(format!("read: {fd}: read error: {}", sys::strerror(e)));
        return Ok(1);
    }
    if exact {
        let v = line.clone();
        sh.set_var(&names[0], v)?;
        for name in &names[1..] {
            sh.set_var(name, Vec::new())?;
        }
        return Ok(if timed_out {
            142
        } else if got_eof {
            1
        } else {
            0
        });
    }
    // 0xff marks an escaped byte (not a separator); drop the markers when
    // storing. Bytes 0xff in the input are kept only with -r.
    let ifs = sh.ifs();
    let is_sep = |l: &[u8], k: usize| ifs.contains(&l[k]) && (raw || k == 0 || l[k - 1] != 0xff);
    let unmark = |s: &[u8]| -> Vec<u8> {
        if raw {
            return s.to_vec();
        }
        let mut o = Vec::with_capacity(s.len());
        let mut k = 0;
        while k < s.len() {
            if s[k] == 0xff && k + 1 < s.len() {
                k += 1;
            }
            o.push(s[k]);
            k += 1;
        }
        o
    };
    let mut pos = 0;
    let ws = |c: u8| matches!(c, b' ' | b'\t' | b'\n') && ifs.contains(&c);
    // Past the separator at `k`: IFS whitespace, at most one other IFS
    // character, IFS whitespace.
    let skip_sep = |l: &[u8], mut k: usize| {
        while k < l.len() && ws(l[k]) {
            k += 1;
        }
        if k < l.len() && is_sep(l, k) && !ws(l[k]) {
            k += 1;
            while k < l.len() && ws(l[k]) {
                k += 1;
            }
        }
        k
    };
    let status = if timed_out {
        142
    } else if got_eof {
        1
    } else {
        0
    };
    if let Some(name) = array {
        // `read -a`: every field is an element.
        let mut fields = Vec::new();
        loop {
            while pos < line.len() && ws(line[pos]) {
                pos += 1;
            }
            if pos >= line.len() {
                break;
            }
            let start = pos;
            while pos < line.len() && !is_sep(&line, pos) {
                pos += 1;
            }
            fields.push(unmark(&line[start..pos]));
            pos = skip_sep(&line, pos);
        }
        sh.set_array_var(&name, fields)?;
        return Ok(status);
    }
    for (n, name) in names.iter().enumerate() {
        while pos < line.len() && ws(line[pos]) {
            pos += 1;
        }
        let value = if n + 1 == names.len() {
            let mut end = line.len();
            while end > pos && ws(line[end - 1]) && (raw || end < 2 || line[end - 2] != 0xff) {
                end -= 1;
            }
            // One field and the separator after it: the separator goes
            // (`IFS=: read a b <<< 1:2:` sets b to 2).
            let rest = &line[..end];
            let mut field_end = pos;
            while field_end < end && !is_sep(rest, field_end) {
                field_end += 1;
            }
            if field_end < end && skip_sep(rest, field_end) == end {
                end = field_end;
            }
            let v = unmark(&line[pos..end]);
            pos = line.len();
            v
        } else {
            let start = pos;
            while pos < line.len() && !is_sep(&line, pos) {
                pos += 1;
            }
            let v = unmark(&line[start..pos]);
            pos = skip_sep(&line, pos);
            v
        };
        if !is_name(name) {
            sh.error(format!("read: `{}': not a valid identifier", lossy(name)));
            return Ok(2);
        }
        sh.set_var(name, value)?;
    }
    Ok(if timed_out {
        142
    } else if got_eof {
        1
    } else {
        0
    })
}

fn command(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut i = 1;
    let (mut short, mut verbose, mut default_path) = (false, false, false);
    while let Some(arg) = a.get(i) {
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' {
            break;
        }
        for &c in &arg[1..] {
            match c {
                b'v' => short = true,
                b'V' => verbose = true,
                b'p' => default_path = true,
                _ => {
                    sh.error(format!("command: -{}: invalid option", c as char));
                    crate::builtins::usage("command: usage: command [-pVv] command [arg ...]");
                    return Ok(2);
                }
            }
        }
        i += 1;
    }
    let args = &a[i..];
    if args.is_empty() {
        return Ok(0);
    }
    if default_path && sh.opts.restricted {
        sh.error("command: -p: restricted");
        return Ok(1);
    }
    const STD_PATH: &[u8] = b"/bin:/usr/bin:/sbin:/usr/sbin";
    let saved_path = if default_path {
        let old = sh.vars.get(b"PATH").map(<[u8]>::to_vec);
        if sh.vars.set(b"PATH", STD_PATH).is_ok() {
            sh.resolver.clear();
            Some(old)
        } else {
            None
        }
    } else {
        None
    };
    let r = command_inner(sh, args, short, verbose);
    if let Some(old) = saved_path {
        match old {
            Some(p) => {
                let _ = sh.vars.set(b"PATH", p);
            }
            None => {
                let _ = sh.vars.unset(b"PATH");
            }
        }
        sh.resolver.clear();
    }
    r
}

fn command_inner(sh: &mut Shell, args: &[Vec<u8>], short: bool, verbose: bool) -> Exec {
    if short || verbose {
        let mut any = false;
        let mut buf = Vec::new();
        for name in args {
            let n = lossy(name).into_owned();
            let line = match classify(sh, name) {
                None => {
                    if verbose {
                        sh.error(format!("command: {n}: not found"));
                    }
                    continue;
                }
                Some(k) if verbose => match k {
                    Kind::Alias(v) => format!("{n} is aliased to `{}'\n", lossy(&v)),
                    Kind::Keyword => format!("{n} is a shell keyword\n"),
                    // "special" only in posix mode (bash).
                    Kind::Special if sh.opts.posix => format!("{n} is a special shell builtin\n"),
                    Kind::Special => format!("{n} is a shell builtin\n"),
                    // With its definition, as `type`.
                    Kind::Function => {
                        let mut t = format!("{n} is a function\n");
                        if let Some(b) = sh.funcs.get(name.as_slice()).cloned() {
                            t.push_str(&crate::print::function(name, &b));
                        }
                        t
                    }
                    Kind::Builtin => format!("{n} is a shell builtin\n"),
                    Kind::File(f) => format!("{n} is {}\n", lossy(&f)),
                    Kind::Applet => format!("{n} is an azsh applet\n"),
                },
                Some(Kind::Alias(v)) => {
                    let mut l = b"alias ".to_vec();
                    l.extend_from_slice(name);
                    l.push(b'=');
                    l.extend_from_slice(&crate::builtins_misc::single_quote(&v));
                    String::from_utf8_lossy(&l).into_owned() + "\n"
                }
                Some(Kind::File(f)) => format!("{}\n", lossy(&f)),
                Some(_) => format!("{n}\n"),
            };
            any = true;
            buf.extend_from_slice(line.as_bytes());
            out(&std::mem::take(&mut buf));
        }
        return Ok(if any { 0 } else { 1 });
    }
    // Run without looking at functions.
    let name = args[0].as_slice();
    if let Some(b) = special_enabled(sh, name).or_else(|| regular_enabled(sh, name)) {
        return call(sh, b, args);
    }
    run_external(sh, args)
}

fn builtin(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let Some(name) = a.get(1) else { return Ok(0) };
    match special_enabled(sh, name).or_else(|| regular_enabled(sh, name)) {
        Some(b) => call(sh, b, &a[1..]),
        None => {
            sh.error(format!("builtin: {}: not a shell builtin", lossy(name)));
            Ok(1)
        }
    }
}

/// Runs an external command (or applet) by name, from a builtin.
fn run_external(sh: &mut Shell, argv: &[Vec<u8>]) -> Exec {
    use crate::ast::{Command, SimpleCommand, WordPart};
    // Reuse the normal path with quoted words, so nothing is expanded
    // again; functions are skipped by hiding them for the call.
    let words = argv
        .iter()
        .map(|w| vec![WordPart::Quoted(w.clone())])
        .collect();
    let cmd = Command::Simple(SimpleCommand {
        assigns: Vec::new(),
        words,
        redirects: Vec::new(),
        line: 0,
    });
    let funcs = std::mem::take(&mut sh.funcs);
    let r = sh.run_command(&cmd);
    sh.funcs = funcs;
    r
}

fn umask(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let set = |m: u32| -> u32 {
        // SAFETY: umask only changes the process's file creation mask.
        unsafe { oscall::raw::linux::syscall!(UMASK, m) }.unwrap_or(0) as u32
    };
    let cur = set(0o022);
    set(cur);
    let (mut symbolic, mut reusable) = (false, false);
    let mut i = 1;
    while let Some(arg) = a.get(i) {
        match arg.as_slice() {
            b"--" => {
                i += 1;
                break;
            }
            [b'-', opts @ ..] if !opts.is_empty() && opts.iter().all(|c| b"Sp".contains(c)) => {
                symbolic |= opts.contains(&b'S');
                reusable |= opts.contains(&b'p');
            }
            [b'-', c, ..] => {
                sh.error(format!("umask: -{}: invalid option", *c as char));
                crate::builtins::usage("umask: usage: umask [-p] [-S] [mode]");
                return Ok(2);
            }
            _ => break,
        }
        i += 1;
    }
    let Some(m) = a.get(i) else {
        let shown = if symbolic {
            let allowed = !cur & 0o777;
            let who = |shift: u32, c: char| {
                let p = (allowed >> shift) & 7;
                let mut t = format!("{c}=");
                for (bit, l) in [(4, 'r'), (2, 'w'), (1, 'x')] {
                    if p & bit != 0 {
                        t.push(l);
                    }
                }
                t
            };
            format!("{},{},{}", who(6, 'u'), who(3, 'g'), who(0, 'o'))
        } else {
            format!("{cur:04o}")
        };
        let prefix = match (reusable, symbolic) {
            (true, true) => "umask -S ",
            (true, false) => "umask ",
            _ => "",
        };
        return Ok(out(format!("{prefix}{shown}\n").as_bytes()));
    };
    if m.first().is_some_and(u8::is_ascii_digit) {
        return match std::str::from_utf8(m)
            .ok()
            .and_then(|s| u32::from_str_radix(s, 8).ok())
        {
            Some(v) if v <= 0o777 => {
                set(v);
                Ok(0)
            }
            _ => {
                sh.error(format!("umask: {}: octal number out of range", lossy(m)));
                Ok(1)
            }
        };
    }
    match symbolic_umask(m, cur) {
        Ok(v) => {
            set(v);
            if symbolic {
                return umask(sh, &[b"umask".to_vec(), b"-S".to_vec()]);
            }
            Ok(0)
        }
        Err(e) => {
            sh.error(format!("umask: {e}"));
            Ok(1)
        }
    }
}

/// A symbolic `umask` mode (`u=rwx,g+w,o-rwx`, `g=u`) applied to the
/// mask `cur`.
fn symbolic_umask(mode: &[u8], cur: u32) -> Result<u32, String> {
    let mut allowed = !cur & 0o777;
    let bad = |what: &str, c: Option<&u8>| {
        let c = c.map_or('\0', |&c| c as char);
        format!("`{c}': invalid symbolic mode {what}")
    };
    for clause in mode.split(|&c| c == b',') {
        let mut i = 0;
        let mut who = 0;
        while let Some(c) = clause.get(i) {
            who |= match c {
                b'u' => 0o700,
                b'g' => 0o070,
                b'o' => 0o007,
                b'a' => 0o777,
                _ => break,
            };
            i += 1;
        }
        if who == 0 {
            who = 0o777;
        }
        loop {
            let op = clause.get(i);
            if !op.is_some_and(|c| b"+-=".contains(c)) {
                return Err(bad("operator", op));
            }
            i += 1;
            let mut bits = 0;
            while let Some(c) = clause.get(i) {
                // `g=u`: the permissions `u` has.
                let copy = |shift: u32| ((allowed >> shift) & 7) * 0o111;
                bits |= match c {
                    b'r' => 0o444,
                    b'w' => 0o222,
                    b'x' => 0o111,
                    b'u' => copy(6),
                    b'g' => copy(3),
                    b'o' => copy(0),
                    b'+' | b'-' | b'=' => break,
                    _ => return Err(bad("character", Some(c))),
                };
                i += 1;
            }
            match op {
                Some(b'+') => allowed |= bits & who,
                Some(b'-') => allowed &= !(bits & who),
                _ => allowed = (allowed & !who) | (bits & who),
            }
            if i >= clause.len() {
                break;
            }
        }
    }
    Ok(!allowed & 0o777)
}
