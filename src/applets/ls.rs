//! `ls`: `-a -A -l -n -g -o -1 -C -x -d -F -p -R -t -S -U -r -h -i -s -L`,
//! `--full-time`, `--color=...` (accepted, never colors). Output as GNU
//! `ls` in the C locale: dates in local time (`TZ`), `Mon DD HH:MM` for
//! the last six months and `Mon DD  YYYY` otherwise; columns padded with
//! tabs.

use super::{err, getenv, join};
use crate::sys;
use oscall::fs::unix::MetadataExt;
use oscall::fs::{self, FileType, Metadata};

#[derive(Default)]
struct Opts {
    all: bool,
    almost_all: bool,
    long: bool,
    numeric: bool,
    no_owner: bool,
    no_group: bool,
    /// 0: one per line, b'C': columns down, b'x': columns across.
    layout: u8,
    dir_itself: bool,
    classify: bool,
    slash: bool,
    recursive: bool,
    sort: u8,
    reverse: bool,
    human: bool,
    inode: bool,
    size: bool,
    deref: bool,
    full_time: bool,
}

/// One name to show.
struct Entry {
    /// As shown.
    name: Vec<u8>,
    /// To look it up.
    path: Vec<u8>,
    meta: Option<Metadata>,
}

/// `-rwxr-xr-x` for a raw mode and its type letter.
pub(super) fn mode_string_raw(mode: u32, t: char) -> String {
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

fn type_char(m: &Metadata) -> char {
    match m.file_type() {
        FileType::Directory => 'd',
        FileType::Symlink => 'l',
        FileType::BlockDevice => 'b',
        FileType::CharDevice => 'c',
        FileType::Fifo => 'p',
        FileType::Socket => 's',
        _ => '-',
    }
}

/// Six months, as GNU ls counts them (half an average Gregorian year).
const SIX_MONTHS: i64 = 31_556_952 / 2;

/// The date column of `ls -l`.
fn date(secs: i64, nanos: u32, now: i64, tz: Option<&[u8]>, full: bool) -> String {
    let tm = crate::tz::localtime(secs, tz);
    let fmt: &[u8] = if full {
        b"%Y-%m-%d %H:%M:%S"
    } else if secs > now - SIX_MONTHS && secs <= now {
        b"%b %e %H:%M"
    } else {
        b"%b %e  %Y"
    };
    let mut s = String::from_utf8_lossy(&crate::tz::strftime(fmt, &tm)).into_owned();
    if full {
        let z = crate::tz::strftime(b"%z", &tm);
        s = format!("{s}.{nanos:09} {}", String::from_utf8_lossy(&z));
    }
    s
}

/// A size as `-h` shows it: 1024-based, rounded up, one decimal under 10.
fn human(n: u64) -> String {
    if n < 1024 {
        return n.to_string();
    }
    let units = ['K', 'M', 'G', 'T', 'P', 'E'];
    let mut v = n as f64;
    let mut u = 0;
    loop {
        v /= 1024.0;
        if v < 1024.0 || u == units.len() - 1 {
            break;
        }
        u += 1;
    }
    let tenths = (v * 10.0).ceil() / 10.0;
    if tenths < 10.0 {
        format!("{tenths:.1}{}", units[u])
    } else {
        let whole = v.ceil();
        if whole >= 1024.0 && u < units.len() - 1 {
            format!("1.0{}", units[u + 1])
        } else {
            format!("{whole:.0}{}", units[u])
        }
    }
}

fn suffix(o: &Opts, m: &Metadata) -> &'static str {
    match m.file_type() {
        FileType::Directory if o.classify || o.slash => "/",
        _ if !o.classify => "",
        FileType::Symlink => "@",
        FileType::Fifo => "|",
        FileType::Socket => "=",
        _ if m.raw_mode() & 0o111 != 0 => "*",
        _ => "",
    }
}

