//! `grep`: basic (`-G`), extended (`-E`) and fixed (`-F`) patterns with
//! `-i -v -c -n -l -L -q -s -h -H -o -w -x -m N -A/-B/-C N -r` and
//! `--include`/`--exclude`, as GNU grep. Regular expressions are
//! [`crate::regex`] (POSIX ERE with the GNU escapes); basic ones are
//! translated to it.

use super::{err, getenv, join, split_lines, usage_hint};
use crate::regex::Regex;
use crate::sys;
use oscall::fs;

/// A basic regular expression rewritten as an extended one.
pub(super) fn bre_to_ere(p: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(p.len() + 4);
    let mut i = 0;
    // Where an expression starts: `*` is literal there, `^` an anchor.
    let mut at_start = true;
    while i < p.len() {
        let c = p[i];
        match c {
            b'\\' if i + 1 < p.len() => {
                let n = p[i + 1];
                i += 2;
                match n {
                    b'(' | b'|' => {
                        out.push(n);
                        at_start = true;
                        continue;
                    }
                    b')' | b'{' | b'}' | b'+' | b'?' => out.push(n),
                    _ => {
                        out.push(b'\\');
                        out.push(n);
                    }
                }
            }
            b'[' => {
                // Copied as is, up to its closing `]`.
                let start = i;
                i += 1;
                if p.get(i) == Some(&b'^') {
                    i += 1;
                }
                if p.get(i) == Some(&b']') {
                    i += 1;
                }
                while i < p.len() && p[i] != b']' {
                    if p[i] == b'[' && matches!(p.get(i + 1), Some(b':' | b'.' | b'=')) {
                        let close = p[i + 1];
                        i += 2;
                        while i + 1 < p.len() && !(p[i] == close && p[i + 1] == b']') {
                            i += 1;
                        }
                        i += 2;
                        continue;
                    }
                    i += 1;
                }
                i = (i + 1).min(p.len());
                out.extend_from_slice(&p[start..i]);
            }
            b'(' | b')' | b'{' | b'}' | b'|' | b'+' | b'?' => {
                out.push(b'\\');
                out.push(c);
                i += 1;
            }
            b'*' if at_start => {
                out.extend_from_slice(b"\\*");
                i += 1;
            }
            b'^' if !at_start => {
                out.extend_from_slice(b"\\^");
                i += 1;
            }
            b'$' => {
                let end = i + 1 == p.len()
                    || p[i + 1..].starts_with(b"\\)")
                    || p[i + 1..].starts_with(b"\\|");
                if end {
                    out.push(b'$');
                } else {
                    out.extend_from_slice(b"\\$");
                }
                i += 1;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
        at_start = c == b'^' && at_start;
    }
    out
}

/// How binary files are handled.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Binary {
    /// Say `binary file matches` instead of the lines.
    Report,
    /// Search them as text (`-a`).
    Text,
    /// Take them as not matching (`-I`).
    Skip,
}

struct Opts {
    invert: bool,
    count: bool,
    number: bool,
    byte_offset: bool,
    files_with: bool,
    files_without: bool,
    quiet: bool,
    no_messages: bool,
    with_name: Option<bool>,
    only: bool,
    max: Option<u64>,
    after: usize,
    before: usize,
    context: bool,
    recursive: bool,
    deref_all: bool,
    dirs: u8,
    skip_devices: bool,
    include: Vec<Vec<u8>>,
    exclude: Vec<Vec<u8>>,
    exclude_dir: Vec<Vec<u8>>,
    binary: Binary,
    eol: u8,
    null_after_name: bool,
    initial_tab: bool,
    label: Vec<u8>,
    group_sep: Option<Vec<u8>>,
    color: bool,
    line_buffered: bool,
    utf8: bool,
}

struct Matcher {
    res: Vec<Regex>,
    word: bool,
    line: bool,
    /// No pattern at all (`-f /dev/null`): nothing matches.
    none: bool,
}

fn is_word_byte(b: Option<&u8>) -> bool {
    b.is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80)
}

