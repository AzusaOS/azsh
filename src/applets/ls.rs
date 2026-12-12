//! `ls`: `-a`, `-A`, `-l`, `-1`, `-d`, `-F`; columns on a terminal.

use super::{err, fail, join, parse_flags};
use crate::sys;
use oscall::fs::unix::MetadataExt;
use oscall::fs::{self, FileType, Metadata};

struct Opts {
    all: bool,
    almost_all: bool,
    long: bool,
    one: bool,
    dir_itself: bool,
    classify: bool,
}

/// `-rwxr-xr-x` for a mode.
fn mode_string(m: &Metadata) -> String {
    let mode = m.raw_mode();
    let t = match m.file_type() {
        FileType::Directory => 'd',
        FileType::Symlink => 'l',
        FileType::BlockDevice => 'b',
        FileType::CharDevice => 'c',
        FileType::Fifo => 'p',
        FileType::Socket => 's',
        _ => '-',
    };
    let mut s = String::with_capacity(10);
    s.push(t);
    let bits = [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o40, 'r'),
        (0o20, 'w'),
        (0o10, 'x'),
        (0o4, 'r'),
        (0o2, 'w'),
        (0o1, 'x'),
    ];
    for (i, (bit, c)) in bits.iter().enumerate() {
        let set = mode & bit != 0;
        let special = match i {
            2 => (mode & 0o4000 != 0).then_some(if set { 's' } else { 'S' }),
            5 => (mode & 0o2000 != 0).then_some(if set { 's' } else { 'S' }),
            8 => (mode & 0o1000 != 0).then_some(if set { 't' } else { 'T' }),
            _ => None,
        };
        s.push(special.unwrap_or(if set { *c } else { '-' }));
    }
    s
}

/// `YYYY-MM-DD HH:MM` (UTC) for seconds since the epoch.
fn date(secs: i64) -> String {
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        rem / 3600,
        rem % 3600 / 60
    )
}

fn suffix(m: &Metadata) -> &'static str {
    match m.file_type() {
        FileType::Directory => "/",
        FileType::Symlink => "@",
        FileType::Fifo => "|",
        FileType::Socket => "=",
        _ if m.raw_mode() & 0o111 != 0 => "*",
        _ => "",
    }
}

fn entry_line(o: &Opts, path: &[u8], shown: &[u8], m: &Metadata, out: &mut Vec<u8>) {
    if o.long {
        let line = format!(
            "{} {:>3} {:>5} {:>5} {:>9} {} ",
            mode_string(m),
            m.links(),
            m.uid(),
            m.gid(),
            m.len(),
            date(m.modified().secs)
        );
        out.extend_from_slice(line.as_bytes());
    }
    out.extend_from_slice(shown);
    if o.classify {
        out.extend_from_slice(suffix(m).as_bytes());
    }
    if o.long
        && m.is_symlink()
        && let Ok(t) = fs::read_link_vec(path)
    {
        out.extend_from_slice(b" -> ");
        out.extend_from_slice(&t);
    }
}

/// Lays names out in columns for a terminal of `width` columns.
fn columns(names: &[Vec<u8>], width: usize) -> Vec<u8> {
    let mut out = Vec::new();
    if names.is_empty() {
        return out;
    }
    let widest = names
        .iter()
        .map(|n| String::from_utf8_lossy(n).chars().count())
        .max()
        .unwrap_or(0)
        + 2;
    let cols = (width / widest).max(1);
    let rows = names.len().div_ceil(cols);
    for r in 0..rows {
        for c in 0..cols {
            let Some(n) = names.get(c * rows + r) else {
                continue;
            };
            out.extend_from_slice(n);
            if (c + 1) * rows + r < names.len() {
                let len = String::from_utf8_lossy(n).chars().count();
                out.resize(out.len() + widest - len, b' ');
            }
        }
        out.push(b'\n');
    }
    out
}

