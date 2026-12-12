//! Prompt strings: bash's backslash escapes, then parameter expansion,
//! command substitution and arithmetic (`promptvars`).
//!
//! `\[` and `\]` become the bytes 1 and 2, which the line editor uses to
//! leave what is between them out of the prompt's width (and strips).

use crate::shell::Shell;

/// Day and time from a Unix time, in UTC (azsh reads no time zone
/// database): (year, month, day, weekday 0=Sunday, hour, minute, second).
fn civil(secs: i64) -> (i64, u32, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (h, m, s) = (
        (rem / 3600) as u32,
        (rem % 3600 / 60) as u32,
        (rem % 60) as u32,
    );
    let wday = (days + 4).rem_euclid(7) as u32;
    // Howard Hinnant's days-to-civil.
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(mo <= 2);
    (y, mo, d, wday, h, m, s)
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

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
        if c != b'\\' {
            out.push(c);
            i += 1;
            continue;
        }
        i += 1;
        let e = raw[i];
        i += 1;
        let t = now();
        let (y, mo, d, wd, h, mi, s) = civil(t);
        match e {
            b'a' => out.push(7),
            b'e' => out.push(0x1b),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b'[' => out.push(1),
            b']' => out.push(2),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'$' => out.extend_from_slice(if is_root() { b"#" } else { b"\\$" }),
            b's' => protect(b"azsh", &mut out),
            b'v' | b'V' => {
                let v = crate::VERSION;
                let v = if e == b'v' {
                    v.rsplit_once('.').map_or(v, |x| x.0)
                } else {
                    v
                };
                protect(v.as_bytes(), &mut out)
            }
            b'u' => {
                let u = sh
                    .vars
                    .get(b"USER")
                    .or_else(|| sh.vars.get(b"LOGNAME"))
                    .unwrap_or_default()
                    .to_vec();
                protect(&u, &mut out)
            }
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
            b'd' => protect(
                format!("{} {} {:02}", DAYS[wd as usize], MONTHS[mo as usize - 1], d).as_bytes(),
                &mut out,
            ),
            b't' => protect(format!("{h:02}:{mi:02}:{s:02}").as_bytes(), &mut out),
            b'T' => {
                let h12 = if h % 12 == 0 { 12 } else { h % 12 };
                protect(format!("{h12:02}:{mi:02}:{s:02}").as_bytes(), &mut out)
            }
            b'@' => {
                let h12 = if h % 12 == 0 { 12 } else { h % 12 };
                let ampm = if h < 12 { "AM" } else { "PM" };
                protect(format!("{h12:02}:{mi:02} {ampm}").as_bytes(), &mut out)
            }
            b'A' => protect(format!("{h:02}:{mi:02}").as_bytes(), &mut out),
            b'D' if raw.get(i) == Some(&b'{') => {
                // \D{format}: a few strftime conversions.
                let end = raw[i..]
                    .iter()
                    .position(|&c| c == b'}')
                    .map_or(raw.len(), |p| i + p);
                let fmt = &raw[i + 1..end.max(i + 1)];
                i = (end + 1).min(raw.len());
                let mut s2 = String::new();
                let mut k = 0;
                let fmt: &[u8] = if fmt.is_empty() { b"%H:%M:%S" } else { fmt };
                while k < fmt.len() {
                    if fmt[k] == b'%' && k + 1 < fmt.len() {
                        k += 1;
                        match fmt[k] {
                            b'Y' => s2.push_str(&y.to_string()),
                            b'y' => s2.push_str(&format!("{:02}", y.rem_euclid(100))),
                            b'm' => s2.push_str(&format!("{mo:02}")),
                            b'd' => s2.push_str(&format!("{d:02}")),
                            b'e' => s2.push_str(&format!("{d:2}")),
                            b'H' => s2.push_str(&format!("{h:02}")),
                            b'M' => s2.push_str(&format!("{mi:02}")),
                            b'S' => s2.push_str(&format!("{s:02}")),
                            b'a' => s2.push_str(DAYS[wd as usize]),
                            b'b' => s2.push_str(MONTHS[mo as usize - 1]),
                            b's' => s2.push_str(&t.to_string()),
                            b'%' => s2.push('%'),
                            o => {
                                s2.push('%');
                                s2.push(o as char);
                            }
                        }
                    } else {
                        s2.push(fmt[k] as char);
                    }
                    k += 1;
                }
                protect(s2.as_bytes(), &mut out);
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

fn is_root() -> bool {
    oscall::process::linux::effective_user_id() == 0
}

/// The prompt `which` (`PS1`, `PS2`...): escapes decoded, then expanded.
pub fn render(sh: &mut Shell, which: &[u8]) -> Vec<u8> {
    let raw = sh.vars.get(which).unwrap_or_default().to_vec();
    let decoded = decode(sh, &raw);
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
    use super::civil;

    #[test]
    fn dates() {
        assert_eq!(civil(0), (1970, 1, 1, 4, 0, 0, 0));
        assert_eq!(civil(1_700_000_000), (2023, 11, 14, 2, 22, 13, 20));
        assert_eq!(civil(951_782_400), (2000, 2, 29, 2, 0, 0, 0));
    }
}
