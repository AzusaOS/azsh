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
        b"export" => export,
        b"readonly" => readonly,
        b"return" => return_,
        b"set" => set,
        b"shift" => shift,
        b"trap" => trap,
        b"unset" => unset,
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
        b"printf" => printf,
        b"test" => |sh, a| Ok(crate::test::test(sh, &a[1..])),
        b"[" => bracket,
        b"type" => type_,
        b"hash" => hash,
        b"read" => read,
        b"local" => local,
        b"wait" => wait,
        b"command" => command,
        b"builtin" => builtin,
        b"source" => dot,
        b"umask" => umask,
        _ => return None,
    })
}

/// Names of every builtin, for `type` and completion.
pub const NAMES: &[&str] = &[
    ":", ".", "[", "break", "builtin", "cd", "command", "continue", "echo", "eval", "exec", "exit",
    "export", "false", "hash", "local", "printf", "pwd", "read", "readonly", "return", "set",
    "shift", "source", "test", "trap", "true", "type", "umask", "unset", "wait",
];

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
    let status = sh.status;
    let n = match num_arg(sh, "exit", a.get(1), status as i64) {
        Ok(n) => n,
        Err(_) => return Err(Flow::Exit(2)),
    };
    Err(Flow::Exit((n & 0xff) as i32))
}

fn return_(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if sh.func_depth == 0 && sh.source_depth == 0 {
        sh.error("return: can only `return' from a function or sourced script");
        return Ok(1);
    }
    let status = sh.status;
    let n = num_arg(sh, "return", a.get(1), status as i64)?;
    Err(Flow::Return((n & 0xff) as i32))
}

fn loop_count(sh: &Shell, name: &str, a: &[Vec<u8>]) -> Result<u32, Flow> {
    let n = num_arg(sh, name, a.get(1), 1)?;
    if n < 1 {
        sh.error(format!("{name}: {n}: loop count out of range"));
        return Err(Flow::Error(1));
    }
    Ok((n as u32).min(sh.loop_depth.max(1)))
}

fn break_(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if sh.loop_depth == 0 {
        return Ok(0);
    }
    Err(Flow::Break(loop_count(sh, "break", a)?))
}

fn continue_(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if sh.loop_depth == 0 {
        return Ok(0);
    }
    Err(Flow::Continue(loop_count(sh, "continue", a)?))
}

fn eval(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let src = a[1..].join(&b' ');
    sh.run_source(&src)
}

fn dot(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let Some(file) = a.get(1) else {
        sh.error(".: filename argument required");
        return Ok(2);
    };
    let path = if file.contains(&b'/') {
        file.clone()
    } else {
        let p = sh.vars.get(b"PATH").unwrap_or_default().to_vec();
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
        found.unwrap_or_else(|| file.clone())
    };
    let args = (a.len() > 2).then(|| a[2..].to_vec());
    sh.source_file(&path, args)
}

fn shift(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let n = num_arg(sh, "shift", a.get(1), 1)?;
    if n < 0 || n as usize > sh.positional.len() {
        return Ok(1);
    }
    sh.positional.drain(..n as usize);
    Ok(0)
}

/// Splits `NAME=value` into its parts.
fn split_assign(arg: &[u8]) -> (&[u8], Option<&[u8]>) {
    match arg.iter().position(|&b| b == b'=') {
        Some(i) => (&arg[..i], Some(&arg[i + 1..])),
        None => (arg, None),
    }
}

