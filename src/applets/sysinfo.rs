//! Applets about the system and the shell's own commands for exec'd use:
//! echo, printf, test, `[`, true, false, kill (through the builtins), env,
//! pwd, uname, id, date, which, clear.

use super::{environ, err, getenv, number, spawn, which_in, write_output};
use crate::Shell;
use crate::builtins::Builtin;
use crate::sys;

/// Runs builtin `f` in a fresh shell (exec'd use: `env echo`, `xargs
/// printf`...).
fn builtin(argv: &[Vec<u8>], f: Builtin) -> i32 {
    let mut sh = Shell::new(argv[0].clone(), true);
    sh.bare_errors = true;
    for e in environ() {
        if let Some(i) = e.iter().position(|&b| b == b'=') {
            let _ = sh.vars.set(&e[..i], &e[i + 1..]);
        }
    }
    match f(&mut sh, argv) {
        Ok(n) => n,
        Err(flow) => crate::shell::flow_status(flow).unwrap_or(1),
    }
}

pub fn echo(argv: &[Vec<u8>]) -> i32 {
    builtin(
        argv,
        crate::builtins::regular(b"echo").expect("echo builtin"),
    )
}

pub fn printf(argv: &[Vec<u8>]) -> i32 {
    builtin(argv, crate::printf::printf)
}

pub fn test(argv: &[Vec<u8>]) -> i32 {
    builtin(argv, |sh, a| crate::test::test(sh, &a[1..]))
}

pub fn test_bracket(argv: &[Vec<u8>]) -> i32 {
    builtin(argv, crate::builtins::regular(b"[").expect("[ builtin"))
}

pub fn kill(argv: &[Vec<u8>]) -> i32 {
    builtin(argv, crate::builtins_jobs::kill)
}

pub fn true_(_: &[Vec<u8>]) -> i32 {
    0
}

pub fn false_(_: &[Vec<u8>]) -> i32 {
    1
}

/// `env [-i] [-0] [-u NAME]... [-C DIR] [-S STRING] [NAME=VALUE]... [COMMAND [ARG]...]`
pub fn env(argv: &[Vec<u8>]) -> i32 {
    use super::HasArg::{No, Yes};
    const LONG: &[super::LongOpt] = &[
        ("ignore-environment", b'i', No),
        ("null", b'0', No),
        ("unset", b'u', Yes),
        ("chdir", b'C', Yes),
        ("split-string", b'S', Yes),
        ("debug", b'v', No),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, mut ops)) = super::getopt("env", argv, "i0u:C:S:v", LONG, true) else {
        return 125;
    };
    // A lone `-` is `-i`.
    let dash_i = ops.first().is_some_and(|o| o == b"-");
    if dash_i {
        ops.remove(0);
    }
    let mut env = environ();
    let mut nul = false;
    let mut dir = None;
    let mut split: Vec<Vec<u8>> = Vec::new();
    if dash_i {
        env.clear();
    }
    for (c, v) in &opts {
        let v = v.clone().unwrap_or_default();
        match c {
            b'h' => {
                return super::help("env", "[OPTION]... [-] [NAME=VALUE]... [COMMAND [ARG]...]");
            }
            b'V' => return super::version("env"),
            b'i' => env.clear(),
            b'0' => nul = true,
            b'u' => {
                if v.is_empty() || v.contains(&b'=') {
                    err(
                        "env",
                        format!("cannot unset {}: Invalid argument", super::quote(&v)),
                    );
                    return 125;
                }
                env.retain(|e| !(e.starts_with(&v) && e.get(v.len()) == Some(&b'=')));
            }
            b'C' => dir = Some(v),
            b'S' => split.extend(
                v.split(|b| b.is_ascii_whitespace())
                    .filter(|w| !w.is_empty())
                    .map(<[u8]>::to_vec),
            ),
            _ => {}
        }
    }
    let mut ops: Vec<Vec<u8>> = split.into_iter().chain(ops).collect();
    let mut i = 0;
    while let Some(a) = ops.get(i) {
        let Some(eq) = a.iter().position(|&b| b == b'=') else {
            break;
        };
        let name = &a[..eq + 1];
        env.retain(|e| !e.starts_with(name));
        env.push(a.clone());
        i += 1;
    }
    let cmd = ops.split_off(i);
    if cmd.is_empty() {
        if dir.is_some() {
            err("env", "must specify command with --chdir (-C)");
            super::usage_hint("env");
            return 125;
        }
        let mut out = Vec::new();
        for e in &env {
            out.extend_from_slice(e);
            out.push(if nul { 0 } else { b'\n' });
        }
        return i32::from(!write_output("env", &out));
    }
    if nul {
        err("env", "cannot specify --null (-0) with command");
        super::usage_hint("env");
        return 125;
    }
    if let Some(d) = dir {
        let old = sys::getcwd().ok();
        if let Err(e) = sys::chdir(&d) {
            err(
                "env",
                format!(
                    "cannot change directory to {}: {}",
                    super::qf(&d),
                    sys::strerror(e)
                ),
            );
            return 125;
        }
        let r = spawn("env", &cmd, &env);
        if let Some(o) = old {
            let _ = sys::chdir(&o);
        }
        return r;
    }
    spawn("env", &cmd, &env)
}