/// A user or group name from `/etc/passwd` or `/etc/group`.
fn id_name(cache: &mut Vec<(bool, u32, String)>, group: bool, id: u32) -> String {
    if let Some((_, _, n)) = cache.iter().find(|(g, i, _)| *g == group && *i == id) {
        return n.clone();
    }
    let file = if group { "/etc/group" } else { "/etc/passwd" };
    let want = id.to_string();
    let name = std::fs::read(file)
        .ok()
        .and_then(|d| {
            d.split(|&b| b == b'\n').find_map(|l| {
                let f: Vec<&[u8]> = l.split(|&b| b == b':').collect();
                (f.len() > 2 && f[2] == want.as_bytes())
                    .then(|| String::from_utf8_lossy(f[0]).into_owned())
            })
        })
        .unwrap_or(want);
    cache.push((group, id, name.clone()));
    name
}

/// The metadata to show for `path`: the link itself, or (with `-L`) what
/// it points to.
fn meta_of(o: &Opts, path: &[u8]) -> Option<Metadata> {
    if o.deref {
        fs::metadata(path).ok()
    } else {
        fs::symlink_metadata(path).ok()
    }
}

/// Space a file takes, in 1K blocks.
fn kblocks(m: &Metadata) -> u64 {
    m.blocks().div_ceil(2)
}

fn sort_entries(o: &Opts, v: &mut [Entry]) {
    let key_time = |e: &Entry| {
        e.meta
            .map_or((0, 0), |m| (m.modified().secs, m.modified().nanos))
    };
    match o.sort {
        b'U' => {}
        b't' => v.sort_by(|a, b| key_time(b).cmp(&key_time(a)).then(a.name.cmp(&b.name))),
        b'S' => v.sort_by(|a, b| {
            let s = |e: &Entry| e.meta.map_or(0, |m| m.len());
            s(b).cmp(&s(a)).then(a.name.cmp(&b.name))
        }),
        _ => v.sort_by(|a, b| a.name.cmp(&b.name)),
    }
    if o.reverse && o.sort != b'U' {
        v.reverse();
    }
}

/// Writes `n` columns of padding from `from` to `to`, with tabs where
/// they fit, as GNU ls does.
fn indent(out: &mut Vec<u8>, mut from: usize, to: usize) {
    while from < to {
        if to / 8 > (from + 1) / 8 {
            out.push(b'\t');
            from += 8 - from % 8;
        } else {
            out.push(b' ');
            from += 1;
        }
    }
}

fn width_of(s: &[u8]) -> usize {
    String::from_utf8_lossy(s).chars().count()
}

/// Lays cells out in columns for a line of `width`: down the columns
/// (`across` false, `-C`) or across (`-x`). Each column is as wide as
/// its widest cell plus two.
fn columns(cells: &[Vec<u8>], width: usize, across: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let n = cells.len();
    if n == 0 {
        return out;
    }
    let lens: Vec<usize> = cells.iter().map(|c| width_of(c)).collect();
    let mut best: (usize, Vec<usize>) = (1, vec![lens.iter().copied().max().unwrap_or(0)]);
    for cols in (2..=n.min(width / 3 + 1)).rev() {
        let rows = n.div_ceil(cols);
        if !across && cols > 1 && (cols - 1) * rows >= n {
            continue;
        }
        let mut widths = vec![0usize; cols];
        for (i, &l) in lens.iter().enumerate() {
            let c = if across { i % cols } else { i / rows };
            let w = l + if c + 1 < cols { 2 } else { 0 };
            widths[c] = widths[c].max(w);
        }
        if widths.iter().sum::<usize>() < width {
            best = (cols, widths);
            break;
        }
    }
    let (cols, widths) = best;
    let rows = n.div_ceil(cols);
    for r in 0..rows {
        let mut pos = 0;
        for (c, &cw) in widths.iter().enumerate() {
            let i = if across { r * cols + c } else { c * rows + r };
            let Some(cell) = cells.get(i) else {
                break;
            };
            out.extend_from_slice(cell);
            let next = if across { i + 1 } else { i + rows };
            let last_in_row = if across {
                c + 1 == cols || next >= n
            } else {
                next >= n
            };
            if last_in_row {
                break;
            }
            let end = pos + cw;
            indent(&mut out, pos + lens[i], end);
            pos = end;
        }
        out.push(b'\n');
    }
    out
}