fn shell_quote(v: &[u8]) -> Vec<u8> {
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

fn print_vars(sh: &Shell, prefix: &str, filter: impl Fn(&crate::vars::Var) -> bool) -> i32 {
    let mut list: Vec<_> = sh.vars.iter().filter(|(_, v)| filter(v)).collect();
    list.sort_by(|a, b| a.0.cmp(b.0));
    let mut buf = Vec::new();
    for (k, v) in list {
        buf.extend_from_slice(prefix.as_bytes());
        buf.extend_from_slice(k);
        if let Some(val) = &v.value {
            buf.push(b'=');
            buf.extend_from_slice(&shell_quote(val));
        }
        buf.push(b'\n');
    }
    out(&buf)
}

fn export(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut unexport = false;
    let mut args = &a[1..];
    while let Some(o) = args.first() {
        match o.as_slice() {
            b"-n" => unexport = true,
            b"-p" => {}
            b"--" => {
                args = &args[1..];
                break;
            }
            _ => break,
        }
        args = &args[1..];
    }
    if args.is_empty() {
        return Ok(print_vars(sh, "export ", |v| v.exported));
    }
    let mut status = 0;
    for arg in args {
        let (name, value) = split_assign(arg);
        if !is_name(name) {
            sh.error(format!("export: `{}': not a valid identifier", lossy(arg)));
            status = 1;
            continue;
        }
        if let Some(v) = value
            && sh.set_var(name, v).is_err()
        {
            status = 1;
            continue;
        }
        sh.vars.export(name, !unexport);
    }
    Ok(status)
}

fn readonly(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let args: Vec<_> = a[1..].iter().filter(|x| x.as_slice() != b"-p").collect();
    if args.is_empty() {
        return Ok(print_vars(sh, "readonly ", |v| v.readonly));
    }
    let mut status = 0;
    for arg in args {
        let (name, value) = split_assign(arg);
        if !is_name(name) {
            sh.error(format!(
                "readonly: `{}': not a valid identifier",
                lossy(arg)
            ));
            status = 1;
            continue;
        }
        if let Some(v) = value
            && sh.set_var(name, v).is_err()
        {
            status = 1;
            continue;
        }
        sh.vars.set_readonly(name);
    }
    Ok(status)
}

fn local(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if sh.func_depth == 0 {
        sh.error("local: can only be used in a function");
        return Ok(1);
    }
    let mut status = 0;
    for arg in &a[1..] {
        let (name, value) = split_assign(arg);
        if !is_name(name) {
            sh.error(format!("local: `{}': not a valid identifier", lossy(arg)));
            status = 1;
            continue;
        }
        sh.vars.make_local(name);
        if let Some(v) = value
            && sh.set_var(name, v).is_err()
        {
            status = 1;
        }
    }
    Ok(status)
}

fn unset(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut funcs = false;
    let mut status = 0;
    for arg in &a[1..] {
        match arg.as_slice() {
            b"-f" => funcs = true,
            b"-v" => funcs = false,
            name => {
                if funcs {
                    sh.funcs.remove(name);
                } else if sh.vars.unset(name).is_err() {
                    sh.error(format!(
                        "unset: {}: cannot unset: readonly variable",
                        lossy(name)
                    ));
                    status = 1;
                } else if name == b"PATH" {
                    sh.resolver.clear();
                }
            }
        }
    }
    Ok(status)
}

fn set_option(sh: &mut Shell, c: u8, on: bool) -> bool {
    let o = &mut sh.opts;
    match c {
        b'e' => o.errexit = on,
        b'u' => o.nounset = on,
        b'x' => o.xtrace = on,
        b'f' => o.noglob = on,
        b'C' => o.noclobber = on,
        b'n' => o.noexec = on,
        _ => return false,
    }
    true
}

fn set_long_option(sh: &mut Shell, name: &[u8], on: bool) -> bool {
    let c = match name {
        b"errexit" => b'e',
        b"nounset" => b'u',
        b"xtrace" => b'x',
        b"noglob" => b'f',
        b"noclobber" => b'C',
        b"noexec" => b'n',
        b"pipefail" => {
            sh.opts.pipefail = on;
            return true;
        }
        _ => return false,
    };
    set_option(sh, c, on)
}

fn set(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if a.len() == 1 {
        let mut list: Vec<_> = sh.vars.iter().filter(|(_, v)| v.value.is_some()).collect();
        list.sort_by(|x, y| x.0.cmp(y.0));
        let mut buf = Vec::new();
        for (k, v) in list {
            buf.extend_from_slice(k);
            buf.push(b'=');
            buf.extend_from_slice(&shell_quote(v.value.as_deref().unwrap_or_default()));
            buf.push(b'\n');
        }
        return Ok(out(&buf));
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
            i += 1;
            break;
        }
        if &arg[1..] == b"o" {
            i += 1;
            match a.get(i) {
                Some(name) => {
                    if !set_long_option(sh, name, on) {
                        sh.error(format!("set: {}: invalid option name", lossy(name)));
                        return Ok(2);
                    }
                }
                None => {
                    let o = sh.opts;
                    let mut buf = String::new();
                    for (n, v) in [
                        ("errexit", o.errexit),
                        ("noclobber", o.noclobber),
                        ("noexec", o.noexec),
                        ("noglob", o.noglob),
                        ("nounset", o.nounset),
                        ("pipefail", o.pipefail),
                        ("xtrace", o.xtrace),
                    ] {
                        buf.push_str(&format!("{n:<15} {}\n", if v { "on" } else { "off" }));
                    }
                    return Ok(out(buf.as_bytes()));
                }
            }
        } else {
            for &c in &arg[1..] {
                if !set_option(sh, c, on) {
                    sh.error(format!("set: -{}: invalid option", c as char));
                    return Ok(2);
                }
            }
        }
        i += 1;
    }
    if i < a.len() {
        sh.positional = a[i..].to_vec();
    }
    Ok(0)
}

