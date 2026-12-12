//! Prompt strings: bash's backslash escapes, then parameter expansion,
//! command substitution and arithmetic (`promptvars`).
//!
//! `\[` and `\]` become the bytes 1 and 2, which the line editor uses to
//! leave what is between them out of the prompt's width (and strips).

use crate::shell::Shell;

/// Text inserted by an escape, protected from the expansion that
/// follows.
fn protect(s: &[u8], out: &mut Vec<u8>) {
    for &c in s {
        if matches!(c, b'$' | b'`' | b'\\' | b'"') {
            out.push(b'\\');
        }
        out.push(c);
    }
}

fn hostname() -> Vec<u8> {
    let host = std::fs::read("/proc/sys/kernel/hostname").unwrap_or_default();
    host.trim_ascii_end().to_vec()
}

fn tty_name() -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    match std::fs::read_link("/proc/self/fd/0") {
        Ok(p) => {
            let p = p.as_os_str().as_bytes();
            let p = p.strip_prefix(b"/dev/").unwrap_or(p);
            p.rsplit(|&c| c == b'/').next().unwrap_or(p).to_vec()
        }
        Err(_) => b"tty".to_vec(),
    }
}

/// `$PWD` with `$HOME` shown as `~`.
fn pwd_tilde(sh: &Shell) -> Vec<u8> {
    let pwd = sh.vars.get(b"PWD").unwrap_or_default().to_vec();
    let home = sh.vars.get(b"HOME").unwrap_or_default().to_vec();
    if !home.is_empty()
        && home != b"/"
        && pwd.starts_with(&home)
        && (pwd.len() == home.len() || pwd[home.len()] == b'/')
    {
        let mut s = b"~".to_vec();
        s.extend_from_slice(&pwd[home.len()..]);
        s
    } else {
        pwd
    }
}

/// Decodes the backslash escapes of a prompt. The result is meant for
/// double-quote expansion: text from escapes is protected.
pub fn decode(sh: &Shell, raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let c = raw[i];
        if c == b'"' {
            out.extend_from_slice(b"\\\"");
            i += 1;
            continue;
        }
        if c == b'\\' && i + 1 >= raw.len() {
            out.extend_from_slice(b"\\\\");
            i += 1;
            continue;
        }
        if c == b'!' && sh.opts.posix {
            // POSIX: `!` is the history number, `!!` a `!`.
            if raw.get(i + 1) == Some(&b'!') {
                out.push(b'!');
                i += 2;
            } else {
                let h = &sh.edit.history;
                protect((h.base + h.entries.len()).to_string().as_bytes(), &mut out);
                i += 1;
            }
            continue;
        }
        if c != b'\\' {
            out.push(c);
            i += 1;
            continue;
        }
        i += 1;
        let e = raw[i];
        i += 1;
        let tm = || {
            let tz = sh.vars.get(b"TZ").map(<[u8]>::to_vec);
            crate::tz::localtime(crate::tz::now(), tz.as_deref())
        };
        match e {
            b'a' => out.push(7),
            b'e' => out.push(0x1b),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            // Markers for the line editor, only while it is on (bash).
            b'[' | b']' if !sh.edit.editing => {}
            b'[' => out.push(1),
            b']' => out.push(2),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'$' => out.extend_from_slice(if is_root() { b"#" } else { b"\\$" }),
            // The shell's name: the base name of how it was started.
            b's' => {
                let name = &sh.specials.shell_name;
                let base = name.rsplit(|&c| c == b'/').next().unwrap_or(name);
                let base = base.strip_prefix(b"-").unwrap_or(base).to_vec();
                protect(&base, &mut out)
            }
            // The bash version azsh is compatible with, as `$BASH_VERSION`.
            b'v' | b'V' => {
                let v = crate::params::BASH_COMPAT_VERSION;
                let v = v.split('(').next().unwrap_or(v);
                let v = if e == b'v' {
                    v.rsplit_once('.').map_or(v, |x| x.0)
                } else {
                    v
                };
                protect(v.as_bytes(), &mut out)
            }
            b'u' => protect(&user_name(sh), &mut out),
            b'h' | b'H' => {
                let host = hostname();
                let shown = if e == b'h' {
                    host.split(|&b| b == b'.').next().unwrap_or(&host).to_vec()
                } else {
                    host
                };
                protect(&shown, &mut out)
            }
            b'w' | b'W' => {
                let shown = pwd_tilde(sh);
                if e == b'W' && shown != b"/" && shown != b"~" {
                    let base = shown.rsplit(|&b| b == b'/').next().unwrap_or(&shown);
                    protect(base, &mut out);
                } else {
                    protect(&shown, &mut out);
                }
            }
            b'j' => protect(sh.jobs.jobs.len().to_string().as_bytes(), &mut out),
            b'l' => protect(&tty_name(), &mut out),
            b'!' => {
                let h = &sh.edit.history;
                protect((h.base + h.entries.len()).to_string().as_bytes(), &mut out)
            }
            b'#' => protect(sh.edit.command_number.to_string().as_bytes(), &mut out),
            b'd' => protect(&crate::tz::strftime(b"%a %b %d", &tm()), &mut out),
            b't' => protect(&crate::tz::strftime(b"%H:%M:%S", &tm()), &mut out),
            b'T' => protect(&crate::tz::strftime(b"%I:%M:%S", &tm()), &mut out),
            b'@' => protect(&crate::tz::strftime(b"%I:%M %p", &tm()), &mut out),
            b'A' => protect(&crate::tz::strftime(b"%H:%M", &tm()), &mut out),
            b'D' if raw.get(i) == Some(&b'{') => {
                // \D{format}: strftime; empty is the locale's time.
                let end = raw[i..]
                    .iter()
                    .position(|&c| c == b'}')
                    .map_or(raw.len(), |p| i + p);
                let fmt = &raw[i + 1..end.max(i + 1)];
                i = (end + 1).min(raw.len());
                let fmt: &[u8] = if fmt.is_empty() { b"%X" } else { fmt };
                protect(&crate::tz::strftime(fmt, &tm()), &mut out);
            }
            b'0'..=b'7' => {
                let mut n = u32::from(e - b'0');
                let mut k = 0;
                while k < 2 && i < raw.len() && (b'0'..=b'7').contains(&raw[i]) {
                    n = n * 8 + u32::from(raw[i] - b'0');
                    i += 1;
                    k += 1;
                }
                protect(&[n as u8], &mut out);
            }
            other => {
                out.extend_from_slice(b"\\\\");
                out.push(other);
            }
        }
    }
    out
}

