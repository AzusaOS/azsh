//! `grep`: basic (`-G`), extended (`-E`) and fixed (`-F`) patterns with
//! `-i -v -c -n -l -L -q -s -h -H -o -w -x -m N -A/-B/-C N -r` and
//! `--include`/`--exclude`, as GNU grep. Regular expressions are
//! [`crate::regex`] (POSIX ERE with the GNU escapes); basic ones are
//! translated to it.

use super::{err, join, read_input, split_lines};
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

#[derive(Default)]
struct Opts {
    invert: bool,
    count: bool,
    number: bool,
    files_with: bool,
    files_without: bool,
    quiet: bool,
    no_messages: bool,
    with_name: Option<bool>,
    only: bool,
    word: bool,
    line: bool,
    max: Option<usize>,
    after: usize,
    before: usize,
    recursive: bool,
    include: Vec<Vec<u8>>,
    exclude: Vec<Vec<u8>>,
}

struct Matcher {
    res: Vec<Regex>,
    word: bool,
    line: bool,
}

fn is_word_byte(b: Option<&u8>) -> bool {
    b.is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80)
}

impl Matcher {
    /// The first match in `line` at or after `from`: leftmost, then
    /// longest, among the patterns.
    fn find(&self, line: &[u8], from: usize) -> Option<(usize, usize)> {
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

/// Searches one input; returns whether a line was selected.
fn search(
    o: &Opts,
    m: &Matcher,
    name: &[u8],
    data: &[u8],
    show_name: bool,
    out: &mut Vec<u8>,
) -> bool {
    let lines = split_lines(data);
    let binary = data.contains(&0);
    let mut selected = 0usize;
    let mut last_printed: Option<usize> = None;
    let mut after_left = 0usize;
    let prefix = |out: &mut Vec<u8>, n: usize, sep: u8| {
        if show_name {
            out.extend_from_slice(name);
            out.push(sep);
        }
        if o.number {
            out.extend_from_slice(format!("{}{}", n + 1, sep as char).as_bytes());
        }
    };
    for (n, line) in lines.iter().enumerate() {
        if o.max.is_some_and(|mx| selected >= mx) {
            break;
        }
        let hit = m.find(line, 0).is_some() != o.invert;
        if !hit {
            if after_left > 0 && !o.count && !o.files_with && !o.quiet && !binary {
                prefix(out, n, b'-');
                out.extend_from_slice(line);
                out.push(b'\n');
                last_printed = Some(n);
                after_left -= 1;
            }
            continue;
        }
        selected += 1;
        if o.quiet || o.files_with || o.files_without {
            if o.quiet || o.files_with {
                break;
            }
            continue;
        }
        if o.count {
            continue;
        }
        if binary {
            continue;
        }
        // Context before.
        let first_ctx = n.saturating_sub(o.before);
        let from = match last_printed {
            Some(lp) if lp + 1 >= first_ctx => lp + 1,
            _ => first_ctx,
        };
        if (o.before > 0 || o.after > 0) && last_printed.is_some_and(|lp| from > lp + 1) {
            out.extend_from_slice(b"--\n");
        }
        for (k, l) in lines.iter().enumerate().take(n).skip(from) {
            prefix(out, k, b'-');
            out.extend_from_slice(l);
            out.push(b'\n');
        }
        if o.only && !o.invert {
            let mut pos = 0;
            while let Some((s, e)) = m.find(line, pos) {
                if e > s {
                    prefix(out, n, b':');
                    out.extend_from_slice(&line[s..e]);
                    out.push(b'\n');
                }
                pos = if e > s { e } else { e + 1 };
                if pos > line.len() {
                    break;
                }
            }
        } else if !o.only {
            prefix(out, n, b':');
            out.extend_from_slice(line);
            out.push(b'\n');
        }
        last_printed = Some(n);
        after_left = o.after;
    }
    if o.count {
        if show_name {
            out.extend_from_slice(name);
            out.push(b':');
        }
        out.extend_from_slice(format!("{selected}\n").as_bytes());
    } else if (o.files_with && selected > 0) || (o.files_without && selected == 0) {
        out.extend_from_slice(name);
        out.push(b'\n');
    } else if binary && selected > 0 && !o.quiet {
        out.extend_from_slice(b"Binary file ");
        out.extend_from_slice(name);
        out.extend_from_slice(b" matches\n");
    }
    selected > 0
}

/// The files under `dir` (for `-r`), in directory order.
fn walk(dir: &[u8], files: &mut Vec<Vec<u8>>) {
    let Ok(mut d) = fs::Dir::open(dir) else {
        return;
    };
    let mut names = Vec::new();
    while let Ok(Some(e)) = d.next() {
        let n = e.name();
        if n != b"." && n != b".." {
            names.push(n.to_vec());
        }
    }
    names.sort();
    for n in names {
        let p = join(dir, &n);
        match fs::symlink_metadata(&p[..]) {
            Ok(m) if m.is_dir() => walk(&p, files),
            Ok(m) if m.is_file() => files.push(p),
            _ => {}
        }
    }
}

/// `grep [OPTION]... PATTERNS [FILE]...`
pub fn grep(argv: &[Vec<u8>]) -> i32 {
    let mut o = Opts::default();
    let mut mode = b'G';
    let mut icase = false;
    let mut patterns: Vec<Vec<u8>> = Vec::new();
    let mut have_e = false;
    let mut ops = Vec::new();
    let mut i = 1;
    let num = |v: Option<&Vec<u8>>| v.and_then(|v| super::number::<usize>(v));
    while i < argv.len() {
        let a = &argv[i];
        i += 1;
        if a == b"--" {
            ops.extend(argv[i..].iter().cloned());
            break;
        }
        if let Some(long) = a.strip_prefix(b"--") {
            let (k, v) = match long.iter().position(|&b| b == b'=') {
                Some(p) => (&long[..p], Some(long[p + 1..].to_vec())),
                None => (long, None),
            };
            match k {
                b"include" => o.include.extend(v),
                b"exclude" => o.exclude.extend(v),
                b"color" | b"colour" => {}
                b"recursive" => o.recursive = true,
                b"ignore-case" => icase = true,
                b"invert-match" => o.invert = true,
                b"count" => o.count = true,
                b"quiet" | b"silent" => o.quiet = true,
                b"line-number" => o.number = true,
                b"files-with-matches" => o.files_with = true,
                b"files-without-match" => o.files_without = true,
                b"only-matching" => o.only = true,
                b"word-regexp" => o.word = true,
                b"line-regexp" => o.line = true,
                b"no-filename" => o.with_name = Some(false),
                b"with-filename" => o.with_name = Some(true),
                b"extended-regexp" => mode = b'E',
                b"fixed-strings" => mode = b'F',
                b"basic-regexp" => mode = b'G',
                b"no-messages" => o.no_messages = true,
                b"max-count" => o.max = v.and_then(|v| super::number(&v)),
                b"regexp" => {
                    patterns.extend(v);
                    have_e = true;
                }
                _ => {
                    err(
                        "grep",
                        format!("unrecognized option '{}'", String::from_utf8_lossy(a)),
                    );
                    return 2;
                }
            }
            continue;
        }
        if a.len() < 2 || a[0] != b'-' {
            ops.push(a.clone());
            continue;
        }
        let mut j = 1;
        while j < a.len() {
            let c = a[j];
            j += 1;
            // Options with a value: the rest of the word, or the next.
            if b"efmABC".contains(&c) {
                let v = if j < a.len() {
                    let v = a[j..].to_vec();
                    j = a.len();
                    Some(v)
                } else {
                    i += 1;
                    argv.get(i - 1).cloned()
                };
                let Some(v) = v else {
                    err(
                        "grep",
                        format!("option requires an argument -- '{}'", c as char),
                    );
                    return 2;
                };
                match c {
                    b'e' => {
                        patterns.push(v);
                        have_e = true;
                    }
                    b'f' => {
                        let Some(d) = read_input("grep", &v) else {
                            return 2;
                        };
                        patterns.extend(split_lines(&d).into_iter().map(<[u8]>::to_vec));
                        have_e = true;
                    }
                    _ => {
                        let Some(n) = num(Some(&v)) else {
                            err(
                                "grep",
                                format!("invalid argument '{}'", String::from_utf8_lossy(&v)),
                            );
                            return 2;
                        };
                        match c {
                            b'm' => o.max = Some(n),
                            b'A' => o.after = n,
                            b'B' => o.before = n,
                            _ => {
                                o.after = n;
                                o.before = n;
                            }
                        }
                    }
                }
                continue;
            }
            match c {
                b'E' | b'F' | b'G' => mode = c,
                b'i' | b'y' => icase = true,
                b'v' => o.invert = true,
                b'c' => o.count = true,
                b'n' => o.number = true,
                b'l' => o.files_with = true,
                b'L' => o.files_without = true,
                b'q' => o.quiet = true,
                b's' => o.no_messages = true,
                b'h' => o.with_name = Some(false),
                b'H' => o.with_name = Some(true),
                b'o' => o.only = true,
                b'w' => o.word = true,
                b'x' => o.line = true,
                b'r' | b'R' => o.recursive = true,
                b'a' | b'I' | b'U' => {}
                _ => {
                    err("grep", format!("invalid option -- '{}'", c as char));
                    return 2;
                }
            }
        }
    }
    if !have_e {
        if ops.is_empty() {
            err("grep", "usage: grep [OPTION]... PATTERNS [FILE]...");
            return 2;
        }
        let p = ops.remove(0);
        patterns.extend(p.split(|&b| b == b'\n').map(<[u8]>::to_vec));
    }
    let mut res = Vec::new();
    for p in &patterns {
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
        res,
        word: o.word,
        line: o.line,
    };
    let mut files: Vec<Vec<u8>> = Vec::new();
    let mut status_err = false;
    if ops.is_empty() {
        if o.recursive {
            let mut found = Vec::new();
            walk(b".", &mut found);
            files.extend(
                found
                    .into_iter()
                    .map(|f| f.strip_prefix(b"./").map_or(f.clone(), <[u8]>::to_vec)),
            );
        } else {
            files.push(b"-".to_vec());
        }
    } else {
        for p in &ops {
            if o.recursive && fs::metadata(&p[..]).is_ok_and(|m| m.is_dir()) {
                walk(p, &mut files);
            } else {
                files.push(p.clone());
            }
        }
    }
    let filtered = |f: &[u8]| {
        let b = super::base(f);
        (o.include.is_empty() || o.include.iter().any(|g| crate::glob::matches(g, b)))
            && !o.exclude.iter().any(|g| crate::glob::matches(g, b))
    };
    let show_name = o.with_name.unwrap_or(files.len() > 1 || o.recursive);
    let mut any = false;
    let mut out = Vec::new();
    for f in &files {
        if o.recursive && f != b"-" && !filtered(f) {
            continue;
        }
        let data = if f == b"-" {
            let mut d = Vec::new();
            if sys::read_to_end(0, &mut d).is_err() {
                status_err = true;
                continue;
            }
            Some(d)
        } else {
            match fs::metadata(&f[..]) {
                Ok(md) if md.is_dir() => {
                    if !o.no_messages {
                        err(
                            "grep",
                            format!("{}: Is a directory", String::from_utf8_lossy(f)),
                        );
                    }
                    status_err = true;
                    None
                }
                Ok(_) => {
                    std::fs::read(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(f))
                        .ok()
                }
                Err(e) => {
                    if !o.no_messages {
                        super::fail("grep", f, e);
                    }
                    status_err = true;
                    None
                }
            }
        };
        let Some(data) = data else {
            continue;
        };
        let name: &[u8] = if f == b"-" { b"(standard input)" } else { f };
        if search(&o, &m, name, &data, show_name, &mut out) {
            any = true;
            if o.quiet {
                return 0;
            }
        }
        if out.len() > 1 << 16 {
            let _ = sys::write_all(1, &out);
            out.clear();
        }
    }
    let _ = sys::write_all(1, &out);
    if status_err && !(o.quiet && any) {
        2
    } else if any {
        0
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