impl Matcher {
    /// The first match in `line` at or after `from`: leftmost, then
    /// longest, among the patterns.
    fn find(&self, line: &[u8], from: usize) -> Option<(usize, usize)> {
        if self.none {
            return None;
        }
        let mut best: Option<(usize, usize)> = None;
        for re in &self.res {
            let mut start = from;
            while start <= line.len() {
                let Some(m) = re.captures_at(line, start).and_then(|c| c[0]) else {
                    break;
                };
                let ok = if self.line {
                    m == (0, line.len())
                } else if self.word {
                    !is_word_byte(m.0.checked_sub(1).and_then(|i| line.get(i)))
                        && !is_word_byte(line.get(m.1))
                        && m.1 > m.0
                } else {
                    true
                };
                if ok {
                    if best.is_none_or(|b| m.0 < b.0 || (m.0 == b.0 && m.1 > b.1)) {
                        best = Some(m);
                    }
                    break;
                }
                if self.line {
                    break;
                }
                start = m.0 + 1;
            }
        }
        best
    }
}

/// The output, and what the listing needs across files.
struct Out {
    buf: Vec<u8>,
    /// Some context group was printed (a `--` goes before the next).
    any_group: bool,
    /// The output failed (a closed pipe): grep stops, and fails.
    error: Option<sys::Error>,
}

impl Out {
    fn flush(&mut self) {
        if !self.buf.is_empty() {
            if self.error.is_none()
                && let Err(e) = sys::write_all(1, &self.buf)
            {
                self.error = Some(e);
            }
            self.buf.clear();
        }
    }
}

/// `text` in an SGR color for `--color`.
fn paint(o: &Opts, out: &mut Vec<u8>, sgr: &str, text: &[u8]) {
    if o.color && !sgr.is_empty() {
        out.extend_from_slice(format!("\x1b[{sgr}m\x1b[K").as_bytes());
        out.extend_from_slice(text);
        out.extend_from_slice(b"\x1b[m\x1b[K");
    } else {
        out.extend_from_slice(text);
    }
}

/// The `name:12:340:` in front of a line (`sep` `:` or `-`).
fn prefix(o: &Opts, out: &mut Vec<u8>, name: Option<&[u8]>, line: u64, offset: u64, sep: u8) {
    if let Some(n) = name {
        paint(o, out, "35", n);
        if o.null_after_name {
            out.push(0);
        } else {
            paint(o, out, "36", &[sep]);
        }
    }
    if o.number {
        let t = if o.initial_tab {
            format!("{line:>4}")
        } else {
            line.to_string()
        };
        paint(o, out, "32", t.as_bytes());
        paint(o, out, "36", &[sep]);
    }
    if o.byte_offset {
        let t = if o.initial_tab {
            format!("{offset:>9}")
        } else {
            offset.to_string()
        };
        paint(o, out, "32", t.as_bytes());
        paint(o, out, "36", &[sep]);
    }
    if o.initial_tab && (name.is_some() || o.number || o.byte_offset) {
        out.push(b'\t');
    }
}

/// Reads records (lines) of a descriptor as they come.
struct Lines {
    fd: i32,
    buf: Vec<u8>,
    start: usize,
    eof: bool,
    /// Bytes read so far (the first block decides whether it is binary).
    first_block: Option<bool>,
    error: Option<sys::Error>,
}

impl Lines {
    fn next(&mut self, eol: u8) -> Option<(Vec<u8>, bool)> {
        loop {
            if let Some(i) = self.buf[self.start..].iter().position(|&b| b == eol) {
                let r = self.buf[self.start..self.start + i].to_vec();
                self.start += i + 1;
                return Some((r, true));
            }
            if self.eof {
                if self.start < self.buf.len() {
                    let r = self.buf[self.start..].to_vec();
                    self.start = self.buf.len();
                    return Some((r, false));
                }
                return None;
            }
            if self.start > 0 {
                self.buf.drain(..self.start);
                self.start = 0;
            }
            let old = self.buf.len();
            self.buf.resize(old + 96 * 1024, 0);
            match sys::read(self.fd, &mut self.buf[old..]) {
                Ok(n) => {
                    self.buf.truncate(old + n);
                    if n == 0 {
                        self.eof = true;
                    }
                    if self.first_block.is_none() {
                        self.first_block = Some(self.buf.contains(&0));
                    }
                }
                Err(e) => {
                    self.buf.truncate(old);
                    self.error = Some(e);
                    self.eof = true;
                }
            }
        }
    }
}