/// The name of the effective user, from `/etc/passwd` (as bash's `\u`),
/// or `$USER`.
fn user_name(sh: &Shell) -> Vec<u8> {
    let uid = oscall::process::linux::effective_user_id().to_string();
    let passwd = std::fs::read("/etc/passwd").unwrap_or_default();
    passwd
        .split(|&b| b == b'\n')
        .find_map(|line| {
            let mut f = line.split(|&b| b == b':');
            let name = f.next()?;
            let _ = f.next();
            (f.next()? == uid.as_bytes()).then(|| name.to_vec())
        })
        .or_else(|| {
            sh.vars
                .get(b"USER")
                .or_else(|| sh.vars.get(b"LOGNAME"))
                .map(<[u8]>::to_vec)
        })
        .unwrap_or_default()
}

fn is_root() -> bool {
    oscall::process::linux::effective_user_id() == 0
}

/// The prompt `which` (`PS1`, `PS2`...): escapes decoded, then expanded.
pub fn render(sh: &mut Shell, which: &[u8]) -> Vec<u8> {
    let raw = sh.vars.get(which).unwrap_or_default().to_vec();
    expand(sh, &raw)
}

/// A prompt string's escapes decoded, then (`promptvars`) its
/// parameters, command substitutions and arithmetic expanded; also
/// `${v@P}`.
pub fn expand(sh: &mut Shell, raw: &[u8]) -> Vec<u8> {
    let decoded = decode(sh, raw);
    if !sh.shopt.promptvars {
        return crate::glob::unescape(&decoded);
    }
    let mut src = b"_=\"".to_vec();
    src.extend_from_slice(&decoded);
    src.push(b'"');
    let expanded = crate::parser::Parser::parse_all(&src)
        .ok()
        .and_then(|prog| {
            let item = prog.first()?;
            let crate::ast::Command::Simple(cmd) = item.and_or.first.commands.first()? else {
                return None;
            };
            let crate::ast::AssignValue::Scalar(word) = &cmd.assigns.first()?.value else {
                return None;
            };
            let status = sh.status;
            let r = sh.expand_string(word).ok();
            sh.status = status;
            r
        });
    expanded.unwrap_or_else(|| crate::glob::unescape(&decoded))
}

#[cfg(test)]
mod tests {
    use crate::Shell;

    #[test]
    fn times_are_local() {
        let mut sh = Shell::new(b"azsh".to_vec(), true);
        let _ = sh.vars.set(b"TZ", b"UTC0".to_vec());
        let d = super::decode(&sh, b"\\D{%Y}");
        assert!(d.len() == 4 && d.iter().all(u8::is_ascii_digit));
        let _ = sh.vars.set(b"TZ", b"XYZ-14".to_vec());
        let a = super::decode(&sh, b"\\D{%Z}");
        assert_eq!(a, b"XYZ");
        assert_eq!(super::expand(&mut sh, b"a\\$b").len(), 3);
    }
}