/// `pwd [-L|-P]`
pub fn pwd(argv: &[Vec<u8>]) -> i32 {
    let logical = argv[1..].iter().rev().find_map(|a| match a.as_slice() {
        b"-L" => Some(true),
        b"-P" => Some(false),
        _ => None,
    });
    let cwd = match sys::getcwd() {
        Ok(c) => c,
        Err(e) => {
            err("pwd", sys::strerror(e));
            return 1;
        }
    };
    let mut out = cwd.clone();
    if logical == Some(true)
        && let Some(p) = getenv(b"PWD")
        && p.starts_with(b"/")
        && !p.split(|&b| b == b'/').any(|c| c == b"." || c == b"..")
        && oscall::fs::canonicalize_vec(&p[..]).is_ok_and(|c| c == cwd)
    {
        out = p;
    }
    out.push(b'\n');
    i32::from(!write_output("pwd", &out))
}

/// `uname [-asnrvmpio]`
pub fn uname(argv: &[Vec<u8>]) -> i32 {
    use super::HasArg::No;
    const LONG: &[super::LongOpt] = &[
        ("all", b'a', No),
        ("kernel-name", b's', No),
        ("sysname", b's', No),
        ("nodename", b'n', No),
        ("kernel-release", b'r', No),
        ("release", b'r', No),
        ("kernel-version", b'v', No),
        ("machine", b'm', No),
        ("processor", b'p', No),
        ("hardware-platform", b'i', No),
        ("operating-system", b'o', No),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, ops)) = super::getopt("uname", argv, "asnrvmpio", LONG, false) else {
        return 1;
    };
    let mut flags: Vec<u8> = opts.iter().map(|o| o.0).collect();
    if flags.contains(&b'h') {
        return super::help("uname", "[OPTION]...");
    }
    if flags.contains(&b'V') {
        return super::version("uname");
    }
    if let Some(x) = ops.first() {
        err(
            "uname",
            format!("extra operand '{}'", String::from_utf8_lossy(x)),
        );
        super::usage_hint("uname");
        return 1;
    }
    let Ok(u) = oscall::process::linux::system_name() else {
        err("uname", "cannot get system name");
        return 1;
    };
    let all = flags.contains(&b'a');
    if all {
        flags.extend_from_slice(b"snrvmpio");
    } else if flags.is_empty() {
        flags = b"s".to_vec();
    }
    // The processor and platform, as the GNU uname of distributions that
    // patch it (Gentoo) reads them; `unknown` otherwise, as upstream.
    let cpuinfo = std::fs::read("/proc/cpuinfo").unwrap_or_default();
    let cpu_field = |key: &[u8]| -> Vec<u8> {
        cpuinfo
            .split(|&b| b == b'\n')
            .find_map(|l| {
                let (k, v) = l.split_at(l.iter().position(|&b| b == b':')?);
                (k.trim_ascii() == key).then(|| v[1..].trim_ascii().to_vec())
            })
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| b"unknown".to_vec())
    };
    let (processor, platform) = (cpu_field(b"model name"), cpu_field(b"vendor_id"));
    let mut parts: Vec<&[u8]> = Vec::new();
    for (c, v) in [
        (b's', u.system()),
        (b'n', u.host_name()),
        (b'r', u.release()),
        (b'v', u.version()),
        (b'm', u.machine()),
        (b'p', processor.as_slice()),
        (b'i', platform.as_slice()),
        (b'o', b"GNU/Linux".as_slice()),
    ] {
        // `-a` leaves out the unknown ones, as GNU.
        if flags.contains(&c) && !(all && v == b"unknown" && !opts.iter().any(|o| o.0 == c)) {
            parts.push(v);
        }
    }
    let mut out = parts.join(&b' ');
    out.push(b'\n');
    i32::from(!write_output("uname", &out))
}