/// Prints `entries` (already sorted) as one listing.
fn print_entries(
    o: &Opts,
    entries: &[Entry],
    width: Option<usize>,
    ids: &mut Vec<(bool, u32, String)>,
    out: &mut Vec<u8>,
) {
    let tz = getenv(b"TZ");
    let now = crate::tz::now();
    // Prefix columns: inode and blocks, right-aligned.
    let inode_w = entries
        .iter()
        .map(|e| e.meta.map_or(1, |m| m.inode().to_string().len()))
        .max()
        .unwrap_or(0);
    let block_text = |m: &Metadata| {
        if o.human {
            human(m.blocks() * 512)
        } else {
            kblocks(m).to_string()
        }
    };
    let block_w = entries
        .iter()
        .map(|e| e.meta.as_ref().map_or(1, |m| block_text(m).len()))
        .max()
        .unwrap_or(0);
    let prefix = |e: &Entry| {
        let mut p = String::new();
        if o.inode {
            let v = e.meta.map_or("?".to_string(), |m| m.inode().to_string());
            p.push_str(&format!("{v:>inode_w$} "));
        }
        if o.size {
            let v = e.meta.as_ref().map_or("?".to_string(), block_text);
            p.push_str(&format!("{v:>block_w$} "));
        }
        p
    };
    if o.long {
        let mut rows = Vec::new();
        for e in entries {
            let Some(m) = e.meta else {
                continue;
            };
            let owner = if o.numeric {
                m.uid().to_string()
            } else {
                id_name(ids, false, m.uid())
            };
            let group = if o.numeric {
                m.gid().to_string()
            } else {
                id_name(ids, true, m.gid())
            };
            let size = if matches!(m.file_type(), FileType::CharDevice | FileType::BlockDevice) {
                let r = m.rdev();
                format!(
                    "{}, {}",
                    fs::unix::device_major(r),
                    fs::unix::device_minor(r)
                )
            } else if o.human {
                human(m.len())
            } else {
                m.len().to_string()
            };
            let t = m.modified();
            rows.push((
                prefix(e),
                mode_string_raw(m.raw_mode(), type_char(&m)),
                m.links().to_string(),
                owner,
                group,
                size,
                date(t.secs, t.nanos, now, tz.as_deref(), o.full_time),
                e,
                m,
            ));
        }
        let w = |k: usize| {
            rows.iter()
                .map(|r| [&r.2, &r.3, &r.4, &r.5][k].len())
                .max()
                .unwrap_or(0)
        };
        let (lw, ow, gw, sw) = (w(0), w(1), w(2), w(3));
        for (pre, mode, links, owner, group, size, date, e, m) in &rows {
            let mut line = format!("{pre}{mode} {links:>lw$} ");
            if !o.no_owner {
                line.push_str(&format!("{owner:<ow$} "));
            }
            if !o.no_group {
                line.push_str(&format!("{group:<gw$} "));
            }
            line.push_str(&format!("{size:>sw$} {date} "));
            out.extend_from_slice(line.as_bytes());
            out.extend_from_slice(&e.name);
            if m.is_symlink() {
                if let Ok(t) = fs::read_link_vec(&e.path[..]) {
                    out.extend_from_slice(b" -> ");
                    out.extend_from_slice(&t);
                    if o.classify
                        && let Ok(tm) = fs::metadata(&e.path[..])
                    {
                        out.extend_from_slice(suffix(o, &tm).as_bytes());
                    }
                }
            } else {
                out.extend_from_slice(suffix(o, m).as_bytes());
            }
            out.push(b'\n');
        }
        return;
    }
    let cells: Vec<Vec<u8>> = entries
        .iter()
        .map(|e| {
            let mut c = prefix(e).into_bytes();
            c.extend_from_slice(&e.name);
            if let Some(m) = &e.meta {
                c.extend_from_slice(suffix(o, m).as_bytes());
            }
            c
        })
        .collect();
    let layout = if o.layout == 0 && width.is_some() {
        b'C'
    } else {
        o.layout
    };
    match layout {
        b'C' | b'x' => out.extend_from_slice(&columns(&cells, width.unwrap_or(80), layout == b'x')),
        _ => {
            for c in cells {
                out.extend_from_slice(&c);
                out.push(b'\n');
            }
        }
    }
}