/// What searching a file gave.
struct Found {
    selected: u64,
    /// `grep -q` found a line: stop everything.
    stop: bool,
}

/// Searches the input on `fd`, named `name` (shown when `show`).
fn search(
    o: &Opts,
    m: &Matcher,
    fd: i32,
    name: &[u8],
    show: bool,
    out: &mut Out,
) -> Result<Found, sys::Error> {
    let shown_name = show.then_some(name);
    let mut lines = Lines {
        fd,
        buf: Vec::new(),
        start: 0,
        eof: false,
        first_block: None,
        error: None,
    };
    let listing = !(o.count || o.files_with || o.files_without || o.quiet);
    let mut selected: u64 = 0;
    let mut line_no: u64 = 0;
    let mut offset: u64 = 0;
    let mut before: std::collections::VecDeque<(Vec<u8>, u64, u64)> =
        std::collections::VecDeque::new();
    let mut after_left = 0usize;
    let mut last_printed: Option<u64> = None;
    let mut binary = false;
    let eol_out = o.eol;
    while let Some((line, _had_eol)) = lines.next(o.eol) {
        line_no += 1;
        let this_offset = offset;
        offset += line.len() as u64 + 1;
        if !binary && o.binary != Binary::Text && o.eol != 0 && lines.first_block == Some(true) {
            binary = true;
            if o.binary == Binary::Skip {
                return Ok(Found {
                    selected: 0,
                    stop: false,
                });
            }
        }
        let done = o.max.is_some_and(|mx| selected >= mx);
        if done && (after_left == 0 || !listing) {
            // Only the context after the last selected line was left.
            break;
        }
        let selecting = !done && m.find(&line, 0).is_some() != o.invert;
        if !selecting {
            if after_left > 0 && listing && !binary {
                prefix(o, &mut out.buf, shown_name, line_no, this_offset, b'-');
                out.buf.extend_from_slice(&line);
                out.buf.push(eol_out);
                last_printed = Some(line_no);
                after_left -= 1;
            } else if o.before > 0 {
                before.push_back((line, line_no, this_offset));
                if before.len() > o.before {
                    before.pop_front();
                }
            }
            continue;
        }
        selected += 1;
        if o.quiet {
            return Ok(Found {
                selected,
                stop: true,
            });
        }
        if o.files_with || o.files_without {
            break;
        }
        if !listing {
            continue;
        }
        if binary || (o.utf8 && o.binary == Binary::Report && std::str::from_utf8(&line).is_err()) {
            out.flush();
            err(
                "grep",
                format!("{}: binary file matches", String::from_utf8_lossy(name)),
            );
            return Ok(Found {
                selected,
                stop: false,
            });
        }
        // The context before, and the separator.
        if o.context {
            let first = before.front().map_or(line_no, |b| b.1);
            let adjacent = last_printed.is_some_and(|lp| lp + 1 >= first);
            if out.any_group
                && !adjacent
                && let Some(sep) = &o.group_sep
            {
                paint(o, &mut out.buf, "36", sep);
                out.buf.push(b'\n');
            }
            out.any_group = true;
        }
        for (l, n, off) in before.drain(..) {
            prefix(o, &mut out.buf, shown_name, n, off, b'-');
            out.buf.extend_from_slice(&l);
            out.buf.push(eol_out);
        }
        if o.only {
            if !o.invert {
                let mut pos = 0;
                while let Some((s, e)) = m.find(&line, pos) {
                    if e > s {
                        prefix(
                            o,
                            &mut out.buf,
                            shown_name,
                            line_no,
                            this_offset + s as u64,
                            b':',
                        );
                        paint(o, &mut out.buf, "01;31", &line[s..e]);
                        out.buf.push(eol_out);
                    }
                    pos = if e > s { e } else { e + 1 };
                    if pos > line.len() {
                        break;
                    }
                }
            }
        } else {
            prefix(o, &mut out.buf, shown_name, line_no, this_offset, b':');
            if o.color && !o.invert {
                let mut pos = 0;
                let mut last = 0;
                while let Some((s, e)) = m.find(&line, pos) {
                    if e > s {
                        out.buf.extend_from_slice(&line[last..s]);
                        paint(o, &mut out.buf, "01;31", &line[s..e]);
                        last = e;
                    }
                    pos = if e > s { e } else { e + 1 };
                    if pos > line.len() {
                        break;
                    }
                }
                out.buf.extend_from_slice(&line[last..]);
            } else {
                out.buf.extend_from_slice(&line);
            }
            out.buf.push(eol_out);
        }
        last_printed = Some(line_no);
        after_left = o.after;
        if o.line_buffered || out.buf.len() > 1 << 16 {
            out.flush();
            if out.error.is_some() {
                return Ok(Found {
                    selected,
                    stop: true,
                });
            }
        }
    }
    if let Some(e) = lines.error {
        return Err(e);
    }
    if o.count {
        if let Some(n) = shown_name {
            paint(o, &mut out.buf, "35", n);
            if o.null_after_name {
                out.buf.push(0);
            } else {
                paint(o, &mut out.buf, "36", b":");
            }
        }
        out.buf
            .extend_from_slice(format!("{selected}\n").as_bytes());
    }
    if (o.files_with && selected > 0) || (o.files_without && selected == 0) {
        paint(o, &mut out.buf, "35", name);
        out.buf.push(if o.null_after_name { 0 } else { b'\n' });
    }
    Ok(Found {
        selected,
        stop: false,
    })
}