/// The name of user or group `id` in `/etc/passwd` or `/etc/group`.
fn id_name(file: &str, id: u32) -> Option<Vec<u8>> {
    let data = std::fs::read(file).ok()?;
    let want = id.to_string();
    data.split(|&b| b == b'\n').find_map(|l| {
        let mut f = l.split(|&b| b == b':');
        let name = f.next()?;
        f.next()?;
        (f.next()? == want.as_bytes()).then(|| name.to_vec())
    })
}

/// The id of user `name` in `/etc/passwd`.
fn user_by_name(name: &[u8]) -> Option<(u32, u32)> {
    let data = std::fs::read("/etc/passwd").ok()?;
    data.split(|&b| b == b'\n').find_map(|l| {
        let f: Vec<&[u8]> = l.split(|&b| b == b':').collect();
        if f.len() < 4 || f[0] != name {
            return None;
        }
        Some((number(f[2])?, number(f[3])?))
    })
}

/// The supplementary groups of `user` (with primary group `gid`).
fn groups_of(user: &[u8], gid: u32) -> Vec<u32> {
    let mut v = vec![gid];
    if let Ok(data) = std::fs::read("/etc/group") {
        for l in data.split(|&b| b == b'\n') {
            let f: Vec<&[u8]> = l.split(|&b| b == b':').collect();
            if f.len() >= 4
                && f[3].split(|&b| b == b',').any(|m| m == user)
                && let Some(g) = number::<u32>(f[2])
                && !v.contains(&g)
            {
                v.push(g);
            }
        }
    }
    v
}

/// `id [-u|-g|-G] [-n] [-r] [USER]`
pub fn id(argv: &[Vec<u8>]) -> i32 {
    let Some((flags, ops)) = super::parse_flags("id", argv, b"ugGnr") else {
        return 1;
    };
    use oscall::process::linux as p;
    let (uid, gid, groups) = match ops.first() {
        Some(user) => match user_by_name(user).or_else(|| {
            let u = number::<u32>(user)?;
            let name = id_name("/etc/passwd", u)?;
            user_by_name(&name)
        }) {
            Some((u, g)) => {
                let name = id_name("/etc/passwd", u).unwrap_or_default();
                (u, g, groups_of(&name, g))
            }
            None => {
                err("id", format!("{}: no such user", super::quote(user)));
                return 1;
            }
        },
        None => {
            let (u, g) = if flags.contains(&b'r') {
                (p::user_id(), p::group_id())
            } else {
                (p::effective_user_id(), p::effective_group_id())
            };
            let mut gs = vec![g];
            for x in p::groups_vec().unwrap_or_default() {
                if !gs.contains(&x) {
                    gs.push(x);
                }
            }
            (u, g, gs)
        }
    };
    let names = flags.contains(&b'n');
    let show = |file: &str, id: u32| -> String {
        match id_name(file, id) {
            Some(n) if names => String::from_utf8_lossy(&n).into_owned(),
            _ => id.to_string(),
        }
    };
    let line = if flags.contains(&b'u') {
        show("/etc/passwd", uid)
    } else if flags.contains(&b'g') {
        show("/etc/group", gid)
    } else if flags.contains(&b'G') {
        groups
            .iter()
            .map(|&g| show("/etc/group", g))
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        let named = |file: &str, id: u32| match id_name(file, id) {
            Some(n) => format!("{id}({})", String::from_utf8_lossy(&n)),
            None => id.to_string(),
        };
        let gl: Vec<String> = groups.iter().map(|&g| named("/etc/group", g)).collect();
        format!(
            "uid={} gid={} groups={}",
            named("/etc/passwd", uid),
            named("/etc/group", gid),
            gl.join(",")
        )
    };
    i32::from(!write_output("id", format!("{line}\n").as_bytes()))
}

/// The time now, seconds and nanoseconds.
fn now() -> (i64, u32) {
    oscall::time::now().map_or((0, 0), |t| (t.secs, t.nanos))
}

/// The time whose local time (in `tz`) is `local` seconds after the epoch.
pub(super) fn local_to_utc(local: i64, tz: Option<&[u8]>) -> i64 {
    super::datetime::local_to_utc(local, tz)
}

/// A `date -d` string as seconds and nanoseconds, relative to `base`
/// (default: now).
pub(super) fn parse_datetime(s: &[u8], tz: Option<&[u8]>, base: Option<i64>) -> Option<(i64, u32)> {
    let now = base.map_or_else(now, |b| (b, 0));
    super::datetime::parse(s, tz, now)
}

/// [`super::datetime::date_extensions`].
pub(super) fn date_extensions_nanos(fmt: &[u8], tm: &crate::tz::Tm, nanos: u32) -> Vec<u8> {
    super::datetime::date_extensions(fmt, tm, nanos)
}