fn list_dir(o: &Opts, dir: &[u8], tty_width: Option<usize>, out: &mut Vec<u8>) -> bool {
    let mut d = match fs::Dir::open(dir) {
        Ok(d) => d,
        Err(e) => {
            fail("ls", dir, e);
            return false;
        }
    };
    let mut names = Vec::new();
    while let Ok(Some(e)) = d.next() {
        let n = e.name();
        let hidden = n.first() == Some(&b'.');
        let dots = n == b"." || n == b"..";
        if hidden && !o.all && !(o.almost_all && !dots) {
            continue;
        }
        names.push(n.to_vec());
    }
    names.sort();
    if o.long || o.one || o.classify || tty_width.is_none() {
        if o.long {
            let blocks: u64 = names
                .iter()
                .filter_map(|n| fs::symlink_metadata(&join(dir, n)[..]).ok())
                .map(|m| m.blocks() / 2)
                .sum();
            out.extend_from_slice(format!("total {blocks}\n").as_bytes());
        }
        let one_per_line = o.long || o.one || tty_width.is_none();
        let mut shown = Vec::new();
        for n in &names {
            let p = join(dir, n);
            let mut line = Vec::new();
            match fs::symlink_metadata(&p[..]) {
                Ok(m) => entry_line(o, &p, n, &m, &mut line),
                Err(_) => line.extend_from_slice(n),
            }
            if one_per_line {
                out.extend_from_slice(&line);
                out.push(b'\n');
            } else {
                shown.push(line);
            }
        }
        if !one_per_line {
            out.extend_from_slice(&columns(&shown, tty_width.unwrap_or(80)));
        }
    } else {
        out.extend_from_slice(&columns(&names, tty_width.unwrap_or(80)));
    }
    true
}

pub fn ls(argv: &[Vec<u8>]) -> i32 {
    let Some((flags, mut ops)) = parse_flags("ls", argv, b"aAl1dF") else {
        return 2;
    };
    let o = Opts {
        all: flags.contains(&b'a'),
        almost_all: flags.contains(&b'A'),
        long: flags.contains(&b'l'),
        one: flags.contains(&b'1'),
        dir_itself: flags.contains(&b'd'),
        classify: flags.contains(&b'F'),
    };
    if ops.is_empty() {
        ops.push(b".".to_vec());
    }
    let tty_width = sys::isatty(1).then(|| {
        oscall::io::terminal_size(sys::Fd(1)).map_or(80, |s| usize::from(s.columns()).max(20))
    });
    let mut status = 0;
    let mut out = Vec::new();
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    for p in &ops {
        match fs::metadata(&p[..]).or_else(|_| fs::symlink_metadata(&p[..])) {
            Ok(m) if m.is_dir() && !o.dir_itself => dirs.push(p.clone()),
            Ok(m) => files.push((p.clone(), m)),
            Err(e) => {
                err(
                    "ls",
                    format!(
                        "cannot access '{}': {}",
                        String::from_utf8_lossy(p),
                        sys::strerror(e)
                    ),
                );
                status = 2;
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    dirs.sort();
    for (p, m) in &files {
        entry_line(&o, p, p, m, &mut out);
        out.push(b'\n');
    }
    let headers = files.len() + dirs.len() > 1;
    for (i, d) in dirs.iter().enumerate() {
        if headers {
            if i > 0 || !files.is_empty() {
                out.push(b'\n');
            }
            out.extend_from_slice(d);
            out.extend_from_slice(b":\n");
        }
        if !list_dir(&o, d, tty_width, &mut out) {
            status = 2;
        }
    }
    if sys::write_all(1, &out).is_err() {
        return 2;
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(date(0), "1970-01-01 00:00");
        assert_eq!(date(951_782_400), "2000-02-29 00:00");
        assert_eq!(date(1_798_761_600 + 3661), "2027-01-01 01:01");
    }

    #[test]
    fn column_layout() {
        let names: Vec<Vec<u8>> = ["a", "bb", "c"]
            .iter()
            .map(|s| s.as_bytes().to_vec())
            .collect();
        assert_eq!(columns(&names, 80), b"a   bb  c\n");
        assert_eq!(columns(&names, 4), b"a\nbb\nc\n");
    }
}