/// Whether `name` (a file name, or a path given on the command line,
/// matched by any of its suffixes after a `/`) matches one of `globs`.
fn glob_any(globs: &[Vec<u8>], name: &[u8], whole: bool) -> bool {
    globs.iter().any(|g| {
        if crate::glob::matches(g, super::base(name)) {
            return true;
        }
        if whole {
            if crate::glob::matches(g, name) {
                return true;
            }
            name.iter()
                .enumerate()
                .filter(|(_, c)| **c == b'/')
                .any(|(i, _)| crate::glob::matches(g, &name[i + 1..]))
        } else {
            false
        }
    })
}

/// The state of a grep run.
struct Run<'a> {
    o: &'a Opts,
    m: &'a Matcher,
    out: Out,
    show: bool,
    any: bool,
    error: bool,
    stop: bool,
}

impl Run<'_> {
    fn complain(&mut self, msg: String) {
        self.error = true;
        if !self.o.no_messages {
            self.out.flush();
            err("grep", msg);
        }
    }

    /// Searches file `path` (shown as `shown`); `top`: given on the
    /// command line.
    fn file(&mut self, path: &[u8], top: bool) {
        if self.stop {
            return;
        }
        let o = self.o;
        if path == b"-" && top {
            let label = if o.label.is_empty() {
                b"(standard input)".to_vec()
            } else {
                o.label.clone()
            };
            self.read(0, &label);
            return;
        }
        let meta = if top || o.deref_all {
            fs::metadata(path)
        } else {
            fs::symlink_metadata(path)
        };
        let meta = match meta {
            Ok(m) => m,
            Err(e) => {
                if top || !fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink()) {
                    self.complain(format!(
                        "{}: {}",
                        String::from_utf8_lossy(path),
                        sys::strerror(e)
                    ));
                }
                return;
            }
        };
        if meta.is_symlink() {
            // Links met while recursing with -r are skipped.
            return;
        }
        if meta.is_dir() {
            if o.recursive || o.dirs == b'r' {
                if !top && glob_any(&o.exclude_dir, path, false) {
                    return;
                }
                if top && path != b"." && glob_any(&o.exclude_dir, path, true) {
                    return;
                }
                self.dir(path);
                return;
            }
            if o.dirs == b's' {
                return;
            }
            self.complain(format!("{}: Is a directory", String::from_utf8_lossy(path)));
            return;
        }
        let special = !meta.is_file();
        if special && (o.skip_devices || (!top && o.recursive)) {
            let ft = meta.file_type();
            if !matches!(ft, fs::FileType::Fifo) || !top {
                return;
            }
        }
        let suffix_ok = if top {
            (o.include.is_empty() || glob_any(&o.include, path, true))
                && !glob_any(&o.exclude, path, true)
        } else {
            (o.include.is_empty() || glob_any(&o.include, path, false))
                && !glob_any(&o.exclude, path, false)
        };
        if !suffix_ok {
            return;
        }
        match sys::open(path, sys::OpenMode::Read) {
            Ok(fd) => {
                self.read(fd, path);
                sys::close(fd);
            }
            Err(e) => self.complain(format!(
                "{}: {}",
                String::from_utf8_lossy(path),
                sys::strerror(e)
            )),
        }
    }

    fn read(&mut self, fd: i32, name: &[u8]) {
        match search(self.o, self.m, fd, name, self.show, &mut self.out) {
            Ok(f) => {
                if f.selected > 0 {
                    self.any = true;
                }
                if f.stop {
                    self.stop = true;
                }
            }
            Err(e) => {
                let msg = format!("{}: {}", String::from_utf8_lossy(name), sys::strerror(e));
                self.complain(msg);
            }
        }
    }

    /// Searches what is under directory `dir`, in directory order.
    fn dir(&mut self, dir: &[u8]) {
        let mut names = Vec::new();
        match fs::Dir::open(dir) {
            Ok(mut d) => {
                while let Ok(Some(e)) = d.next() {
                    let n = e.name();
                    if n != b"." && n != b".." {
                        names.push(n.to_vec());
                    }
                }
            }
            Err(e) => {
                self.complain(format!(
                    "{}: {}",
                    String::from_utf8_lossy(dir),
                    sys::strerror(e)
                ));
                return;
            }
        }
        for n in names {
            if self.stop {
                return;
            }
            // `grep -r foo` with no file: names without `./`.
            let p = if dir == b"." && self.o.recursive_implicit() {
                n
            } else {
                join(dir, &n)
            };
            self.file(&p, false);
        }
    }
}