/// `date [-u] [-d STRING | -f FILE | -r FILE] [-R | -I[FMT] | --rfc-3339=FMT] [+FORMAT]`
pub fn date(argv: &[Vec<u8>]) -> i32 {
    use super::HasArg::{No, Optional, Yes};
    use super::quote;
    const LONG: &[super::LongOpt] = &[
        ("date", b'd', Yes),
        ("debug", 0x80, No),
        ("file", b'f', Yes),
        ("iso-8601", b'I', Optional),
        ("resolution", 0x81, No),
        ("reference", b'r', Yes),
        ("rfc-email", b'R', No),
        ("rfc-822", b'R', No),
        ("rfc-2822", b'R', No),
        ("rfc-3339", 0x82, Yes),
        ("set", b's', Yes),
        ("uct", b'u', No),
        ("utc", b'u', No),
        ("universal", b'u', No),
        ("help", 0x83, No),
        ("version", 0x84, No),
    ];
    let Some((opts, ops)) = super::getopt("date", argv, "d:f:I::r:Rs:u", LONG, false) else {
        return 1;
    };
    let mut utc = false;
    let mut dates: Vec<Vec<u8>> = Vec::new();
    let mut file: Option<Vec<u8>> = None;
    let mut reference: Option<Vec<u8>> = None;
    let mut set: Option<Vec<u8>> = None;
    let mut fmt: Option<Vec<u8>> = None;
    let mut resolution = false;
    let multiple = || {
        err("date", "multiple output formats specified");
        1
    };
    for (c, v) in &opts {
        let v = v.clone().unwrap_or_default();
        match c {
            b'd' => dates.push(v),
            b'f' => file = Some(v),
            b'r' => reference = Some(v),
            b's' => set = Some(v),
            b'u' => utc = true,
            0x81 => resolution = true,
            b'R' => {
                if fmt.is_some() {
                    return multiple();
                }
                fmt = Some(b"%a, %d %b %Y %H:%M:%S %z".to_vec());
            }
            b'I' => {
                if fmt.is_some() {
                    return multiple();
                }
                fmt = Some(match v.as_slice() {
                    b"" | b"date" | b"d" | b"da" | b"dat" => b"%Y-%m-%d".to_vec(),
                    b"hours" | b"h" | b"ho" | b"hou" | b"hour" => b"%Y-%m-%dT%H%:z".to_vec(),
                    b"minutes" | b"m" | b"mi" | b"min" | b"minu" | b"minut" | b"minute" => {
                        b"%Y-%m-%dT%H:%M%:z".to_vec()
                    }
                    b"seconds" | b"s" | b"se" | b"sec" | b"seco" | b"secon" | b"second" => {
                        b"%Y-%m-%dT%H:%M:%S%:z".to_vec()
                    }
                    b"ns" | b"n" => b"%Y-%m-%dT%H:%M:%S,%N%:z".to_vec(),
                    _ => {
                        err(
                            "date",
                            format!(
                                "invalid argument {} for {}",
                                quote(&v),
                                quote(b"--iso-8601")
                            ),
                        );
                        let valid = format!(
                            "Valid arguments are:\n  - {}\n  - {}\n  - {}\n  - {}\n  - {}\n",
                            quote(b"hours"),
                            quote(b"minutes"),
                            quote(b"date"),
                            quote(b"seconds"),
                            quote(b"ns")
                        );
                        let _ = sys::write_all(2, valid.as_bytes());
                        super::usage_hint("date");
                        return 1;
                    }
                });
            }
            0x82 => {
                if fmt.is_some() {
                    return multiple();
                }
                fmt = Some(match v.as_slice() {
                    b"date" => b"%Y-%m-%d".to_vec(),
                    b"seconds" => b"%Y-%m-%d %H:%M:%S%:z".to_vec(),
                    b"ns" => b"%Y-%m-%d %H:%M:%S.%N%:z".to_vec(),
                    _ => {
                        err(
                            "date",
                            format!(
                                "invalid argument {} for {}",
                                quote(&v),
                                quote(b"--rfc-3339")
                            ),
                        );
                        let valid = format!(
                            "Valid arguments are:\n  - {}\n  - {}\n  - {}\n",
                            quote(b"date"),
                            quote(b"seconds"),
                            quote(b"ns")
                        );
                        let _ = sys::write_all(2, valid.as_bytes());
                        super::usage_hint("date");
                        return 1;
                    }
                });
            }
            0x83 => return super::help("date", "[OPTION]... [+FORMAT]"),
            0x84 => return super::version("date"),
            _ => {}
        }
    }
    let mut ops = ops.into_iter();
    if let Some(first) = ops.next() {
        if let Some(f) = first.strip_prefix(b"+") {
            if fmt.is_some() {
                return multiple();
            }
            fmt = Some(f.to_vec());
        } else {
            // `date MMDDhhmm[[CC]YY][.ss]` sets the clock.
            set = Some(first);
        }
        if let Some(extra) = ops.next() {
            err("date", format!("extra operand {}", quote(&extra)));
            super::usage_hint("date");
            return 1;
        }
    }
    let sources = usize::from(!dates.is_empty())
        + usize::from(file.is_some())
        + usize::from(reference.is_some())
        + usize::from(resolution);
    if sources > 1 {
        err(
            "date",
            "the options to specify dates for printing are mutually exclusive",
        );
        super::usage_hint("date");
        return 1;
    }
    let mut tz = getenv(b"TZ");
    if utc {
        tz = Some(b"UTC0".to_vec());
    }
    let fmt = fmt.unwrap_or_else(|| b"%a %b %e %H:%M:%S %Z %Y".to_vec());
    let show = |t: (i64, u32), out: &mut Vec<u8>| {
        let mut tm = crate::tz::localtime(t.0, tz.as_deref());
        if utc {
            tm.zone = "UTC".into();
        }
        let f = super::datetime::date_extensions(&fmt, &tm, t.1);
        out.extend_from_slice(&crate::tz::strftime(&f, &tm));
        out.push(b'\n');
    };
    if let Some(s) = set {
        if super::datetime::parse(&s, tz.as_deref(), now()).is_none()
            && !s.iter().all(|b| b.is_ascii_digit() || *b == b'.')
        {
            err("date", format!("invalid date {}", quote(&s)));
            return 1;
        }
        err("date", "cannot set date: Operation not permitted");
        return 1;
    }
    let mut out = Vec::new();
    let mut status = 0;
    if let Some(f) = file {
        let Some(data) = super::read_input("date", &f) else {
            return 1;
        };
        for line in super::split_lines(&data) {
            match super::datetime::parse(line, tz.as_deref(), now()) {
                Some(t) => show(t, &mut out),
                None => {
                    if !write_output("date", &out) {
                        return 1;
                    }
                    out.clear();
                    err("date", format!("invalid date {}", quote(line)));
                    status = 1;
                }
            }
        }
        if !write_output("date", &out) {
            return 1;
        }
        return status;
    }
    let t = if let Some(r) = reference {
        match oscall::fs::metadata(&r[..]) {
            Ok(m) => (m.modified().secs, m.modified().nanos),
            Err(e) => {
                err(
                    "date",
                    format!("{}: {}", String::from_utf8_lossy(&r), sys::strerror(e)),
                );
                return 1;
            }
        }
    } else if resolution {
        (0, 1)
    } else if let Some(d) = dates.last() {
        match super::datetime::parse(d, tz.as_deref(), now()) {
            Some(t) => t,
            None => {
                err("date", format!("invalid date {}", quote(d)));
                return 1;
            }
        }
    } else {
        now()
    };
    show(t, &mut out);
    i32::from(!write_output("date", &out))
}

