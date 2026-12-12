//! Applets about the system and the shell's own commands for exec'd use:
//! echo, printf, test, `[`, true, false, kill (through the builtins), env,
//! pwd, uname, id, date, which, clear.

use super::{environ, err, getenv, number, spawn, which_path};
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
    builtin(argv, |sh, a| Ok(crate::test::test(sh, &a[1..])))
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
        return i32::from(sys::write_all(1, &out).is_err());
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
    i32::from(sys::write_all(1, &out).is_err())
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
        flags.extend_from_slice(b"snrvmo");
    } else if flags.is_empty() {
        flags = b"s".to_vec();
    }
    let mut parts: Vec<&[u8]> = Vec::new();
    for (c, v) in [
        (b's', u.system()),
        (b'n', u.host_name()),
        (b'r', u.release()),
        (b'v', u.version()),
        (b'm', u.machine()),
        (b'p', b"unknown".as_slice()),
        (b'i', b"unknown".as_slice()),
        (b'o', b"GNU/Linux".as_slice()),
    ] {
        // `-a` leaves out the unknown ones, as GNU.
        if flags.contains(&c) && !(all && v == b"unknown" && !opts.iter().any(|o| o.0 == c)) {
            parts.push(v);
        }
    }
    let mut out = parts.join(&b' ');
    out.push(b'\n');
    i32::from(sys::write_all(1, &out).is_err())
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
                err(
                    "id",
                    format!("'{}': no such user", String::from_utf8_lossy(user)),
                );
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
    i32::from(sys::write_all(1, format!("{line}\n").as_bytes()).is_err())
}

/// Parses a `date -d` string: `@SECONDS`, `YYYY-MM-DD`, with ` HH:MM`
/// or ` HH:MM:SS` (or `T` between), local time unless it ends in `Z`
/// or `UTC`, or `now`.
fn parse_date(s: &[u8], tz: Option<&[u8]>) -> Option<i64> {
    let s = std::str::from_utf8(s).ok()?.trim();
    if let Some(n) = s.strip_prefix('@') {
        return n.trim().parse().ok();
    }
    if s.is_empty() || s == "now" || s == "today" {
        return Some(crate::tz::now());
    }
    let (s, utc) = match s.strip_suffix('Z').or_else(|| s.strip_suffix(" UTC")) {
        Some(r) => (r.trim(), true),
        None => (s, false),
    };
    let (d, t) = match s.find([' ', 'T']) {
        Some(i) => (&s[..i], s[i + 1..].trim()),
        None => (s, ""),
    };
    let mut dp = d.split('-');
    let y: i64 = dp.next()?.parse().ok()?;
    let m: u32 = dp.next()?.parse().ok()?;
    let day: u32 = dp.next()?.parse().ok()?;
    if dp.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    let mut secs = 0i64;
    if !t.is_empty() {
        let mut tp = t.split(':');
        let h: i64 = tp.next()?.parse().ok()?;
        let mi: i64 = tp.next()?.parse().ok()?;
        let se: i64 = tp.next().map_or(Some(0), |x| x.parse().ok())?;
        secs = h * 3600 + mi * 60 + se;
    }
    let local = crate::tz::days_from_civil(y, m, day) * 86400 + secs;
    if utc {
        return Some(local);
    }
    Some(local_to_utc(local, tz))
}

/// The time whose local time (in `tz`) is `local` seconds after the epoch.
pub(super) fn local_to_utc(local: i64, tz: Option<&[u8]>) -> i64 {
    // The offset in effect at that local time (tried twice for changes).
    let off1 = crate::tz::localtime(local, tz).gmtoff;
    let off2 = crate::tz::localtime(local - off1, tz).gmtoff;
    local - off2
}

/// A `date -d` string as seconds and nanoseconds, relative to `base`
/// (default: now).
pub(super) fn parse_datetime(s: &[u8], tz: Option<&[u8]>, base: Option<i64>) -> Option<(i64, u32)> {
    let _ = base;
    parse_date(s, tz).map(|t| (t, 0))
}