impl Opts {
    fn recursive_implicit(&self) -> bool {
        self.dirs == b'.'
    }
}

/// `grep [OPTION]... PATTERNS [FILE]...`
pub fn grep(argv: &[Vec<u8>]) -> i32 {
    use super::HasArg::{No, Optional, Yes};
    const LONG: &[super::LongOpt] = &[
        ("extended-regexp", b'E', No),
        ("fixed-strings", b'F', No),
        ("basic-regexp", b'G', No),
        ("perl-regexp", b'P', No),
        ("regexp", b'e', Yes),
        ("file", b'f', Yes),
        ("ignore-case", b'i', No),
        ("no-ignore-case", 0x80, No),
        ("word-regexp", b'w', No),
        ("line-regexp", b'x', No),
        ("null-data", b'z', No),
        ("no-messages", b's', No),
        ("invert-match", b'v', No),
        ("version", b'V', No),
        ("help", 0x81, No),
        ("max-count", b'm', Yes),
        ("byte-offset", b'b', No),
        ("line-number", b'n', No),
        ("no-line-number", 0x82, No),
        ("line-buffered", 0x83, No),
        ("with-filename", b'H', No),
        ("no-filename", b'h', No),
        ("label", 0x84, Yes),
        ("only-matching", b'o', No),
        ("quiet", b'q', No),
        ("silent", b'q', No),
        ("binary-files", 0x85, Yes),
        ("text", b'a', No),
        ("directories", b'd', Yes),
        ("devices", b'D', Yes),
        ("recursive", b'r', No),
        ("dereference-recursive", b'R', No),
        ("include", 0x86, Yes),
        ("exclude", 0x87, Yes),
        ("exclude-from", 0x88, Yes),
        ("exclude-dir", 0x89, Yes),
        ("files-without-match", b'L', No),
        ("files-with-matches", b'l', No),
        ("count", b'c', No),
        ("initial-tab", b'T', No),
        ("null", b'Z', No),
        ("before-context", b'B', Yes),
        ("after-context", b'A', Yes),
        ("context", b'C', Yes),
        ("group-separator", 0x8a, Yes),
        ("no-group-separator", 0x8b, No),
        ("color", 0x8c, Optional),
        ("colour", 0x8c, Optional),
        ("binary", b'U', No),
    ];
    // `-5` is `-C 5`.
    let mut args: Vec<Vec<u8>> = Vec::with_capacity(argv.len());
    for (k, a) in argv.iter().enumerate() {
        if k > 0
            && a.len() > 1
            && a[0] == b'-'
            && a[1..].iter().all(u8::is_ascii_digit)
            && !args.last().is_some_and(|p: &Vec<u8>| p == b"--")
        {
            args.push(b"-C".to_vec());
            args.push(a[1..].to_vec());
        } else {
            args.push(a.clone());
        }
    }
    let Some((opts, mut ops)) = super::getopt(
        "grep",
        &args,
        "EFGPe:f:iywxzsvVm:bnHhoqaId:D:rRLlcTZB:A:C:U",
        LONG,
        false,
    ) else {
        return 2;
    };
    let mut o = Opts {
        invert: false,
        count: false,
        number: false,
        byte_offset: false,
        files_with: false,
        files_without: false,
        quiet: false,
        no_messages: false,
        with_name: None,
        only: false,
        max: None,
        after: 0,
        before: 0,
        context: false,
        recursive: false,
        deref_all: false,
        dirs: b'a',
        skip_devices: false,
        include: Vec::new(),
        exclude: Vec::new(),
        exclude_dir: Vec::new(),
        binary: Binary::Report,
        eol: b'\n',
        null_after_name: false,
        initial_tab: false,
        label: Vec::new(),
        group_sep: Some(b"--".to_vec()),
        color: false,
        line_buffered: false,
        utf8: super::utf8_locale(),
    };
    let mut mode = b'G';
    let mut icase = false;
    let (mut word, mut whole_line) = (false, false);
    let mut patterns: Vec<Vec<u8>> = Vec::new();
    let mut have_e = false;
    let (mut after, mut before): (Option<usize>, Option<usize>) = (None, None);
    let mut context: Option<usize> = None;
    let bad_context = |v: &[u8]| {
        err(
            "grep",
            format!(
                "{}: invalid context length argument",
                String::from_utf8_lossy(v)
            ),
        );
        2
    };
    for (c, v) in &opts {
        let v = v.clone().unwrap_or_default();
        match c {
            b'E' | b'F' | b'G' => mode = *c,
            b'P' => mode = b'P',
            b'e' => {
                patterns.extend(v.split(|&b| b == b'\n').map(<[u8]>::to_vec));
                have_e = true;
            }
            b'f' => {
                let data = if v == b"-" {
                    let mut d = Vec::new();
                    let _ = sys::read_to_end(0, &mut d);
                    d
                } else {
                    match std::fs::read(
                        <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(&v),
                    ) {
                        Ok(d) => d,
                        Err(e) => {
                            let e = sys::Error::from_raw_os_error(e.raw_os_error().unwrap_or(0));
                            err(
                                "grep",
                                format!("{}: {}", String::from_utf8_lossy(&v), sys::strerror(e)),
                            );
                            return 2;
                        }
                    }
                };
                patterns.extend(split_lines(&data).into_iter().map(<[u8]>::to_vec));
                have_e = true;
            }
            b'i' | b'y' => icase = true,
            0x80 => icase = false,
            b'w' => word = true,
            b'x' => whole_line = true,
            b'z' => o.eol = 0,
            b's' => o.no_messages = true,
            b'v' => o.invert = true,
            b'V' => return super::version("grep"),
            0x81 => return super::help("grep", "[OPTION]... PATTERNS [FILE]..."),
            b'm' => match std::str::from_utf8(&v)
                .ok()
                .and_then(|s| s.parse::<i64>().ok())
            {
                Some(n) => o.max = (n >= 0).then_some(n as u64),
                None => {
                    err("grep", "invalid max count");
                    return 2;
                }
            },
            b'b' => o.byte_offset = true,
            b'n' => o.number = true,
            0x82 => o.number = false,
            0x83 => o.line_buffered = true,
            b'H' => o.with_name = Some(true),
            b'h' => o.with_name = Some(false),
            0x84 => o.label = v,
            b'o' => o.only = true,
            b'q' => o.quiet = true,
            0x85 => {
                o.binary = match v.as_slice() {
                    b"binary" => Binary::Report,
                    b"text" => Binary::Text,
                    b"without-match" => Binary::Skip,
                    _ => {
                        err("grep", "unknown binary-files type");
                        return 2;
                    }
                }
            }
            b'a' => o.binary = Binary::Text,
            b'I' => o.binary = Binary::Skip,
            b'd' => {
                o.dirs = match v.as_slice() {
                    b"read" => b'a',
                    b"skip" => b's',
                    b"recurse" => b'r',
                    _ => {
                        err(
                            "grep",
                            format!(
                                "invalid argument {} for {}",
                                super::quote(&v),
                                super::quote(b"--directories")
                            ),
                        );
                        let valid = format!(
                            "Valid arguments are:\n  - {}\n  - {}\n  - {}\n",
                            super::quote(b"read"),
                            super::quote(b"recurse"),
                            super::quote(b"skip")
                        );
                        let _ = sys::write_all(2, valid.as_bytes());
                        usage_hint("grep");
                        return 2;
                    }
                };
                if o.dirs == b'r' {
                    o.recursive = true;
                }
            }
            b'D' => match v.as_slice() {
                b"read" => o.skip_devices = false,
                b"skip" => o.skip_devices = true,
                _ => {
                    err("grep", "unknown devices method");
                    return 2;
                }
            },
            b'r' => o.recursive = true,
            b'R' => {
                o.recursive = true;
                o.deref_all = true;
            }
            0x86 => o.include.push(v),
            0x87 => o.exclude.push(v),
            0x88 => match std::fs::read(
                <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(&v),
            ) {
                Ok(d) => o
                    .exclude
                    .extend(split_lines(&d).into_iter().map(<[u8]>::to_vec)),
                Err(e) => {
                    let e = sys::Error::from_raw_os_error(e.raw_os_error().unwrap_or(0));
                    err(
                        "grep",
                        format!("{}: {}", String::from_utf8_lossy(&v), sys::strerror(e)),
                    );
                    return 2;
                }
            },
            0x89 => o.exclude_dir.push(v),
            b'L' => {
                o.files_without = true;
                o.files_with = false;
            }
            b'l' => {
                o.files_with = true;
                o.files_without = false;
            }
            b'c' => o.count = true,
            b'T' => o.initial_tab = true,
            b'Z' => o.null_after_name = true,
            b'A' | b'B' | b'C' => {
                let Some(n) = super::number::<usize>(&v) else {
                    return bad_context(&v);
                };
                match c {
                    b'A' => after = Some(n),
                    b'B' => before = Some(n),
                    _ => context = Some(n),
                }
            }
            0x8a => o.group_sep = Some(v),
            0x8b => o.group_sep = None,
            0x8c => {
                o.color = match v.as_slice() {
                    b"" | b"always" | b"yes" | b"force" => true,
                    b"never" | b"no" | b"none" => false,
                    b"auto" | b"tty" | b"if-tty" => {
                        sys::isatty(1) && getenv(b"TERM").is_some_and(|t| t != b"dumb")
                    }
                    _ => {
                        err(
                            "grep",
                            format!(
                                "invalid argument {} for {}",
                                super::quote(&v),
                                super::quote(b"--color")
                            ),
                        );
                        return 2;
                    }
                };
            }
            _ => {}
        }
    }
    o.after = after.or(context).unwrap_or(0);
    o.before = before.or(context).unwrap_or(0);
    o.context = after.is_some() || before.is_some() || context.is_some();
    if !have_e {
        if ops.is_empty() {
            let _ = sys::write_all(2, b"Usage: grep [OPTION]... PATTERNS [FILE]...\n");
            usage_hint("grep");
            return 2;
        }
        let p = ops.remove(0);
        patterns.extend(p.split(|&b| b == b'\n').map(<[u8]>::to_vec));
    }
    let mut res = Vec::new();
    for p in &patterns {
        if mode == b'P' {
            if let Err(e) = Regex::new_perl(p, icase) {
                err("grep", e);
                return 2;
            }
            // As GNU grep: -x and -w become part of the pattern.
            let mut q = Vec::new();
            q.extend_from_slice(if whole_line {
                b"^(?:"
            } else if word {
                b"(?<!\\w)(?:"
            } else {
                b"(?:"
            });
            q.extend_from_slice(p);
            q.extend_from_slice(if whole_line {
                b")$"
            } else if word {
                b")(?!\\w)"
            } else {
                b")"
            });
            match Regex::new_perl(&q, icase) {
                Ok(r) => res.push(r),
                Err(e) => {
                    err("grep", e);
                    return 2;
                }
            }
            continue;
        }
        let ere = match mode {
            b'F' => {
                let mut e = Vec::new();
                crate::regex::escape(p, &mut e);
                e
            }
            b'E' => p.clone(),
            _ => bre_to_ere(p),
        };
        match Regex::new(&ere, icase) {
            Ok(r) => res.push(r),
            Err(e) => {
                err("grep", e);
                return 2;
            }
        }
    }
    let m = Matcher {
        none: patterns.is_empty(),
        res,
        word: word && mode != b'P',
        line: whole_line && mode != b'P',
    };
    if ops.is_empty() {
        if o.recursive {
            ops.push(b".".to_vec());
            if o.dirs != b'r' {
                o.dirs = b'.';
            }
        } else {
            ops.push(b"-".to_vec());
        }
    }
    let show = o.with_name.unwrap_or(
        ops.len() > 1
            || o.recursive
                && !(ops.len() == 1 && fs::metadata(&ops[0][..]).is_ok_and(|m| m.is_file())),
    );
    let mut run = Run {
        o: &o,
        m: &m,
        out: Out {
            buf: Vec::new(),
            any_group: false,
            error: None,
        },
        show,
        any: false,
        error: false,
        stop: false,
    };
    for p in &ops {
        run.file(p, true);
        if run.stop {
            break;
        }
    }
    run.out.flush();
    if let Some(e) = run.out.error {
        err("grep", format!("write error: {}", sys::strerror(e)));
        return 2;
    }
    if run.any && (o.quiet || !run.error) {
        0
    } else if run.error {
        2
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_to_extended() {
        assert_eq!(bre_to_ere(b"a\\(b\\)\\{2\\}"), b"a(b){2}");
        assert_eq!(bre_to_ere(b"a(b)+?|c"), b"a\\(b\\)\\+\\?\\|c");
        assert_eq!(bre_to_ere(b"*a*"), b"\\*a*");
        assert_eq!(bre_to_ere(b"^a^b$c$"), b"^a\\^b\\$c$");
        assert_eq!(bre_to_ere(b"[(]\\|x"), b"[(]|x");
        assert_eq!(bre_to_ere(b"\\(*a\\)"), b"(\\*a)");
    }
}
