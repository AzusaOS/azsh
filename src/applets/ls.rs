//! `ls`, as GNU `ls` in the C locale: the listing formats (`-l -1 -C -x
//! -m`), sorting (`-t -S -X -v -U -f -r`, `--sort`, `--group-directories-first`),
//! filters (`-a -A -B -I --hide`), indicators (`-F -p --file-type`), sizes
//! (`-s -h --si -k --block-size`), times (`-c -u --time --time-style
//! --full-time`), quoting styles (`-b -N -q -Q --quoting-style`, shell
//! escapes on a terminal), `-i -n -g -o -G -L -H -R -d -w -T --zero`.
//! `--color` (see [`lscolor`](super::lscolor)). Dates are in local time (`TZ`):
//! `Mon DD HH:MM` for the last six months and `Mon DD  YYYY` otherwise.

use super::lscolor::{Colors, FileInfo};
use super::{err, getenv, join, quote, usage_hint};
use crate::sys;
use oscall::fs::unix::MetadataExt;
use oscall::fs::{self, FileType, Metadata};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Long,
    One,
    Columns,
    Across,
    Commas,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sort {
    Name,
    None,
    Time,
    Size,
    Extension,
    Version,
    Width,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TimeKind {
    Modify,
    Change,
    Access,
    Birth,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quoting {
    Literal,
    Shell,
    ShellAlways,
    ShellEscape,
    ShellEscapeAlways,
    C,
    Escape,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Indicator {
    None,
    Slash,
    FileType,
    Classify,
}

/// Which command-line links are followed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Deref {
    /// Links to directories, unless `-l`, `-d` or `-F` (the default).
    DirsOnly,
    /// All of them (`-H`).
    CommandLine,
    /// Every link, listed or not (`-L`).
    All,
    /// None.
    Never,
}

struct Opts {
    all: bool,
    almost_all: bool,
    ignore_backups: bool,
    ignore: Vec<Vec<u8>>,
    hide: Vec<Vec<u8>>,
    format: Format,
    numeric: bool,
    show_owner: bool,
    show_group: bool,
    author: bool,
    dir_itself: bool,
    indicator: Indicator,
    recursive: bool,
    sort: Sort,
    sort_given: bool,
    time: TimeKind,
    reverse: bool,
    dirs_first: bool,
    human: Option<u64>,
    block_size: u64,
    block_suffix: Option<String>,
    /// `--block-size` given: it also applies to the `-l` size column.
    size_block_given: bool,
    inode: bool,
    size: bool,
    deref: Deref,
    time_style: Vec<u8>,
    quoting: Quoting,
    hide_control: bool,
    width: usize,
    tabsize: usize,
    zero: bool,
    /// `--color`, when on.
    color: Option<Colors>,
}

/// One name to show.
struct Entry {
    /// As shown.
    name: Vec<u8>,
    /// To look it up.
    path: Vec<u8>,
    /// What is listed: the link itself, or with `-L` its target.
    meta: Option<Metadata>,
    /// The link itself (`lstat`).
    lmeta: Option<Metadata>,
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

/// The type letter `ls -l` shows (`find -ls`, `%y`).
pub(super) fn type_letter(m: &Metadata) -> char {
    type_char(m)
}

/// A user (or group) name, the number when it has none.
pub(super) fn user_name(cache: &mut Vec<(bool, u32, String)>, group: bool, id: u32) -> String {
    id_name(cache, group, id)
}

/// The date column of `ls -l` in local time (`find -ls`).
pub(super) fn ls_date(secs: i64, nanos: u32, now: i64) -> String {
    date(secs, nanos, now, getenv(b"TZ").as_deref(), b"locale")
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

/// The date column of `ls -l` in `style` (`full-iso`, `long-iso`, `iso`,
/// `locale`, `+FORMAT[\nRECENT_FORMAT]`).
fn date(secs: i64, nanos: u32, now: i64, tz: Option<&[u8]>, style: &[u8]) -> String {
    let tm = crate::tz::localtime(secs, tz);
    let recent = secs > now - SIX_MONTHS && secs <= now;
    let style = style.strip_prefix(b"posix-").unwrap_or(style);
    let fmt: Vec<u8> = match style {
        b"full-iso" => {
            let s = crate::tz::strftime(b"%Y-%m-%d %H:%M:%S", &tm);
            let z = crate::tz::strftime(b"%z", &tm);
            return format!(
                "{}.{nanos:09} {}",
                String::from_utf8_lossy(&s),
                String::from_utf8_lossy(&z)
            );
        }
        b"long-iso" => b"%Y-%m-%d %H:%M".to_vec(),
        b"iso" if recent => b"%m-%d %H:%M".to_vec(),
        b"iso" => b"%Y-%m-%d ".to_vec(),
        _ if style.starts_with(b"+") => {
            let f = &style[1..];
            match f.iter().position(|&b| b == b'\n') {
                Some(i) if recent => f[i + 1..].to_vec(),
                Some(i) => f[..i].to_vec(),
                None => f.to_vec(),
            }
        }
        _ if recent => b"%b %e %H:%M".to_vec(),
        _ => b"%b %e  %Y".to_vec(),
    };
    let fmt = super::sysinfo::date_extensions_nanos(&fmt, &tm, nanos);
    String::from_utf8_lossy(&crate::tz::strftime(&fmt, &tm)).into_owned()
}

/// A size as `-h` (`unit` 1024) or `--si` (1000) shows it: rounded up,
/// one decimal under 10.
fn human_unit(n: u64, unit: u64) -> String {
    if n < unit {
        return n.to_string();
    }
    let units: &[char] = if unit == 1000 {
        &['k', 'M', 'G', 'T', 'P', 'E']
    } else {
        &['K', 'M', 'G', 'T', 'P', 'E']
    };
    let unit_f = unit as f64;
    let mut v = n as f64;
    let mut u = 0;
    loop {
        v /= unit_f;
        if v < unit_f || u == units.len() - 1 {
            break;
        }
        u += 1;
    }
    let tenths = (v * 10.0).ceil() / 10.0;
    if tenths < 10.0 {
        format!("{tenths:.1}{}", units[u])
    } else {
        let whole = v.ceil();
        if whole >= unit_f && u < units.len() - 1 {
            format!("1.0{}", units[u + 1])
        } else {
            format!("{whole:.0}{}", units[u])
        }
    }
}

#[cfg(test)]
fn human(n: u64) -> String {
    human_unit(n, 1024)
}

/// A number of bytes as the sizes and block counts show it.
fn show_bytes(o: &Opts, bytes: u64, block: u64) -> String {
    if let Some(unit) = o.human {
        return human_unit(bytes, unit);
    }
    let v = bytes.div_ceil(block.max(1));
    match &o.block_suffix {
        Some(s) => format!("{v}{s}"),
        None => v.to_string(),
    }
}

fn indicator(o: &Opts, m: &Metadata) -> &'static str {
    match (o.indicator, m.file_type()) {
        (Indicator::None, _) => "",
        (_, FileType::Directory) => "/",
        (Indicator::Slash, _) => "",
        (_, FileType::Symlink) => "@",
        (_, FileType::Fifo) => "|",
        (_, FileType::Socket) => "=",
        (Indicator::Classify, _) if m.is_file() && m.raw_mode() & 0o111 != 0 => "*",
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

/// The time `-l` shows and `-t` sorts by.
fn time_of(o: &Opts, e: &Entry) -> (i64, u32) {
    let Some(m) = e.meta.as_ref() else {
        return (0, 0);
    };
    let t = match o.time {
        TimeKind::Modify => m.modified(),
        TimeKind::Access => m.accessed(),
        TimeKind::Change => {
            use std::os::unix::fs::MetadataExt as _;
            let os = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(&e.path);
            let sm = if m.is_symlink() {
                std::fs::symlink_metadata(os)
            } else {
                std::fs::metadata(os)
            };
            return sm.map_or((0, 0), |s| (s.ctime(), s.ctime_nsec() as u32));
        }
        TimeKind::Birth => m.created().unwrap_or(m.modified()),
    };
    (t.secs, t.nanos)
}

/// The part of a name `-X` sorts by: after its last `.`.
fn extension(name: &[u8]) -> &[u8] {
    match name.iter().rposition(|&b| b == b'.') {
        Some(i) if i > 0 || name.len() > 1 => &name[i + 1..],
        _ => b"",
    }
}

/// GNU's `filevercmp` order of a byte in a non-digit run.
fn ver_order(c: Option<u8>) -> i32 {
    match c {
        None => 0,
        Some(c) if c.is_ascii_digit() => 0,
        Some(c) if c.is_ascii_alphabetic() => i32::from(c),
        Some(b'~') => -1,
        Some(c) => i32::from(c) + 256,
    }
}

/// Debian's version comparison, as `filevercmp` uses it.
fn verrevcmp(a: &[u8], b: &[u8]) -> std::cmp::Ordering {
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        let mut first_diff = 0;
        while (i < a.len() && !a[i].is_ascii_digit()) || (j < b.len() && !b[j].is_ascii_digit()) {
            let ac = ver_order(a.get(i).copied());
            let bc = ver_order(b.get(j).copied());
            if ac != bc {
                return ac.cmp(&bc);
            }
            i += 1;
            j += 1;
        }
        while a.get(i) == Some(&b'0') {
            i += 1;
        }
        while b.get(j) == Some(&b'0') {
            j += 1;
        }
        while i < a.len() && j < b.len() && a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            if first_diff == 0 {
                first_diff = i32::from(a[i]) - i32::from(b[j]);
            }
            i += 1;
            j += 1;
        }
        if i < a.len() && a[i].is_ascii_digit() {
            return std::cmp::Ordering::Greater;
        }
        if j < b.len() && b[j].is_ascii_digit() {
            return std::cmp::Ordering::Less;
        }
        if first_diff != 0 {
            return first_diff.cmp(&0);
        }
    }
    std::cmp::Ordering::Equal
}

/// The length of `name` without its version-sort suffix
/// (`(\.[A-Za-z~][A-Za-z0-9~]*)*$`).
fn ver_prefix_len(name: &[u8]) -> usize {
    let mut end = name.len();
    let mut i = name.len();
    // Scan suffixes from the right.
    while let Some(dot) = name[..i].iter().rposition(|&b| b == b'.') {
        let part = &name[dot + 1..i];
        let ok = part
            .first()
            .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'~')
            && part.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'~');
        if !ok || dot == 0 {
            break;
        }
        end = dot;
        i = dot;
    }
    end
}

/// GNU's `filevercmp`.
pub(super) fn filevercmp(a: &[u8], b: &[u8]) -> std::cmp::Ordering {
    use std::cmp::Ordering::{Equal, Greater, Less};
    if a == b {
        return Equal;
    }
    for special in [&b""[..], b".", b".."] {
        if a == special {
            return Less;
        }
        if b == special {
            return Greater;
        }
    }
    match (a.first() == Some(&b'.'), b.first() == Some(&b'.')) {
        (true, false) => return Less,
        (false, true) => return Greater,
        _ => {}
    }
    let (a2, b2) = if a.first() == Some(&b'.') {
        (&a[1..], &b[1..])
    } else {
        (a, b)
    };
    let (pa, pb) = (ver_prefix_len(a2), ver_prefix_len(b2));
    let r = if pa == pb && a2[..pa] == b2[..pb] {
        Equal
    } else {
        verrevcmp(&a2[..pa], &b2[..pb])
    };
    if r == Equal {
        verrevcmp(a2, b2).then(a.cmp(b))
    } else {
        r
    }
}

fn sort_entries(o: &Opts, v: &mut [Entry]) {
    use std::cmp::Ordering;
    let name_cmp = |a: &Entry, b: &Entry| a.name.cmp(&b.name);
    let cmp = |a: &Entry, b: &Entry| -> Ordering {
        let r = match o.sort {
            Sort::None => Ordering::Equal,
            Sort::Name => name_cmp(a, b),
            Sort::Time => {
                let t = |e: &Entry| time_of(o, e);
                t(b).cmp(&t(a)).then_with(|| name_cmp(a, b))
            }
            Sort::Size => {
                let s = |e: &Entry| e.meta.as_ref().map_or(0, Metadata::len);
                s(b).cmp(&s(a)).then_with(|| name_cmp(a, b))
            }
            Sort::Extension => extension(&a.name)
                .cmp(extension(&b.name))
                .then_with(|| name_cmp(a, b)),
            Sort::Version => filevercmp(&a.name, &b.name),
            Sort::Width => {
                let w = |e: &Entry| width_of(&e.name);
                w(a).cmp(&w(b)).then_with(|| name_cmp(a, b))
            }
        };
        if o.reverse { r.reverse() } else { r }
    };
    if o.sort == Sort::None && !o.dirs_first {
        return;
    }
    let is_dir = |e: &Entry| {
        e.meta.as_ref().is_some_and(Metadata::is_dir)
            || (e.lmeta.as_ref().is_some_and(Metadata::is_symlink)
                && fs::metadata(&e.path[..]).is_ok_and(|m| m.is_dir()))
    };
    v.sort_by(|a, b| {
        let d = if o.dirs_first {
            is_dir(b).cmp(&is_dir(a))
        } else {
            Ordering::Equal
        };
        d.then_with(|| cmp(a, b))
    });
}

/// Writes padding from column `from` to `to`, with tabs where they fit
/// (`tabsize` 0: spaces only), as GNU ls does.
fn indent(out: &mut Vec<u8>, mut from: usize, to: usize, tabsize: usize) {
    while from < to {
        if tabsize != 0 && to / tabsize > (from + 1) / tabsize {
            out.push(b'\t');
            from += tabsize - from % tabsize;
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
/// its widest cell (of `lens`) plus two. `emit` writes cell `i` that
/// starts at a column.
fn columns(
    lens: &[usize],
    width: usize,
    across: bool,
    tabsize: usize,
    emit: &mut dyn FnMut(usize, usize, &mut Vec<u8>),
    out: &mut Vec<u8>,
) {
    let n = lens.len();
    if n == 0 {
        return;
    }
    let mut best: (usize, Vec<usize>) = (1, vec![lens.iter().copied().max().unwrap_or(0)]);
    let max_cols = if width == 0 { n } else { n.min(width / 3 + 1) };
    for cols in (2..=max_cols).rev() {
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
        if width == 0 || widths.iter().sum::<usize>() < width {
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
            if i >= n {
                break;
            }
            emit(i, pos, out);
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
            indent(out, pos + lens[i], end, tabsize);
            pos = end;
        }
        out.push(b'\n');
    }
}

/// What colors an entry: its mode, and for a link (when GNU looks) its
/// target's.
fn color_info<'a>(o: &Opts, c: &Colors, e: &Entry, name: &'a [u8]) -> FileInfo<'a> {
    let m = e.meta.as_ref();
    let check = c.check_links(o.format == Format::Long) || o.dirs_first;
    let (linkok, linkmode) = if m.is_some_and(Metadata::is_symlink)
        && (o.format == Format::Long || check)
        && (matches!(o.indicator, Indicator::FileType | Indicator::Classify) || check)
    {
        match fs::metadata(&e.path[..]) {
            Ok(t) => (Some(true), Some(t.raw_mode())),
            Err(_) => (Some(false), None),
        }
    } else {
        (None, None)
    };
    FileInfo {
        name,
        mode: m.map(Metadata::raw_mode),
        nlink: m.map_or(1, Metadata::links),
        linkok,
        linkmode,
    }
}

/// Writes a name `q` (quoted) of entry `e`, with a space first when
/// `pad`: in its color when they are on, as GNU's
/// `print_name_with_quoting`, `target` for the target of a link. `start`
/// is its column, for the clear to the end of a line it may wrap.
/// Returns its width.
fn put_name(
    o: &Opts,
    e: &Entry,
    q: &[u8],
    pad: bool,
    target: Option<&[u8]>,
    start: usize,
    out: &mut Vec<u8>,
) -> usize {
    if pad {
        out.push(b' ');
    }
    let len = q.len() + usize::from(pad);
    let Some(c) = &o.color else {
        out.extend_from_slice(q);
        return len;
    };
    let info = color_info(o, c, e, target.unwrap_or(&e.name));
    let seq = c.for_file(&info, target.is_some());
    if let Some(seq) = &seq {
        c.start(out, seq);
    }
    out.extend_from_slice(q);
    if c.resets(seq.as_deref()) {
        c.non_filename(out);
        if o.width != 0 && start / o.width != (start + len).saturating_sub(1) / o.width {
            c.clear_to_eol(out);
        }
    }
    len
}

/// Whether the shell styles must quote `name`.
fn needs_quotes(name: &[u8]) -> bool {
    name.is_empty()
        || name.first().is_some_and(|c| matches!(c, b'#' | b'~'))
        || name
            .iter()
            .any(|&c| c < 0x20 || c == 0x7f || b" !\"$&'()*;<=>?[\\]^`{|}".contains(&c))
}

/// `name` as the quoting style shows it.
fn quote_name(o: &Opts, name: &[u8]) -> Vec<u8> {
    let control = |c: u8| c < 0x20 || c == 0x7f;
    let escape_c = |c: u8, out: &mut Vec<u8>| {
        let e = match c {
            b'\n' => b'n',
            b'\t' => b't',
            b'\r' => b'r',
            7 => b'a',
            8 => b'b',
            12 => b'f',
            11 => b'v',
            _ => {
                out.extend_from_slice(format!("\\{c:03o}").as_bytes());
                return;
            }
        };
        out.push(b'\\');
        out.push(e);
    };
    match o.quoting {
        Quoting::Literal => {
            if o.hide_control {
                name.iter()
                    .map(|&c| if control(c) { b'?' } else { c })
                    .collect()
            } else {
                name.to_vec()
            }
        }
        Quoting::Escape | Quoting::C => {
            let mut out = Vec::new();
            let c_style = o.quoting == Quoting::C;
            if c_style {
                out.push(b'"');
            }
            for &c in name {
                match c {
                    b'\\' => out.extend_from_slice(b"\\\\"),
                    b'"' if c_style => out.extend_from_slice(b"\\\""),
                    b' ' if !c_style => out.extend_from_slice(b"\\ "),
                    _ if control(c) => escape_c(c, &mut out),
                    _ => out.push(c),
                }
            }
            if c_style {
                out.push(b'"');
            }
            out
        }
        Quoting::Shell | Quoting::ShellAlways => {
            let shown: Vec<u8> = if o.hide_control {
                name.iter()
                    .map(|&c| if control(c) { b'?' } else { c })
                    .collect()
            } else {
                name.to_vec()
            };
            if o.quoting == Quoting::Shell && !needs_quotes(&shown) {
                return shown;
            }
            if shown.contains(&b'\'') && !shown.iter().any(|c| b"\"$`\\!".contains(c)) {
                let mut out = vec![b'"'];
                out.extend_from_slice(&shown);
                out.push(b'"');
                return out;
            }
            let mut out = vec![b'\''];
            for &c in &shown {
                if c == b'\'' {
                    out.extend_from_slice(b"'\\''");
                } else {
                    out.push(c);
                }
            }
            out.push(b'\'');
            out
        }
        Quoting::ShellEscape | Quoting::ShellEscapeAlways => {
            if o.quoting == Quoting::ShellEscape && !needs_quotes(name) {
                return name.to_vec();
            }
            super::qf(name).into_bytes()
        }
    }
}

/// What starts the cell of an entry: inode and block count (`-i`, `-s`).
struct Prefix {
    inode_w: usize,
    block_w: usize,
}

fn block_text(o: &Opts, m: &Metadata) -> String {
    show_bytes(o, m.blocks() * 512, o.block_size)
}

/// Prints `entries` (already sorted) as one listing.
fn print_entries(
    o: &Opts,
    entries: &[Entry],
    ids: &mut Vec<(bool, u32, String)>,
    out: &mut Vec<u8>,
) {
    let tz = getenv(b"TZ");
    let now = crate::tz::now();
    let pre = Prefix {
        inode_w: entries
            .iter()
            .map(|e| e.meta.as_ref().map_or(1, |m| m.inode().to_string().len()))
            .max()
            .unwrap_or(0),
        block_w: entries
            .iter()
            .map(|e| e.meta.as_ref().map_or(1, |m| block_text(o, m).len()))
            .max()
            .unwrap_or(0),
    };
    let prefix = |e: &Entry| {
        let mut p = String::new();
        if o.inode {
            let v = e
                .meta
                .as_ref()
                .map_or("?".to_string(), |m| m.inode().to_string());
            p.push_str(&format!("{v:>w$} ", w = pre.inode_w));
        }
        if o.size {
            let v = e
                .meta
                .as_ref()
                .map_or("?".to_string(), |m| block_text(o, m));
            p.push_str(&format!("{v:>w$} ", w = pre.block_w));
        }
        p
    };
    let names: Vec<Vec<u8>> = entries.iter().map(|e| quote_name(o, &e.name)).collect();
    // GNU indents names by one when others start with a quote.
    let align = matches!(o.quoting, Quoting::Shell | Quoting::ShellEscape)
        && o.format != Format::Commas
        && names
            .iter()
            .zip(entries)
            .any(|(q, e)| q != &e.name && matches!(q.first(), Some(b'\'' | b'"')));
    let padded = |k: usize| align && !matches!(names[k].first(), Some(b'\'' | b'"'));
    let eol = if o.zero { 0 } else { b'\n' };
    if o.format == Format::Long {
        print_long(
            o,
            entries,
            &names,
            &prefix,
            &padded,
            ids,
            now,
            tz.as_deref(),
            out,
        );
        return;
    }
    let ind = |e: &Entry| e.meta.as_ref().map_or("", |m| indicator(o, m));
    // The width of each cell.
    let lens: Vec<usize> = entries
        .iter()
        .enumerate()
        .map(|(k, e)| prefix(e).len() + usize::from(padded(k)) + width_of(&names[k]) + ind(e).len())
        .collect();
    let mut emit = |k: usize, col: usize, out: &mut Vec<u8>| {
        let e = &entries[k];
        if let Some(c) = &o.color {
            c.set_normal(out);
        }
        out.extend_from_slice(prefix(e).as_bytes());
        put_name(o, e, &names[k], padded(k), None, col, out);
        out.extend_from_slice(ind(e).as_bytes());
    };
    match o.format {
        Format::Columns | Format::Across if !o.zero => {
            columns(
                &lens,
                o.width,
                o.format == Format::Across,
                o.tabsize,
                &mut emit,
                out,
            );
        }
        Format::Commas => {
            let mut pos = 0;
            for (k, &len) in lens.iter().enumerate() {
                if k > 0 {
                    out.push(b',');
                    if o.width == 0 || pos + len + 2 < o.width {
                        out.push(b' ');
                        pos += 2;
                    } else {
                        out.push(b'\n');
                        pos = 0;
                    }
                }
                emit(k, pos, out);
                pos += len;
            }
            if !lens.is_empty() {
                out.push(eol);
            }
        }
        _ => {
            for k in 0..entries.len() {
                emit(k, 0, out);
                out.push(eol);
            }
        }
    }
}

/// `ls -l` lines.
#[allow(clippy::too_many_arguments)]
fn print_long(
    o: &Opts,
    entries: &[Entry],
    names: &[Vec<u8>],
    prefix: &dyn Fn(&Entry) -> String,
    padded: &dyn Fn(usize) -> bool,
    ids: &mut Vec<(bool, u32, String)>,
    now: i64,
    tz: Option<&[u8]>,
    out: &mut Vec<u8>,
) {
    struct Row {
        pre: String,
        mode: String,
        links: String,
        owner: String,
        group: String,
        author: String,
        size: String,
        major: String,
        minor: String,
        date: String,
    }
    let mut rows = Vec::new();
    for e in entries {
        let Some(m) = e.meta.as_ref() else {
            rows.push(Row {
                pre: prefix(e),
                mode: format!("{}?????????", e.lmeta.as_ref().map_or('?', type_char)),
                links: "?".into(),
                owner: "?".into(),
                group: "?".into(),
                author: "?".into(),
                size: "?".into(),
                major: String::new(),
                minor: String::new(),
                date: "?".into(),
            });
            continue;
        };
        let user = |ids: &mut Vec<(bool, u32, String)>| {
            if o.numeric {
                m.uid().to_string()
            } else {
                id_name(ids, false, m.uid())
            }
        };
        let owner = user(ids);
        let group = if o.numeric {
            m.gid().to_string()
        } else {
            id_name(ids, true, m.gid())
        };
        let (size, major, minor) =
            if matches!(m.file_type(), FileType::CharDevice | FileType::BlockDevice) {
                let r = m.rdev();
                (
                    String::new(),
                    fs::unix::device_major(r).to_string(),
                    fs::unix::device_minor(r).to_string(),
                )
            } else {
                (
                    show_bytes(
                        o,
                        m.len(),
                        if o.human.is_some() { 1 } else { o.size_unit() },
                    ),
                    String::new(),
                    String::new(),
                )
            };
        let (secs, nanos) = time_of(o, e);
        rows.push(Row {
            pre: prefix(e),
            mode: mode_string_raw(m.raw_mode(), type_char(m)),
            links: m.links().to_string(),
            author: owner.clone(),
            owner,
            group,
            size,
            major,
            minor,
            date: date(secs, nanos, now, tz, &o.time_style),
        });
    }
    let max = |f: &dyn Fn(&Row) -> usize| rows.iter().map(f).max().unwrap_or(0);
    let lw = max(&|r| r.links.len());
    let ow = max(&|r| r.owner.len());
    let gw = max(&|r| r.group.len());
    let majw = max(&|r| r.major.len());
    let minw = max(&|r| r.minor.len());
    let devw = if rows.iter().any(|r| !r.major.is_empty()) {
        majw + 2 + minw
    } else {
        0
    };
    let sw = max(&|r| r.size.len()).max(devw);
    let dw = max(&|r| r.date.len());
    for (k, (r, e)) in rows.iter().zip(entries).enumerate() {
        let mut line = format!("{}{} {:>lw$} ", r.pre, r.mode, r.links);
        if o.show_owner {
            line.push_str(&format!("{:<ow$} ", r.owner));
        }
        if o.show_group {
            line.push_str(&format!("{:<gw$} ", r.group));
        }
        if o.author {
            line.push_str(&format!("{:<ow$} ", r.author));
        }
        // GNU counts the column of the name from after the owners.
        let owners_end = if o.show_owner || o.show_group || o.author {
            line.len()
        } else {
            0
        };
        if r.major.is_empty() {
            line.push_str(&format!("{:>sw$} ", r.size));
        } else {
            let dev = format!("{:>majw$}, {:>minw$}", r.major, r.minor);
            line.push_str(&format!("{dev:>sw$} "));
        }
        if e.meta.is_none() {
            line.push_str(&format!("{:>dw$} ", r.date));
        } else {
            line.push_str(&format!("{:<dw$} ", r.date));
        }
        if let Some(c) = &o.color {
            c.set_normal(out);
        }
        out.extend_from_slice(line.as_bytes());
        let col = width_of(line.as_bytes()) - owners_end;
        let w = put_name(o, e, &names[k], padded(k), None, col, out);
        match e.meta.as_ref() {
            Some(m) if m.is_symlink() => {
                if let Ok(t) = fs::read_link_vec(&e.path[..]) {
                    out.extend_from_slice(b" -> ");
                    put_name(o, e, &quote_name(o, &t), false, Some(&t), col + w + 4, out);
                    if o.indicator != Indicator::None
                        && let Ok(tm) = fs::metadata(&e.path[..])
                    {
                        let ind = indicator(o, &tm);
                        if ind != "@" {
                            out.extend_from_slice(ind.as_bytes());
                        }
                    }
                }
            }
            Some(m) => out.extend_from_slice(indicator(o, m).as_bytes()),
            None => {}
        }
        out.push(if o.zero { 0 } else { b'\n' });
    }
}

impl Opts {
    /// The unit of the size column of `-l` (`--block-size`, 1 otherwise).
    fn size_unit(&self) -> u64 {
        if self.block_suffix.is_some() || self.size_block_given {
            self.block_size
        } else {
            1
        }
    }
}

/// A shell pattern match for `-I`/`--hide`.
fn pattern_match(pat: &[u8], name: &[u8]) -> bool {
    crate::glob::matches_with(
        pat,
        name,
        crate::glob::MatchOpts {
            period: true,
            ..Default::default()
        },
    )
}

/// Whether `name` is listed in a directory.
fn shown(o: &Opts, name: &[u8]) -> bool {
    let hidden = name.first() == Some(&b'.');
    let dots = name == b"." || name == b"..";
    if hidden && !o.all && !(o.almost_all && !dots) {
        return false;
    }
    if o.all && dots {
        return true;
    }
    if o.ignore_backups && name.ends_with(b"~") {
        return false;
    }
    if o.ignore.iter().any(|p| pattern_match(p, name)) {
        return false;
    }
    if !o.all && !o.almost_all && o.hide.iter().any(|p| pattern_match(p, name)) {
        return false;
    }
    true
}

/// Fills in what to show for `path`.
fn entry(o: &Opts, name: Vec<u8>, path: Vec<u8>, follow: bool) -> (Entry, Option<sys::Error>) {
    let lmeta = fs::symlink_metadata(&path[..]).ok();
    let mut error = None;
    let meta = if follow && lmeta.as_ref().is_some_and(Metadata::is_symlink) {
        match fs::metadata(&path[..]) {
            Ok(m) => Some(m),
            Err(e) => {
                error = Some(e);
                None
            }
        }
    } else {
        lmeta
    };
    let _ = o;
    (
        Entry {
            name,
            path,
            meta,
            lmeta,
        },
        error,
    )
}

/// Whether `-l`-style details (and so a `stat` of each entry) are shown.
fn needs_details(o: &Opts) -> bool {
    o.format == Format::Long
        || o.inode
        || o.size
        || !matches!(
            o.sort,
            Sort::Name | Sort::None | Sort::Extension | Sort::Version | Sort::Width
        )
        || o.indicator != Indicator::None
        || o.dirs_first
        || o.color.is_some()
}

/// Lists directory `dir`: returns the subdirectories to visit with `-R`,
/// and the exit status.
fn list_dir(
    o: &Opts,
    dir: &[u8],
    top: bool,
    ids: &mut Vec<(bool, u32, String)>,
    out: &mut Vec<u8>,
) -> (Vec<Vec<u8>>, i32) {
    let mut d = match fs::Dir::open(dir) {
        Ok(d) => d,
        Err(e) => {
            flush(out);
            err(
                "ls",
                format!(
                    "cannot open directory {}: {}",
                    super::qf(dir),
                    sys::strerror(e)
                ),
            );
            return (Vec::new(), if top { 2 } else { 1 });
        }
    };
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
    let mut status = 0;
    let mut entries = Vec::new();
    let details = needs_details(o) || o.recursive;
    for n in names {
        if !shown(o, &n) {
            continue;
        }
        // As GNU: `name`, not `./name`, in the listing of `.`.
        let path = if dir == b"." {
            n.clone()
        } else {
            join(dir, &n)
        };
        if !details && o.deref != Deref::All {
            entries.push(Entry {
                name: n,
                lmeta: None,
                meta: None,
                path,
            });
            continue;
        }
        let (e, error) = entry(o, n, path, o.deref == Deref::All);
        if let Some(error) = error
            && (needs_details(o))
        {
            flush(out);
            err(
                "ls",
                format!(
                    "cannot access {}: {}",
                    super::qf(&e.path),
                    sys::strerror(error)
                ),
            );
            status = 1;
        }
        entries.push(e);
    }
    sort_entries(o, &mut entries);
    if o.format == Format::Long || o.size {
        let blocks: u64 = entries
            .iter()
            .filter_map(|e| e.meta.as_ref())
            .map(|m| m.blocks() * 512)
            .sum();
        let t = if let Some(unit) = o.human {
            human_unit(blocks, unit)
        } else {
            show_bytes(o, blocks, o.block_size)
        };
        out.extend_from_slice(format!("total {t}").as_bytes());
        out.push(if o.zero { 0 } else { b'\n' });
    }
    print_entries(o, &entries, ids, out);
    let subs = entries
        .iter()
        .filter(|e| e.name != b"." && e.name != b"..")
        .filter(|e| {
            e.meta.as_ref().is_some_and(Metadata::is_dir)
                && !(o.deref != Deref::All && e.lmeta.as_ref().is_some_and(Metadata::is_symlink))
        })
        .map(|e| join(dir, &e.name))
        .collect();
    (subs, status)
}

/// Writes what is pending, so that errors come in order.
fn flush(out: &mut Vec<u8>) {
    if sys::write_all(1, out).is_ok() {
        out.clear();
    }
}

/// A quoting style by name.
fn parse_quoting(v: &[u8]) -> Option<Quoting> {
    Some(match v {
        b"literal" => Quoting::Literal,
        b"shell" => Quoting::Shell,
        b"shell-always" => Quoting::ShellAlways,
        b"shell-escape" => Quoting::ShellEscape,
        b"shell-escape-always" => Quoting::ShellEscapeAlways,
        b"c" | b"c-maybe" | b"locale" | b"clocale" => Quoting::C,
        b"escape" => Quoting::Escape,
        _ => return None,
    })
}

/// A `--block-size` value: (bytes, suffix to show).
fn parse_block_size(v: &[u8]) -> Option<(u64, Option<String>)> {
    let digits = v.iter().take_while(|b| b.is_ascii_digit()).count();
    let n: u64 = if digits == 0 {
        1
    } else {
        std::str::from_utf8(&v[..digits]).ok()?.parse().ok()?
    };
    let suffix = &v[digits..];
    let (_, _, mult) = if suffix.is_empty() {
        (false, false, 1)
    } else {
        let mut t = b"1".to_vec();
        t.extend_from_slice(suffix);
        super::textproc::parse_count(&t)?
    };
    if n == 0 {
        return None;
    }
    let shown = (digits == 0).then(|| String::from_utf8_lossy(suffix).into_owned());
    Some((n * mult, shown))
}

pub fn ls(argv: &[Vec<u8>]) -> i32 {
    use super::HasArg::{No, Optional, Yes};
    const LONG: &[super::LongOpt] = &[
        ("all", b'a', No),
        ("almost-all", b'A', No),
        ("author", 0x80, No),
        ("escape", b'b', No),
        ("block-size", 0x81, Yes),
        ("ignore-backups", b'B', No),
        ("color", 0x82, Optional),
        ("colour", 0x82, Optional),
        ("directory", b'd', No),
        ("dired", b'D', No),
        ("classify", b'F', Optional),
        ("file-type", 0x83, No),
        ("format", 0x84, Yes),
        ("full-time", 0x85, No),
        ("group-directories-first", 0x86, No),
        ("no-group", b'G', No),
        ("human-readable", b'h', No),
        ("si", 0x87, No),
        ("dereference-command-line", b'H', No),
        ("dereference-command-line-symlink-to-dir", 0x88, No),
        ("hide", 0x89, Yes),
        ("hyperlink", 0x8a, Optional),
        ("indicator-style", 0x8b, Yes),
        ("inode", b'i', No),
        ("ignore", b'I', Yes),
        ("kibibytes", b'k', No),
        ("dereference", b'L', No),
        ("literal", b'N', No),
        ("numeric-uid-gid", b'n', No),
        ("hide-control-chars", b'q', No),
        ("show-control-chars", 0x8c, No),
        ("quote-name", b'Q', No),
        ("quoting-style", 0x8d, Yes),
        ("reverse", b'r', No),
        ("recursive", b'R', No),
        ("size", b's', No),
        ("sort", 0x8e, Yes),
        ("time", 0x8f, Yes),
        ("time-style", 0x90, Yes),
        ("tabsize", b'T', Yes),
        ("width", b'w', Yes),
        ("context", b'Z', No),
        ("zero", 0x91, No),
        ("help", 0x92, No),
        ("version", 0x93, No),
    ];
    let Some((opts, ops)) = super::getopt(
        "ls",
        argv,
        "abcdfghiklmnopqrstuvw:xABCDFGHI:LNQRST:UXZ1",
        LONG,
        false,
    ) else {
        return 2;
    };
    let tty = sys::isatty(1);
    let mut o = Opts {
        all: false,
        almost_all: false,
        ignore_backups: false,
        ignore: Vec::new(),
        hide: Vec::new(),
        format: if tty { Format::Columns } else { Format::One },
        numeric: false,
        show_owner: true,
        show_group: true,
        author: false,
        dir_itself: false,
        indicator: Indicator::None,
        recursive: false,
        sort: Sort::Name,
        sort_given: false,
        time: TimeKind::Modify,
        reverse: false,
        dirs_first: false,
        human: None,
        block_size: 1024,
        block_suffix: None,
        size_block_given: false,
        inode: false,
        size: false,
        deref: Deref::DirsOnly,
        time_style: getenv(b"TIME_STYLE").unwrap_or_else(|| b"locale".to_vec()),
        quoting: if tty {
            Quoting::ShellEscape
        } else {
            Quoting::Literal
        },
        hide_control: tty,
        width: 80,
        tabsize: 8,
        zero: false,
        color: None,
    };
    let mut color = false;
    if let Some(q) = getenv(b"QUOTING_STYLE") {
        match parse_quoting(&q) {
            Some(style) => o.quoting = style,
            None => err(
                "ls",
                format!(
                    "ignoring invalid value of environment variable QUOTING_STYLE: {}",
                    quote(&q)
                ),
            ),
        }
    }
    let mut width: Option<usize> = None;
    let mut explicit_deref = false;
    let mut time_given = false;
    let bad_arg = |what: &str, v: &[u8], valid: &[&[&str]]| -> i32 {
        err(
            "ls",
            format!(
                "invalid argument {} for {}",
                quote(v),
                quote(what.as_bytes())
            ),
        );
        let mut text = String::from("Valid arguments are:\n");
        for group in valid {
            let names: Vec<String> = group.iter().map(|a| quote(a.as_bytes())).collect();
            text.push_str(&format!("  - {}\n", names.join(", ")));
        }
        let _ = sys::write_all(2, text.as_bytes());
        usage_hint("ls");
        1
    };
    const WHEN: &[&[&str]] = &[
        &["always", "yes", "force"],
        &["never", "no", "none"],
        &["auto", "tty", "if-tty"],
    ];
    for (c, v) in &opts {
        let v = v.clone().unwrap_or_default();
        match c {
            b'a' => {
                o.all = true;
                o.almost_all = false;
            }
            b'A' => {
                o.almost_all = true;
                o.all = false;
            }
            0x80 => o.author = true,
            b'b' => o.quoting = Quoting::Escape,
            0x81 => match parse_block_size(&v) {
                Some((n, s)) => {
                    o.block_size = n;
                    o.block_suffix = s;
                    o.size_block_given = true;
                    o.human = None;
                }
                None => {
                    err("ls", format!("invalid --block-size argument {}", quote(&v)));
                    return 2;
                }
            },
            b'B' => o.ignore_backups = true,
            b'c' => {
                o.time = TimeKind::Change;
                time_given = true;
            }
            b'u' => {
                o.time = TimeKind::Access;
                time_given = true;
            }
            0x82 => match v.as_slice() {
                b"" | b"always" | b"yes" | b"force" => color = true,
                b"never" | b"no" | b"none" => color = false,
                b"auto" | b"tty" | b"if-tty" => color = tty,
                _ => {
                    return bad_arg("--color", &v, WHEN);
                }
            },
            b'd' => o.dir_itself = true,
            b'D' => {}
            b'f' => {
                o.all = true;
                o.sort = Sort::None;
                o.sort_given = true;
            }
            b'F' => match v.as_slice() {
                b"" | b"always" | b"yes" | b"force" => o.indicator = Indicator::Classify,
                b"auto" | b"tty" | b"if-tty" => {
                    if tty {
                        o.indicator = Indicator::Classify;
                    }
                }
                b"never" | b"no" | b"none" => o.indicator = Indicator::None,
                _ => return bad_arg("--classify", &v, WHEN),
            },
            0x83 => o.indicator = Indicator::FileType,
            b'p' => o.indicator = Indicator::Slash,
            0x8b => {
                o.indicator = match v.as_slice() {
                    b"none" => Indicator::None,
                    b"slash" => Indicator::Slash,
                    b"file-type" => Indicator::FileType,
                    b"classify" => Indicator::Classify,
                    _ => {
                        return bad_arg(
                            "--indicator-style",
                            &v,
                            &[&["none"], &["slash"], &["file-type"], &["classify"]],
                        );
                    }
                }
            }
            0x84 => {
                o.format = match v.as_slice() {
                    b"verbose" | b"long" => Format::Long,
                    b"commas" => Format::Commas,
                    b"horizontal" | b"across" => Format::Across,
                    b"vertical" => Format::Columns,
                    b"single-column" => Format::One,
                    _ => {
                        return bad_arg(
                            "--format",
                            &v,
                            &[
                                &["verbose", "long"],
                                &["commas"],
                                &["horizontal", "across"],
                                &["vertical"],
                                &["single-column"],
                            ],
                        );
                    }
                }
            }
            0x85 => {
                o.format = Format::Long;
                o.time_style = b"full-iso".to_vec();
            }
            0x86 => o.dirs_first = true,
            b'g' => {
                o.format = Format::Long;
                o.show_owner = false;
            }
            b'o' => {
                o.format = Format::Long;
                o.show_group = false;
            }
            b'G' => o.show_group = false,
            b'h' => o.human = Some(1024),
            0x87 => o.human = Some(1000),
            b'H' => {
                o.deref = Deref::CommandLine;
                explicit_deref = true;
            }
            0x88 => {
                o.deref = Deref::DirsOnly;
                explicit_deref = true;
            }
            b'L' => {
                o.deref = Deref::All;
                explicit_deref = true;
            }
            0x89 => o.hide.push(v),
            b'I' => o.ignore.push(v),
            0x8a => {}
            b'i' => o.inode = true,
            b'k' => {
                o.block_size = 1024;
                o.block_suffix = None;
            }
            b'l' => o.format = Format::Long,
            b'n' => {
                o.format = Format::Long;
                o.numeric = true;
            }
            b'm' => o.format = Format::Commas,
            b'x' => o.format = Format::Across,
            b'C' => o.format = Format::Columns,
            b'1' => o.format = Format::One,
            b'N' => o.quoting = Quoting::Literal,
            b'q' => o.hide_control = true,
            0x8c => o.hide_control = false,
            b'Q' => o.quoting = Quoting::C,
            0x8d => {
                o.quoting = match parse_quoting(&v) {
                    Some(q) => q,
                    None => {
                        return bad_arg(
                            "--quoting-style",
                            &v,
                            &[
                                &["literal"],
                                &["shell"],
                                &["shell-always"],
                                &["shell-escape"],
                                &["shell-escape-always"],
                                &["c"],
                                &["c-maybe"],
                                &["escape"],
                                &["locale"],
                                &["clocale"],
                            ],
                        );
                    }
                }
            }
            b'r' => o.reverse = true,
            b'R' => o.recursive = true,
            b's' => o.size = true,
            b'S' => {
                o.sort = Sort::Size;
                o.sort_given = true;
            }
            b't' => {
                o.sort = Sort::Time;
                o.sort_given = true;
            }
            b'U' => {
                o.sort = Sort::None;
                o.sort_given = true;
            }
            b'v' => {
                o.sort = Sort::Version;
                o.sort_given = true;
            }
            b'X' => {
                o.sort = Sort::Extension;
                o.sort_given = true;
            }
            0x8e => {
                o.sort = match v.as_slice() {
                    b"none" => Sort::None,
                    b"name" => Sort::Name,
                    b"time" => Sort::Time,
                    b"size" => Sort::Size,
                    b"extension" => Sort::Extension,
                    b"version" => Sort::Version,
                    b"width" => Sort::Width,
                    _ => {
                        return bad_arg(
                            "--sort",
                            &v,
                            &[
                                &["none"],
                                &["size"],
                                &["time"],
                                &["version"],
                                &["extension"],
                                &["name"],
                                &["width"],
                            ],
                        );
                    }
                };
                o.sort_given = true;
            }
            0x8f => {
                o.time = match v.as_slice() {
                    b"atime" | b"access" | b"use" => TimeKind::Access,
                    b"ctime" | b"status" => TimeKind::Change,
                    b"mtime" | b"modification" => TimeKind::Modify,
                    b"birth" | b"creation" => TimeKind::Birth,
                    _ => {
                        return bad_arg(
                            "--time",
                            &v,
                            &[
                                &["atime", "access", "use"],
                                &["ctime", "status"],
                                &["mtime", "modification"],
                                &["birth", "creation"],
                            ],
                        );
                    }
                };
                time_given = true;
            }
            0x90 => o.time_style = v,
            b'T' => match super::number::<usize>(&v) {
                Some(n) => o.tabsize = n,
                None => {
                    err("ls", format!("invalid tab size: {}", quote(&v)));
                    return 2;
                }
            },
            b'w' => match super::number::<usize>(&v) {
                Some(n) => width = Some(n),
                None => {
                    err("ls", format!("invalid line width: {}", quote(&v)));
                    return 2;
                }
            },
            b'Z' => {}
            0x91 => {
                o.zero = true;
                o.hide_control = false;
                o.quoting = Quoting::Literal;
            }
            0x92 => return super::help("ls", "[OPTION]... [FILE]..."),
            0x93 => return super::version("ls"),
            _ => {}
        }
    }
    let style = o
        .time_style
        .strip_prefix(b"posix-")
        .unwrap_or(&o.time_style);
    if o.format == Format::Long
        && !(style.starts_with(b"+")
            || matches!(style, b"full-iso" | b"long-iso" | b"iso" | b"locale"))
    {
        err(
            "ls",
            format!("invalid argument {} for 'time style'", quote(&o.time_style)),
        );
        let _ = sys::write_all(
            2,
            b"Valid arguments are:\n  - [posix-]full-iso\n  - [posix-]long-iso\n  - [posix-]iso\n  - [posix-]locale\n  - +FORMAT (e.g., +%H:%M) for a 'date'-style format\n",
        );
        usage_hint("ls");
        return 2;
    }
    if color {
        o.color = Colors::from_env();
        if o.color.is_some() {
            // As GNU: no tabs among colors.
            o.tabsize = 0;
        }
    }
    // -c/-u sort by that time unless -l shows it (or a sort was asked).
    if time_given && !o.sort_given && o.format != Format::Long {
        o.sort = Sort::Time;
    }
    if o.zero && matches!(o.format, Format::Columns | Format::Across) {
        o.format = Format::One;
    }
    o.width = width.unwrap_or_else(|| {
        let from_env = getenv(b"COLUMNS").and_then(|c| super::number::<usize>(&c));
        if let Some(c) = from_env.filter(|&c| c > 0) {
            return c;
        }
        if tty {
            oscall::io::terminal_size(sys::Fd(1)).map_or(80, |s| usize::from(s.columns()))
        } else {
            80
        }
    });
    if !explicit_deref
        && (o.dir_itself || o.format == Format::Long || o.indicator == Indicator::Classify)
    {
        o.deref = Deref::Never;
    }
    let mut ops = ops;
    if ops.is_empty() {
        ops.push(b".".to_vec());
    }
    let mut status = 0;
    let mut out = Vec::new();
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    for p in &ops {
        let lmeta = match fs::symlink_metadata(&p[..]) {
            Ok(m) => m,
            Err(e) => {
                err(
                    "ls",
                    format!("cannot access {}: {}", super::qf(p), sys::strerror(e)),
                );
                status = 2;
                continue;
            }
        };
        let follow = match o.deref {
            Deref::All | Deref::CommandLine => true,
            Deref::DirsOnly => fs::metadata(&p[..]).is_ok_and(|m| m.is_dir()),
            Deref::Never => false,
        };
        let (e, error) = entry(&o, p.clone(), p.clone(), follow);
        if lmeta.is_symlink()
            && follow
            && let Some(error) = error
        {
            if needs_details(&o) || o.deref != Deref::DirsOnly {
                err(
                    "ls",
                    format!("cannot access {}: {}", super::qf(p), sys::strerror(error)),
                );
                status = 2;
                continue;
            }
            let (e, _) = entry(&o, p.clone(), p.clone(), false);
            files.push(e);
            continue;
        }
        if e.meta.as_ref().is_some_and(Metadata::is_dir) && !o.dir_itself {
            dirs.push(e);
        } else {
            files.push(e);
        }
    }
    let mut ids = Vec::new();
    sort_entries(&o, &mut files);
    print_entries(&o, &files, &mut ids, &mut out);
    sort_entries(&o, &mut dirs);
    let headers = files.len() + dirs.len() > 1 || o.recursive || status != 0;
    let mut queue: Vec<(Vec<u8>, bool)> = dirs.into_iter().map(|e| (e.path, true)).rev().collect();
    let mut first = files.is_empty();
    while let Some((d, top)) = queue.pop() {
        if headers {
            if !first {
                out.push(b'\n');
            }
            out.extend_from_slice(&quote_name(&o, &d));
            out.extend_from_slice(b":\n");
        }
        first = false;
        let (subs, st) = list_dir(&o, &d, top, &mut ids, &mut out);
        status = status.max(st);
        if o.recursive {
            queue.extend(subs.into_iter().rev().map(|s| (s, false)));
        }
        if out.len() > 1 << 16 {
            flush(&mut out);
        }
    }
    if let Some(c) = &o.color {
        c.finish(&mut out);
    }
    if let Err(e) = sys::write_all(1, &out) {
        err("ls", format!("write error: {}", sys::strerror(e)));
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
        assert_eq!(human_unit(4096, 1000), "4.1k");
    }

    #[test]
    fn column_layout() {
        let names: Vec<Vec<u8>> = ["d", "dangling", "f", "l"]
            .iter()
            .map(|s| s.as_bytes().to_vec())
            .collect();
        let lay = |width, across| {
            let lens: Vec<usize> = names.iter().map(|n| n.len()).collect();
            let mut out = Vec::new();
            let mut emit = |i: usize, _: usize, out: &mut Vec<u8>| out.extend_from_slice(&names[i]);
            columns(&lens, width, across, 8, &mut emit, &mut out);
            out
        };
        assert_eq!(lay(80, false), b"d  dangling  f\tl\n");
        assert_eq!(lay(80, true), b"d  dangling  f\tl\n");
        assert_eq!(lay(4, false), b"d\ndangling\nf\nl\n");
    }

    #[test]
    fn dates() {
        let now = 1_800_000_000;
        let utc = Some(&b"UTC0"[..]);
        assert_eq!(date(now - 60, 0, now, utc, b"locale"), "Jan 15 07:59");
        assert_eq!(date(0, 0, now, utc, b"locale"), "Jan  1  1970");
        assert_eq!(date(now + 86400, 0, now, utc, b"locale"), "Jan 16  2027");
        assert_eq!(date(0, 0, now, utc, b"long-iso"), "1970-01-01 00:00");
    }

    #[test]
    fn version_order() {
        let mut v: Vec<&[u8]> = vec![b"a10", b"a2", b"a1.txt", b".x", b"a1"];
        v.sort_by(|a, b| filevercmp(a, b));
        assert_eq!(v, [&b".x"[..], b"a1", b"a1.txt", b"a2", b"a10"]);
    }
}