fn trap(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if a.len() == 1 {
        if let Some(t) = &sh.exit_trap {
            let mut line = b"trap -- ".to_vec();
            line.extend_from_slice(&shell_quote(t));
            line.extend_from_slice(b" EXIT\n");
            return Ok(out(&line));
        }
        return Ok(0);
    }
    let (action, sigs) = if a.len() == 2 {
        (None, &a[1..])
    } else {
        (Some(&a[1]), &a[2..])
    };
    let mut status = 0;
    for s in sigs {
        match s.as_slice() {
            b"EXIT" | b"0" => {
                sh.exit_trap = match action {
                    None => None,
                    Some(act) if act == b"-" => None,
                    Some(act) => Some(act.clone()),
                };
            }
            other => {
                sh.error(format!(
                    "trap: {}: signal traps are not supported yet",
                    lossy(other)
                ));
                status = 1;
            }
        }
    }
    Ok(status)
}

fn cd(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let args: Vec<_> = a[1..]
        .iter()
        .filter(|x| !matches!(x.as_slice(), b"-L" | b"-P"))
        .collect();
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
        Some(d) => (*d).clone(),
    };
    if let Err(e) = sys::chdir(&target) {
        sh.error(format!("cd: {}: {}", lossy(&target), sys::strerror(e)));
        return Ok(1);
    }
    let old = sh.vars.get(b"PWD").map(<[u8]>::to_vec);
    if let Some(o) = old {
        let _ = sh.set_var(b"OLDPWD", o);
    }
    if let Ok(cwd) = sys::getcwd() {
        let _ = sh.set_var(b"PWD", cwd.clone());
        if print {
            let mut l = cwd;
            l.push(b'\n');
            out(&l);
        }
    }
    Ok(0)
}

fn pwd(sh: &mut Shell, _: &[Vec<u8>]) -> Exec {
    match sys::getcwd() {
        Ok(mut cwd) => {
            cwd.push(b'\n');
            Ok(out(&cwd))
        }
        Err(e) => {
            sh.error(format!("pwd: {}", sys::strerror(e)));
            Ok(1)
        }
    }
}

/// Interprets the backslash escapes of `echo -e` and `printf %b`.
/// Returns `false` when `\c` asked to stop all output.
pub fn escapes(s: &[u8], out: &mut Vec<u8>) -> bool {
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        i += 1;
        if c != b'\\' || i >= s.len() {
            out.push(c);
            continue;
        }
        let e = s[i];
        i += 1;
        match e {
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'r' => out.push(b'\r'),
            b'a' => out.push(7),
            b'b' => out.push(8),
            b'e' | b'E' => out.push(27),
            b'f' => out.push(12),
            b'v' => out.push(11),
            b'\\' => out.push(b'\\'),
            b'c' => return false,
            b'0' => {
                let mut v = 0u32;
                let mut n = 0;
                while n < 3 && i < s.len() && (b'0'..=b'7').contains(&s[i]) {
                    v = v * 8 + u32::from(s[i] - b'0');
                    i += 1;
                    n += 1;
                }
                out.push(v as u8);
            }
            b'x' => {
                let mut v = 0u32;
                let mut n = 0;
                while n < 2 && i < s.len() && s[i].is_ascii_hexdigit() {
                    v = v * 16 + (s[i] as char).to_digit(16).unwrap_or(0);
                    i += 1;
                    n += 1;
                }
                if n == 0 {
                    out.extend_from_slice(b"\\x");
                } else {
                    out.push(v as u8);
                }
            }
            _ => {
                out.push(b'\\');
                out.push(e);
            }
        }
    }
    true
}