/// Lists directory `dir`: returns the subdirectories to visit with `-R`,
/// or `None` when it could not be read.
fn list_dir(
    o: &Opts,
    dir: &[u8],
    width: Option<usize>,
    ids: &mut Vec<(bool, u32, String)>,
    out: &mut Vec<u8>,
) -> Option<Vec<Vec<u8>>> {
    let mut d = match fs::Dir::open(dir) {
        Ok(d) => d,
        Err(e) => {
            err(
                "ls",
                format!(
                    "cannot open directory '{}': {}",
                    String::from_utf8_lossy(dir),
                    sys::strerror(e)
                ),
            );
            return None;
        }
    };
    let mut entries = Vec::new();
    let mut names: Vec<Vec<u8>> = Vec::new();
    while let Ok(Some(e)) = d.next() {
        names.push(e.name().to_vec());
    }
    // The directory reader may leave out `.` and `..`.
    if o.all {
        for dot in [&b"."[..], b".."] {
            if !names.iter().any(|n| n == dot) {
                names.push(dot.to_vec());
            }
        }
    }
    for n in &names {
        let n = n.as_slice();
        let hidden = n.first() == Some(&b'.');
        let dots = n == b"." || n == b"..";
        if hidden && !o.all && !(o.almost_all && !dots) {
            continue;
        }
        let path = join(dir, n);
        let meta = meta_of(o, &path).or_else(|| fs::symlink_metadata(&path[..]).ok());
        entries.push(Entry {
            name: n.to_vec(),
            path,
            meta,
        });
    }
    sort_entries(o, &mut entries);
    if o.long || o.size {
        let blocks: u64 = entries
            .iter()
            .filter_map(|e| e.meta)
            .map(|m| kblocks(&m))
            .sum();
        let t = if o.human {
            human(blocks * 1024)
        } else {
            blocks.to_string()
        };
        out.extend_from_slice(format!("total {t}\n").as_bytes());
    }
    print_entries(o, &entries, width, ids, out);
    Some(
        entries
            .iter()
            .filter(|e| e.name != b"." && e.name != b"..")
            .filter(|e| e.meta.is_some_and(|m| m.is_dir()))
            .map(|e| e.path.clone())
            .collect(),
    )
}