/// `date [-u] [-d STRING | -r FILE] [-R | -I[FMT]] [+FORMAT]`
pub fn date(argv: &[Vec<u8>]) -> i32 {
    let mut utc = false;
    let mut when: Option<i64> = None;
    let mut fmt: Vec<u8> = b"%a %b %e %H:%M:%S %Z %Y".to_vec();
    let mut tz = getenv(b"TZ");
    let mut i = 1;
    let mut pending_d: Option<Vec<u8>> = None;
    while let Some(a) = argv.get(i) {
        let a = a.as_slice();
        let take = |i: &mut usize| -> Option<Vec<u8>> {
            *i += 1;
            argv.get(*i).cloned()
        };
        match a {
            b"-u" | b"--utc" | b"--universal" => utc = true,
            b"-d" | b"--date" => match take(&mut i) {
                Some(v) => pending_d = Some(v),
                None => {
                    err("date", "option requires an argument -- 'd'");
                    return 1;
                }
            },
            b"-r" | b"--reference" => {
                let Some(f) = take(&mut i) else {
                    err("date", "option requires an argument -- 'r'");
                    return 1;
                };
                match oscall::fs::metadata(&f[..]) {
                    Ok(m) => when = Some(m.modified().secs),
                    Err(e) => {
                        super::fail("date", &f, e);
                        return 1;
                    }
                }
            }
            b"-R" | b"--rfc-email" => fmt = b"%a, %d %b %Y %H:%M:%S %z".to_vec(),
            _ if a.starts_with(b"-I") || a.starts_with(b"--iso-8601") => {
                let spec = a
                    .strip_prefix(b"-I")
                    .or_else(|| a.strip_prefix(b"--iso-8601="))
                    .unwrap_or(b"");
                fmt = match spec {
                    b"" | b"date" => b"%Y-%m-%d".to_vec(),
                    b"hours" => b"%Y-%m-%dT%H%:z".to_vec(),
                    b"minutes" => b"%Y-%m-%dT%H:%M%:z".to_vec(),
                    _ => b"%Y-%m-%dT%H:%M:%S%:z".to_vec(),
                };
            }
            _ if a.starts_with(b"--date=") => pending_d = Some(a[7..].to_vec()),
            _ if a.starts_with(b"-d") => pending_d = Some(a[2..].to_vec()),
            _ if a.starts_with(b"+") => fmt = a[1..].to_vec(),
            _ => {
                err(
                    "date",
                    format!("invalid date '{}'", String::from_utf8_lossy(a)),
                );
                return 1;
            }
        }
        i += 1;
    }
    if utc {
        tz = Some(b"UTC0".to_vec());
    }
    if let Some(d) = pending_d {
        match parse_date(&d, tz.as_deref()) {
            Some(t) => when = Some(t),
            None => {
                err(
                    "date",
                    format!("invalid date '{}'", String::from_utf8_lossy(&d)),
                );
                return 1;
            }
        }
    }
    let t = when.unwrap_or_else(crate::tz::now);
    let mut tm = crate::tz::localtime(t, tz.as_deref());
    if utc {
        tm.zone = "UTC".into();
    }
    let fmt = date_extensions(&fmt, &tm);
    let mut out = crate::tz::strftime(&fmt, &tm);
    out.push(b'\n');
    i32::from(sys::write_all(1, &out).is_err())
}

/// [`date_extensions`] with `nanos` for `%N`.
pub(super) fn date_extensions_nanos(fmt: &[u8], tm: &crate::tz::Tm, nanos: u32) -> Vec<u8> {
    let _ = nanos;
    date_extensions(fmt, tm)
}

/// GNU date's own conversions, done before `strftime`: `%:z`
/// (`+hh:mm`), `%::z` (`+hh:mm:ss`), `%N` (nanoseconds: 0 here).
fn date_extensions(fmt: &[u8], tm: &crate::tz::Tm) -> Vec<u8> {
    let mut out = Vec::with_capacity(fmt.len());
    let mut i = 0;
    let o = tm.gmtoff;
    let sign = if o < 0 { '-' } else { '+' };
    let a = o.abs();
    while i < fmt.len() {
        if fmt[i] == b'%' {
            let rest = &fmt[i + 1..];
            let (len, text) = if rest.starts_with(b"%") {
                (2, None)
            } else if rest.starts_with(b":z") {
                (3, Some(format!("{sign}{:02}:{:02}", a / 3600, a / 60 % 60)))
            } else if rest.starts_with(b"::z") {
                (
                    4,
                    Some(format!(
                        "{sign}{:02}:{:02}:{:02}",
                        a / 3600,
                        a / 60 % 60,
                        a % 60
                    )),
                )
            } else if rest.starts_with(b"N") {
                (2, Some("000000000".to_string()))
            } else {
                (1, None)
            };
            match text {
                Some(t) => out.extend_from_slice(t.as_bytes()),
                None => out.extend_from_slice(&fmt[i..i + len]),
            }
            i += len;
        } else {
            out.push(fmt[i]);
            i += 1;
        }
    }
    out
}

/// `which [-a] NAME...`
pub fn which(argv: &[Vec<u8>]) -> i32 {
    let Some((flags, ops)) = super::parse_flags("which", argv, b"a") else {
        return 1;
    };
    let all = flags.contains(&b'a');
    let path = getenv(b"PATH").unwrap_or_default();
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
        } else if let Some(p) = which_path(name) {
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
    let _ = sys::write_all(1, &out);
    status
}

/// `clear`: clears an ANSI terminal.
pub fn clear(_: &[Vec<u8>]) -> i32 {
    i32::from(sys::write_all(1, b"\x1b[H\x1b[2J\x1b[3J").is_err())
}