fn echo(_: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut newline = true;
    let mut interpret = false;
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

fn printf(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let Some(fmt) = a.get(1) else {
        sh.error("printf: usage: printf format [arguments]");
        return Ok(2);
    };
    let args = &a[2..];
    let mut buf = Vec::new();
    let mut ai = 0;
    let mut status = 0;
    loop {
        let start_ai = ai;
        let mut i = 0;
        while i < fmt.len() {
            let c = fmt[i];
            if c == b'\\' {
                let end = (i + 2).min(fmt.len());
                let mut j = end;
                // Octal and hex escapes take more bytes.
                if fmt.get(i + 1) == Some(&b'0') || fmt.get(i + 1) == Some(&b'x') {
                    while j < fmt.len() && j < i + 5 && fmt[j].is_ascii_hexdigit() {
                        j += 1;
                    }
                }
                if !escapes(&fmt[i..j], &mut buf) {
                    return Ok(out(&buf));
                }
                i = j;
                continue;
            }
            if c != b'%' {
                buf.push(c);
                i += 1;
                continue;
            }
            i += 1;
            if fmt.get(i) == Some(&b'%') {
                buf.push(b'%');
                i += 1;
                continue;
            }
            let spec_start = i;
            while i < fmt.len() && b"-+ #0".contains(&fmt[i]) {
                i += 1;
            }
            while i < fmt.len() && (fmt[i].is_ascii_digit() || fmt[i] == b'.') {
                i += 1;
            }
            let Some(&conv) = fmt.get(i) else {
                buf.push(b'%');
                buf.extend_from_slice(&fmt[spec_start..]);
                break;
            };
            i += 1;
            let flags_width = &fmt[spec_start..i - 1];
            let arg = args.get(ai).map_or(&[][..], Vec::as_slice);
            ai += 1;
            let formatted = match conv {
                b's' => arg.to_vec(),
                b'b' => {
                    let mut o = Vec::new();
                    escapes(arg, &mut o);
                    o
                }
                b'c' => arg.first().map(|c| vec![*c]).unwrap_or_default(),
                b'd' | b'i' | b'u' | b'x' | b'X' | b'o' => {
                    let n = if arg.is_empty() {
                        0
                    } else if let Some(ch) =
                        arg.strip_prefix(b"'").or_else(|| arg.strip_prefix(b"\""))
                    {
                        ch.first().copied().unwrap_or(0) as i64
                    } else {
                        match crate::arith::parse_number(arg.trim_ascii()) {
                            Some(n) => n,
                            None => {
                                sh.error(format!("printf: {}: invalid number", lossy(arg)));
                                status = 1;
                                0
                            }
                        }
                    };
                    match conv {
                        b'x' => format!("{n:x}"),
                        b'X' => format!("{n:X}"),
                        b'o' => format!("{n:o}"),
                        _ => n.to_string(),
                    }
                    .into_bytes()
                }
                _ => {
                    sh.error(format!(
                        "printf: %{}: invalid format character",
                        conv as char
                    ));
                    return Ok(1);
                }
            };
            pad(&mut buf, &formatted, flags_width, conv);
        }
        if ai == start_ai || ai >= args.len() {
            break;
        }
    }
    let r = out(&buf);
    Ok(if status != 0 { status } else { r })
}

/// Applies `-`, `0`, width and precision to a formatted value.
fn pad(buf: &mut Vec<u8>, val: &[u8], spec: &[u8], conv: u8) {
    let left = spec.contains(&b'-');
    let zero = spec.first() == Some(&b'0')
        || spec
            .iter()
            .take_while(|c| !c.is_ascii_digit() || **c == b'0')
            .any(|c| *c == b'0');
    let digits: Vec<u8> = spec
        .iter()
        .copied()
        .filter(|c| c.is_ascii_digit() || *c == b'.')
        .collect();
    let (w, p) = match digits.iter().position(|&c| c == b'.') {
        Some(d) => (&digits[..d], Some(&digits[d + 1..])),
        None => (&digits[..], None),
    };
    let parse = |s: &[u8]| {
        std::str::from_utf8(s)
            .ok()
            .and_then(|x| x.parse::<usize>().ok())
    };
    let width = parse(w.strip_prefix(b"0").unwrap_or(w)).unwrap_or(0);
    let mut v = val.to_vec();
    if let Some(p) = p
        && matches!(conv, b's' | b'b')
    {
        v.truncate(parse(p).unwrap_or(0));
    }
    if v.len() >= width {
        buf.extend_from_slice(&v);
    } else if left {
        buf.extend_from_slice(&v);
        buf.resize(buf.len() + width - v.len(), b' ');
    } else if zero && !matches!(conv, b's' | b'b' | b'c') {
        let (sign, digits) = if v.first() == Some(&b'-') {
            (&v[..1], &v[1..])
        } else {
            (&v[..0], &v[..])
        };
        buf.extend_from_slice(sign);
        buf.resize(buf.len() + width - v.len(), b'0');
        buf.extend_from_slice(digits);
    } else {
        buf.resize(buf.len() + width - v.len(), b' ');
        buf.extend_from_slice(&v);
    }
}

fn bracket(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if a.last().map(Vec::as_slice) != Some(b"]") {
        sh.error("[: missing `]'");
        return Ok(2);
    }
    Ok(crate::test::test(sh, &a[1..a.len() - 1]))
}

/// What a command name is, for `type` and `command -v`.
enum Kind {
    Function,
    Special,
    Builtin,
    File(Vec<u8>),
    Applet,
    Keyword,
}

fn classify(sh: &mut Shell, name: &[u8]) -> Option<Kind> {
    const KEYWORDS: &[&[u8]] = &[
        b"if",
        b"then",
        b"else",
        b"elif",
        b"fi",
        b"case",
        b"esac",
        b"for",
        b"while",
        b"until",
        b"do",
        b"done",
        b"function",
        b"{",
        b"}",
        b"!",
        b"[[",
        b"]]",
        b"in",
    ];
    if KEYWORDS.contains(&name) {
        return Some(Kind::Keyword);
    }
    if special(name).is_some() || name == b"exec" {
        return Some(Kind::Special);
    }
    if sh.funcs.contains_key(name) {
        return Some(Kind::Function);
    }
    if regular(name).is_some() {
        return Some(Kind::Builtin);
    }
    if name.contains(&b'/') {
        return sys::is_executable(name).then(|| Kind::File(name.to_vec()));
    }
    let p = sh
        .vars
        .get(b"PATH")
        .unwrap_or(crate::path::DEFAULT_PATH)
        .to_vec();
    if let Some(f) = sh.resolver.find(name, &p) {
        return Some(Kind::File(f));
    }
    applets::find(name).map(|_| Kind::Applet)
}

fn type_(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut status = 0;
    let mut buf = Vec::new();
    for name in a[1..].iter().filter(|x| !x.starts_with(b"-")) {
        let n = lossy(name);
        let line = match classify(sh, name) {
            Some(Kind::Keyword) => format!("{n} is a shell keyword\n"),
            Some(Kind::Special) => format!("{n} is a special shell builtin\n"),
            Some(Kind::Function) => format!("{n} is a function\n"),
            Some(Kind::Builtin) => format!("{n} is a shell builtin\n"),
            Some(Kind::File(f)) => format!("{n} is {}\n", lossy(&f)),
            Some(Kind::Applet) => format!("{n} is an azsh applet\n"),
            None => {
                sh.error(format!("type: {n}: not found"));
                status = 1;
                continue;
            }
        };
        buf.extend_from_slice(line.as_bytes());
    }
    out(&buf);
    Ok(status)
}

fn hash(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if a.get(1).map(Vec::as_slice) == Some(b"-r") {
        sh.resolver.clear();
        return Ok(0);
    }
    if a.len() == 1 {
        let mut list: Vec<_> = sh
            .resolver
            .entries()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        list.sort();
        let mut buf = Vec::new();
        for (k, v) in list {
            buf.extend_from_slice(&k);
            buf.push(b'\t');
            buf.extend_from_slice(&v);
            buf.push(b'\n');
        }
        return Ok(out(&buf));
    }
    let p = sh
        .vars
        .get(b"PATH")
        .unwrap_or(crate::path::DEFAULT_PATH)
        .to_vec();
    let mut status = 0;
    for name in &a[1..] {
        if sh.resolver.find(name, &p).is_none() {
            sh.error(format!("hash: {}: not found", lossy(name)));
            status = 1;
        }
    }
    Ok(status)
}

fn read(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut raw = false;
    let mut i = 1;
    while let Some(arg) = a.get(i) {
        match arg.as_slice() {
            b"-r" => raw = true,
            b"-p" => {
                i += 1;
                if let Some(p) = a.get(i) {
                    let _ = sys::write_all(2, p);
                }
            }
            b"--" => {
                i += 1;
                break;
            }
            o if o.starts_with(b"-") => {
                sh.error(format!("read: {}: option not supported yet", lossy(o)));
                return Ok(2);
            }
            _ => break,
        }
        i += 1;
    }
    let names: Vec<Vec<u8>> = if i < a.len() {
        a[i..].to_vec()
    } else {
        vec![b"REPLY".to_vec()]
    };
    let mut line = Vec::new();
    let mut got_eof = true;
    let mut b = [0u8; 1];
    while let Ok(1) = sys::read(0, &mut b) {
        if b[0] == b'\\' && !raw {
            if let Ok(1) = sys::read(0, &mut b) {
                if b[0] != b'\n' {
                    line.push(0xff);
                    line.push(b[0]);
                }
                continue;
            }
            break;
        }
        if b[0] == b'\n' {
            got_eof = false;
            break;
        }
        line.push(b[0]);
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
    for (n, name) in names.iter().enumerate() {
        while pos < line.len() && ws(line[pos]) {
            pos += 1;
        }
        let value = if n + 1 == names.len() {
            let mut end = line.len();
            while end > pos && ws(line[end - 1]) && (raw || end < 2 || line[end - 2] != 0xff) {
                end -= 1;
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
            if pos < line.len() {
                pos += 1;
            }
            v
        };
        if !is_name(name) {
            sh.error(format!("read: `{}': not a valid identifier", lossy(name)));
            return Ok(2);
        }
        sh.set_var(name, value)?;
    }
    Ok(if got_eof { 1 } else { 0 })
}

fn wait(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if a.len() == 1 {
        while let Ok(Some((pid, _))) = sys::wait(-1, false) {
            sh.jobs.retain(|&p| p != pid);
        }
        sh.jobs.clear();
        return Ok(0);
    }
    let mut status = 0;
    for arg in &a[1..] {
        let Some(pid) = std::str::from_utf8(arg)
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            sh.error(format!("wait: `{}': not a pid", lossy(arg)));
            status = 2;
            continue;
        };
        status = match sys::wait(pid as i32, false) {
            Ok(Some((_, st))) => st.code(),
            _ => 127,
        };
        sh.jobs.retain(|&p| p != pid);
    }
    Ok(status)
}

fn command(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut i = 1;
    let mut describe = false;
    while let Some(arg) = a.get(i) {
        match arg.as_slice() {
            b"-v" | b"-V" => describe = true,
            b"-p" => {}
            b"--" => {
                i += 1;
                break;
            }
            _ => break,
        }
        i += 1;
    }
    let args = &a[i..];
    if args.is_empty() {
        return Ok(0);
    }
    if describe {
        let mut status = 0;
        let mut buf = Vec::new();
        for name in args {
            match classify(sh, name) {
                Some(Kind::File(f)) => buf.extend_from_slice(&f),
                Some(_) => buf.extend_from_slice(name),
                None => {
                    status = 1;
                    continue;
                }
            }
            buf.push(b'\n');
        }
        out(&buf);
        return Ok(status);
    }
    // Run without looking at functions.
    let name = args[0].as_slice();
    if let Some(b) = special(name).or_else(|| regular(name)) {
        return b(sh, args);
    }
    run_external(sh, args)
}

fn builtin(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let Some(name) = a.get(1) else { return Ok(0) };
    match special(name).or_else(|| regular(name)) {
        Some(b) => b(sh, &a[1..]),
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
    match a.get(1) {
        None => {
            let cur = set(0o022);
            set(cur);
            Ok(out(format!("{cur:04o}\n").as_bytes()))
        }
        Some(m) => match std::str::from_utf8(m)
            .ok()
            .and_then(|s| u32::from_str_radix(s, 8).ok())
        {
            Some(v) if v <= 0o777 => {
                set(v);
                Ok(0)
            }
            _ => {
                sh.error(format!(
                    "umask: {}: octal number expected (symbolic modes not supported yet)",
                    lossy(m)
                ));
                Ok(1)
            }
        },
    }
}