pub fn ls(argv: &[Vec<u8>]) -> i32 {
    let mut o = Opts::default();
    let mut ops = Vec::new();
    let mut only_ops = false;
    for a in &argv[1..] {
        if only_ops || a.len() < 2 || a[0] != b'-' {
            ops.push(a.clone());
            continue;
        }
        if a == b"--" {
            only_ops = true;
            continue;
        }
        if let Some(long) = a.strip_prefix(b"--") {
            match long {
                b"all" => o.all = true,
                b"almost-all" => o.almost_all = true,
                b"classify" => o.classify = true,
                b"directory" => o.dir_itself = true,
                b"dereference" => o.deref = true,
                b"human-readable" => o.human = true,
                b"inode" => o.inode = true,
                b"numeric-uid-gid" => {
                    o.numeric = true;
                    o.long = true;
                }
                b"recursive" => o.recursive = true,
                b"reverse" => o.reverse = true,
                b"size" => o.size = true,
                b"full-time" => {
                    o.full_time = true;
                    o.long = true;
                }
                _ if long == b"color" || long.starts_with(b"color=") => {}
                _ => {
                    err(
                        "ls",
                        format!("unrecognized option '{}'", String::from_utf8_lossy(a)),
                    );
                    return 2;
                }
            }
            continue;
        }
        for &c in &a[1..] {
            match c {
                b'a' => o.all = true,
                b'A' => o.almost_all = true,
                b'l' => {
                    o.long = true;
                    o.layout = 0;
                }
                b'n' => {
                    o.long = true;
                    o.numeric = true;
                }
                b'g' => {
                    o.long = true;
                    o.no_owner = true;
                }
                b'o' => {
                    o.long = true;
                    o.no_group = true;
                }
                b'1' => {
                    o.layout = b'1';
                    o.long = false;
                }
                b'C' | b'x' => {
                    o.layout = c;
                    o.long = false;
                }
                b'd' => o.dir_itself = true,
                b'F' => o.classify = true,
                b'p' => o.slash = true,
                b'R' => o.recursive = true,
                b't' | b'S' | b'U' => o.sort = c,
                b'r' => o.reverse = true,
                b'h' => o.human = true,
                b'i' => o.inode = true,
                b's' => o.size = true,
                b'L' => o.deref = true,
                _ => {
                    err("ls", format!("invalid option -- '{}'", c as char));
                    return 2;
                }
            }
        }
    }
    let width = if sys::isatty(1) {
        Some(oscall::io::terminal_size(sys::Fd(1)).map_or(80, |s| usize::from(s.columns()).max(20)))
    } else if matches!(o.layout, b'C' | b'x') {
        Some(
            getenv(b"COLUMNS")
                .and_then(|c| super::number::<usize>(&c))
                .filter(|&c| c > 0)
                .unwrap_or(80),
        )
    } else {
        None
    };
    let implicit = ops.is_empty();
    if implicit {
        ops.push(b".".to_vec());
    }
    let mut status = 0;
    let mut out = Vec::new();
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    for p in &ops {
        // Operands are followed when they are links to directories.
        let m = fs::metadata(&p[..]).or_else(|_| fs::symlink_metadata(&p[..]));
        match m {
            Ok(m) if m.is_dir() && !o.dir_itself => dirs.push(p.clone()),
            Ok(_) => files.push(Entry {
                name: p.clone(),
                path: p.clone(),
                meta: meta_of(&o, p).or_else(|| fs::symlink_metadata(&p[..]).ok()),
            }),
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
    let mut ids = Vec::new();
    sort_entries(&o, &mut files);
    print_entries(&o, &files, width, &mut ids, &mut out);
    let mut dir_entries: Vec<Entry> = dirs
        .into_iter()
        .map(|d| Entry {
            meta: fs::metadata(&d[..]).ok(),
            name: d.clone(),
            path: d,
        })
        .collect();
    sort_entries(&o, &mut dir_entries);
    let headers = files.len() + dir_entries.len() > 1 || o.recursive;
    let mut queue: Vec<Vec<u8>> = dir_entries.into_iter().map(|e| e.path).rev().collect();
    let mut first = files.is_empty();
    while let Some(d) = queue.pop() {
        if headers {
            if !first {
                out.push(b'\n');
            }
            out.extend_from_slice(&d);
            out.extend_from_slice(b":\n");
        }
        first = false;
        match list_dir(&o, &d, width, &mut ids, &mut out) {
            Some(subs) => {
                if o.recursive {
                    queue.extend(subs.into_iter().rev());
                }
            }
            None => status = 2,
        }
        if out.len() > 1 << 16 && sys::write_all(1, &out).is_ok() {
            out.clear();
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
    fn human_sizes() {
        assert_eq!(human(0), "0");
        assert_eq!(human(1536), "1.5K");
        assert_eq!(human(10000), "9.8K");
        assert_eq!(human(102_400), "100K");
        assert_eq!(human(1_048_577), "1.1M");
        assert_eq!(human(8192), "8.0K");
    }

    #[test]
    fn column_layout() {
        let names: Vec<Vec<u8>> = ["d", "dangling", "f", "l"]
            .iter()
            .map(|s| s.as_bytes().to_vec())
            .collect();
        assert_eq!(columns(&names, 80, false), b"d  dangling  f\tl\n");
        assert_eq!(columns(&names, 80, true), b"d  dangling  f\tl\n");
        assert_eq!(columns(&names, 4, false), b"d\ndangling\nf\nl\n");
    }

    #[test]
    fn dates() {
        let now = 1_800_000_000;
        assert_eq!(date(now - 60, 0, now, Some(b"UTC0"), false), "Jan 15 07:59");
        assert_eq!(date(0, 0, now, Some(b"UTC0"), false), "Jan  1  1970");
        assert_eq!(
            date(now + 86400, 0, now, Some(b"UTC0"), false),
            "Jan 16  2027"
        );
    }
}