/// `which [-a] NAME...`
pub fn which(argv: &[Vec<u8>]) -> i32 {
    let Some((flags, ops)) = super::parse_flags("which", argv, b"a") else {
        return 1;
    };
    let all = flags.contains(&b'a');
    let path = getenv(b"PATH").unwrap_or_else(|| super::default_search().to_vec());
    let mut status = 0;
    let mut out = Vec::new();
    for name in &ops {
        let mut found: Vec<Vec<u8>> = Vec::new();
        if all && !name.contains(&b'/') {
            for dir in path.split(|&b| b == b':') {
                let d: &[u8] = if dir.is_empty() { b"." } else { dir };
                if let Some(p) = crate::path::Resolver::new(getenv(b"HOME")).search(name, d)
                    && !found.contains(&p)
                {
                    found.push(p);
                }
            }
        } else if let Some(p) = which_in(name, Some(&path)) {
            found.push(p);
        }
        if found.is_empty() {
            status = 1;
            err(
                "which",
                format!(
                    "no {} in ({})",
                    String::from_utf8_lossy(name),
                    String::from_utf8_lossy(&path)
                ),
            );
        }
        for p in found {
            out.extend_from_slice(&p);
            out.push(b'\n');
        }
    }
    if !write_output("which", &out) {
        return 1;
    }
    status
}

/// `clear`: clears an ANSI terminal.
pub fn clear(_: &[Vec<u8>]) -> i32 {
    i32::from(!write_output("clear", b"\x1b[H\x1b[2J\x1b[3J"))
}
