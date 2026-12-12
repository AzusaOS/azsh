//! Applets that walk files or build commands: find, xargs.

use super::{environ, err, join, number, spawn};
use crate::sys;
use oscall::fs::unix::MetadataExt;
use oscall::fs::{self, FileType, Metadata};

// ---- find -------------------------------------------------------------------------

/// A `find` expression.
enum Expr {
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Name(Vec<u8>, bool),
    Path(Vec<u8>, bool),
    Type(u8),
    Newer(i64, u32),
    Empty,
    /// `-size`: comparison (-1, 0, 1), count, unit in bytes.
    Size(i8, u64, u64),
    /// `-mtime`/`-mmin`: comparison, count, unit in seconds.
    Mtime(i8, i64, i64),
    /// `-perm`: kind (b'=', b'-', b'/'), mode.
    Perm(u8, u32),
    Print(bool),
    Prune,
    Delete,
    Quit,
    Exec(Vec<Vec<u8>>, bool),
    Const(bool),
}

/// An `-exec ... {} +` command and the paths gathered for it.
type Batch = (Vec<Vec<u8>>, Vec<Vec<u8>>);

struct Find {
    max_depth: usize,
    min_depth: usize,
    follow: bool,
    depth_first: bool,
    now: i64,
    status: i32,
    quit: bool,
    /// `-exec ... {} +`: the paths gathered for each such command.
    batches: Vec<Batch>,
}

/// `[+-]N` as a comparison and a number.
fn cmp_num(s: &[u8]) -> Option<(i8, &[u8])> {
    Some(match s.first()? {
        b'+' => (1, &s[1..]),
        b'-' => (-1, &s[1..]),
        _ => (0, s),
    })
}

struct Parser<'a> {
    args: &'a [Vec<u8>],
    pos: usize,
    has_action: bool,
    f: &'a mut Find,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&[u8]> {
        self.args.get(self.pos).map(Vec::as_slice)
    }

    fn arg(&mut self, opt: &[u8]) -> Result<Vec<u8>, String> {
        self.pos += 1;
        self.args
            .get(self.pos - 1)
            .cloned()
            .ok_or_else(|| format!("missing argument to '{}'", String::from_utf8_lossy(opt)))
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut l = self.and()?;
        while matches!(self.peek(), Some(b"-o" | b"-or")) {
            self.pos += 1;
            let r = self.and()?;
            l = Expr::Or(Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut l = self.not()?;
        loop {
            match self.peek() {
                None | Some(b"-o" | b"-or" | b")") => return Ok(l),
                Some(b"-a" | b"-and") => self.pos += 1,
                _ => {}
            }
            let r = self.not()?;
            l = Expr::And(Box::new(l), Box::new(r));
        }
    }

    fn not(&mut self) -> Result<Expr, String> {
        if matches!(self.peek(), Some(b"!" | b"-not")) {
            self.pos += 1;
            return Ok(Expr::Not(Box::new(self.not()?)));
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Expr, String> {
        let Some(a) = self.peek().map(<[u8]>::to_vec) else {
            return Err("expected an expression".into());
        };
        self.pos += 1;
        let bad = |v: &[u8]| format!("invalid argument '{}'", String::from_utf8_lossy(v));
        Ok(match a.as_slice() {
            b"(" => {
                let e = self.or()?;
                if self.peek() != Some(b")") {
                    return Err("invalid expression; I was expecting to find a ')'".into());
                }
                self.pos += 1;
                e
            }
            b"-name" | b"-iname" => Expr::Name(self.arg(&a)?, a == b"-iname"),
            b"-path" | b"-ipath" | b"-wholename" => Expr::Path(self.arg(&a)?, a == b"-ipath"),
            b"-type" => {
                let t = self.arg(&a)?;
                if t.len() != 1 || !b"fdlbcps".contains(&t[0]) {
                    return Err(format!(
                        "Unknown argument to -type: {}",
                        String::from_utf8_lossy(&t)
                    ));
                }
                Expr::Type(t[0])
            }
            b"-maxdepth" | b"-mindepth" => {
                let v = self.arg(&a)?;
                let n = number::<usize>(&v).ok_or_else(|| bad(&v))?;
                if a == b"-maxdepth" {
                    self.f.max_depth = n;
                } else {
                    self.f.min_depth = n;
                }
                Expr::Const(true)
            }
            b"-depth" => {
                self.f.depth_first = true;
                Expr::Const(true)
            }
            b"-newer" => {
                let v = self.arg(&a)?;
                let m = fs::metadata(&v[..]).map_err(|e| {
                    format!("'{}': {}", String::from_utf8_lossy(&v), sys::strerror(e))
                })?;
                Expr::Newer(m.modified().secs, m.modified().nanos)
            }
            b"-empty" => Expr::Empty,
            b"-size" => {
                let v = self.arg(&a)?;
                let (c, rest) = cmp_num(&v).ok_or_else(|| bad(&v))?;
                let (digits, unit) = match rest.last() {
                    Some(b'c') => (&rest[..rest.len() - 1], 1),
                    Some(b'w') => (&rest[..rest.len() - 1], 2),
                    Some(b'k') => (&rest[..rest.len() - 1], 1024),
                    Some(b'M') => (&rest[..rest.len() - 1], 1 << 20),
                    Some(b'G') => (&rest[..rest.len() - 1], 1 << 30),
                    Some(b'b') => (&rest[..rest.len() - 1], 512),
                    _ => (rest, 512),
                };
                Expr::Size(c, number(digits).ok_or_else(|| bad(&v))?, unit)
            }
            b"-mtime" | b"-mmin" => {
                let v = self.arg(&a)?;
                let (c, rest) = cmp_num(&v).ok_or_else(|| bad(&v))?;
                let unit = if a == b"-mtime" { 86400 } else { 60 };
                Expr::Mtime(c, number(rest).ok_or_else(|| bad(&v))?, unit)
            }
            b"-perm" => {
                let v = self.arg(&a)?;
                let (kind, spec) = match v.first() {
                    Some(b'-') => (b'-', &v[1..]),
                    Some(b'/') => (b'/', &v[1..]),
                    _ => (b'=', &v[..]),
                };
                let mode = super::fs::apply_mode(spec, 0, false).ok_or_else(|| bad(&v))?;
                Expr::Perm(kind, mode)
            }
            b"-print" | b"-print0" => {
                self.has_action = true;
                Expr::Print(a == b"-print0")
            }
            b"-prune" => Expr::Prune,
            b"-delete" => {
                self.has_action = true;
                self.f.depth_first = true;
                Expr::Delete
            }
            b"-quit" => Expr::Quit,
            b"-true" => Expr::Const(true),
            b"-false" => Expr::Const(false),
            b"-exec" | b"-ok" => {
                self.has_action = true;
                let mut cmd = Vec::new();
                loop {
                    let Some(w) = self.peek().map(<[u8]>::to_vec) else {
                        return Err("missing argument to '-exec'".into());
                    };
                    self.pos += 1;
                    if w == b";" {
                        break Expr::Exec(cmd, false);
                    }
                    if w == b"+" && cmd.last().is_some_and(|l| l == b"{}") {
                        cmd.pop();
                        self.f.batches.push((cmd.clone(), Vec::new()));
                        break Expr::Exec(cmd, true);
                    }
                    cmd.push(w);
                }
            }
            b"-follow" => {
                self.f.follow = true;
                Expr::Const(true)
            }
            _ => {
                return Err(format!(
                    "unknown predicate `{}'",
                    String::from_utf8_lossy(&a)
                ));
            }
        })
    }
}

impl Find {
    /// Evaluates `e` on `path`; sets `prune` when `-prune` matched.
    fn eval(&mut self, e: &Expr, path: &[u8], m: &Metadata, prune: &mut bool) -> bool {
        match e {
            Expr::And(a, b) => self.eval(a, path, m, prune) && self.eval(b, path, m, prune),
            Expr::Or(a, b) => self.eval(a, path, m, prune) || self.eval(b, path, m, prune),
            Expr::Not(a) => !self.eval(a, path, m, prune),
            Expr::Name(p, icase) => {
                let name = super::base(path);
                crate::glob::matches_with(
                    p,
                    name,
                    crate::glob::MatchOpts {
                        nocase: *icase,
                        ..Default::default()
                    },
                )
            }
            Expr::Path(p, icase) => crate::glob::matches_with(
                p,
                path,
                crate::glob::MatchOpts {
                    nocase: *icase,
                    ..Default::default()
                },
            ),
            Expr::Type(t) => {
                let ft = m.file_type();
                matches!(
                    (t, ft),
                    (b'f', FileType::File)
                        | (b'd', FileType::Directory)
                        | (b'l', FileType::Symlink)
                        | (b'b', FileType::BlockDevice)
                        | (b'c', FileType::CharDevice)
                        | (b'p', FileType::Fifo)
                        | (b's', FileType::Socket)
                )
            }
            Expr::Newer(s, n) => {
                let t = m.modified();
                (t.secs, t.nanos) > (*s, *n)
            }
            Expr::Empty => match m.file_type() {
                FileType::File => m.len() == 0,
                FileType::Directory => fs::Dir::open(path).is_ok_and(|mut d| {
                    let mut empty = true;
                    while let Ok(Some(e)) = d.next() {
                        if e.name() != b"." && e.name() != b".." {
                            empty = false;
                            break;
                        }
                    }
                    empty
                }),
                _ => false,
            },
            Expr::Size(c, n, unit) => {
                let v = m.len().div_ceil(*unit);
                match c {
                    1 => v > *n,
                    -1 => v < *n,
                    _ => v == *n,
                }
            }
            Expr::Mtime(c, n, unit) => {
                let age = (self.now - m.modified().secs).div_euclid(*unit);
                match c {
                    1 => age > *n,
                    -1 => age < *n,
                    _ => age == *n,
                }
            }
            Expr::Perm(kind, mode) => {
                let p = m.raw_mode() & 0o7777;
                match kind {
                    b'-' => p & mode == *mode,
                    b'/' => *mode == 0 || p & mode != 0,
                    _ => p == *mode,
                }
            }
            Expr::Print(nul) => {
                let mut l = path.to_vec();
                l.push(if *nul { 0 } else { b'\n' });
                let _ = sys::write_all(1, &l);
                true
            }
            Expr::Prune => {
                *prune = true;
                true
            }
            Expr::Delete => {
                let r = if m.is_dir() {
                    fs::remove_dir(path)
                } else {
                    fs::remove_file(path)
                };
                match r {
                    Ok(()) => true,
                    Err(e) => {
                        err(
                            "find",
                            format!(
                                "cannot delete '{}': {}",
                                String::from_utf8_lossy(path),
                                sys::strerror(e)
                            ),
                        );
                        self.status = 1;
                        false
                    }
                }
            }
            Expr::Quit => {
                self.quit = true;
                true
            }
            Expr::Exec(cmd, batch) => {
                if *batch {
                    if let Some(b) = self.batches.iter_mut().find(|b| &b.0 == cmd) {
                        b.1.push(path.to_vec());
                    }
                    return true;
                }
                let argv: Vec<Vec<u8>> = cmd.iter().map(|w| replace_braces(w, path)).collect();
                spawn("find", &argv, &environ()) == 0
            }
            Expr::Const(v) => *v,
        }
    }

    fn walk(&mut self, e: &Expr, path: &[u8], depth: usize) {
        if self.quit {
            return;
        }
        let m = if self.follow {
            fs::metadata(path).or_else(|_| fs::symlink_metadata(path))
        } else {
            fs::symlink_metadata(path)
        };
        let m = match m {
            Ok(m) => m,
            Err(err_) => {
                err(
                    "find",
                    format!(
                        "'{}': {}",
                        String::from_utf8_lossy(path),
                        sys::strerror(err_)
                    ),
                );
                self.status = 1;
                return;
            }
        };
        let mut prune = false;
        let here = depth >= self.min_depth;
        if here && !self.depth_first {
            self.eval(e, path, &m, &mut prune);
        }
        if m.is_dir() && !prune && depth < self.max_depth {
            match fs::Dir::open(path) {
                Ok(mut d) => {
                    let mut names = Vec::new();
                    while let Ok(Some(ent)) = d.next() {
                        let n = ent.name();
                        if n != b"." && n != b".." {
                            names.push(n.to_vec());
                        }
                    }
                    for n in names {
                        self.walk(e, &join(path, &n), depth + 1);
                        if self.quit {
                            return;
                        }
                    }
                }
                Err(err_) => {
                    err(
                        "find",
                        format!(
                            "'{}': {}",
                            String::from_utf8_lossy(path),
                            sys::strerror(err_)
                        ),
                    );
                    self.status = 1;
                }
            }
        }
        if here && self.depth_first {
            self.eval(e, path, &m, &mut prune);
        }
    }
}

/// `{}` in an `-exec` word replaced by `path`.
fn replace_braces(w: &[u8], path: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < w.len() {
        if w[i..].starts_with(b"{}") {
            out.extend_from_slice(path);
            i += 2;
        } else {
            out.push(w[i]);
            i += 1;
        }
    }
    out
}

/// `find [-L] [PATH]... [EXPRESSION]`
pub fn find(argv: &[Vec<u8>]) -> i32 {
    let mut i = 1;
    let mut f = Find {
        max_depth: usize::MAX,
        min_depth: 0,
        follow: false,
        depth_first: false,
        now: crate::tz::now(),
        status: 0,
        quit: false,
        batches: Vec::new(),
    };
    while let Some(a) = argv.get(i) {
        match a.as_slice() {
            b"-L" => f.follow = true,
            b"-H" | b"-P" => {}
            _ => break,
        }
        i += 1;
    }
    let mut roots = Vec::new();
    while let Some(a) = argv.get(i) {
        if (a.starts_with(b"-") && a.len() > 1) || a == b"(" || a == b"!" {
            break;
        }
        roots.push(a.clone());
        i += 1;
    }
    if roots.is_empty() {
        roots.push(b".".to_vec());
    }
    let rest = &argv[i..];
    let (expr, has_action) = if rest.is_empty() {
        (Expr::Const(true), false)
    } else {
        let mut p = Parser {
            args: rest,
            pos: 0,
            has_action: false,
            f: &mut f,
        };
        let e = match p.or() {
            Ok(e) => e,
            Err(m) => {
                err("find", m);
                return 1;
            }
        };
        if p.pos < rest.len() {
            err(
                "find",
                format!(
                    "paths must precede expression: '{}'",
                    String::from_utf8_lossy(&rest[p.pos])
                ),
            );
            return 1;
        }
        (e, p.has_action)
    };
    let expr = if has_action {
        expr
    } else {
        Expr::And(Box::new(expr), Box::new(Expr::Print(false)))
    };
    for r in &roots {
        f.walk(&expr, r, 0);
        if f.quit {
            break;
        }
    }
    for (cmd, paths) in std::mem::take(&mut f.batches) {
        if paths.is_empty() {
            continue;
        }
        let mut argv = cmd;
        argv.extend(paths);
        if spawn("find", &argv, &environ()) != 0 {
            f.status = 1;
        }
    }
    f.status
}

// ---- xargs ------------------------------------------------------------------------

/// Splits xargs input: blanks and newlines separate, quotes and
/// backslashes protect. Each item records whether a newline ended it
/// (for `-L`).
fn xargs_items(data: &[u8]) -> Result<Vec<(Vec<u8>, bool)>, String> {
    let mut items = Vec::new();
    let mut cur = Vec::new();
    let mut have = false;
    let mut i = 0;
    while i < data.len() {
        let c = data[i];
        match c {
            b' ' | b'\t' | b'\n' => {
                if have {
                    items.push((std::mem::take(&mut cur), c == b'\n'));
                    have = false;
                } else if c == b'\n'
                    && let Some(last) = items.last_mut()
                {
                    last.1 = true;
                }
            }
            b'\'' | b'"' => {
                let Some(end) = data[i + 1..].iter().position(|&b| b == c || b == b'\n') else {
                    return Err(format!(
                        "unmatched {} quote; by default quotes are special to xargs unless you use the -0 option",
                        if c == b'"' { "double" } else { "single" }
                    ));
                };
                if data[i + 1 + end] == b'\n' {
                    return Err(format!(
                        "unmatched {} quote; by default quotes are special to xargs unless you use the -0 option",
                        if c == b'"' { "double" } else { "single" }
                    ));
                }
                cur.extend_from_slice(&data[i + 1..i + 1 + end]);
                have = true;
                i += end + 1;
            }
            b'\\' if i + 1 < data.len() => {
                cur.push(data[i + 1]);
                have = true;
                i += 1;
            }
            _ => {
                cur.push(c);
                have = true;
            }
        }
        i += 1;
    }
    if have {
        items.push((cur, true));
    }
    Ok(items)
}

/// `xargs [-0] [-d DELIM] [-n N] [-L N] [-I R] [-r] [-t] [COMMAND...]`
pub fn xargs(argv: &[Vec<u8>]) -> i32 {
    let mut nul = false;
    let mut delim: Option<u8> = None;
    let mut max_args: Option<usize> = None;
    let mut max_lines: Option<usize> = None;
    let mut replace: Option<Vec<u8>> = None;
    let mut no_empty = false;
    let mut trace = false;
    let mut i = 1;
    while let Some(a) = argv.get(i) {
        if a.len() < 2 || a[0] != b'-' {
            break;
        }
        if a == b"--" {
            i += 1;
            break;
        }
        let (opt, inline) = (a[1], &a[2..]);
        let value = |i: &mut usize| -> Option<Vec<u8>> {
            if inline.is_empty() {
                *i += 1;
                argv.get(*i).cloned()
            } else {
                Some(inline.to_vec())
            }
        };
        match opt {
            b'0' => nul = true,
            b'r' => no_empty = true,
            b't' => trace = true,
            b'n' | b'L' | b'P' | b's' | b'd' | b'I' | b'E' => {
                let Some(v) = value(&mut i) else {
                    err(
                        "xargs",
                        format!("option requires an argument -- '{}'", opt as char),
                    );
                    return 1;
                };
                match opt {
                    b'n' => max_args = number(&v),
                    b'L' => max_lines = number(&v),
                    b'd' => delim = v.first().copied(),
                    b'I' => {
                        replace = Some(v);
                        max_lines = Some(1);
                    }
                    _ => {}
                }
            }
            b'i' => {
                replace = Some(if inline.is_empty() {
                    b"{}".to_vec()
                } else {
                    inline.to_vec()
                });
                max_lines = Some(1);
            }
            b'x' | b'p' => {}
            _ => {
                err("xargs", format!("invalid option -- '{}'", opt as char));
                return 1;
            }
        }
        i += 1;
    }
    let mut cmd: Vec<Vec<u8>> = argv[i..].to_vec();
    if cmd.is_empty() {
        cmd.push(b"echo".to_vec());
    }
    let mut data = Vec::new();
    if let Err(e) = sys::read_to_end(0, &mut data) {
        err("xargs", sys::strerror(e));
        return 1;
    }
    let items: Vec<(Vec<u8>, bool)> = if let Some(d) = delim.or(nul.then_some(0)) {
        let mut v: Vec<(Vec<u8>, bool)> = data
            .split(|&b| b == d)
            .map(|s| (s.to_vec(), true))
            .collect();
        if data.is_empty() || data.ends_with(&[d]) {
            v.pop();
        }
        v
    } else if replace.is_some() {
        // -I: whole lines, leading blanks dropped.
        super::split_lines(&data)
            .into_iter()
            .map(|l| {
                let start = l
                    .iter()
                    .position(|&b| b != b' ' && b != b'\t')
                    .unwrap_or(l.len());
                (l[start..].to_vec(), true)
            })
            .filter(|(l, _)| !l.is_empty())
            .collect()
    } else {
        match xargs_items(&data) {
            Ok(v) => v,
            Err(e) => {
                err("xargs", e);
                return 1;
            }
        }
    };
    // Group the items into invocations.
    let mut groups: Vec<Vec<Vec<u8>>> = Vec::new();
    let mut cur: Vec<Vec<u8>> = Vec::new();
    let mut lines = 0;
    for (item, eol) in items {
        cur.push(item);
        if eol {
            lines += 1;
        }
        let full = max_args.is_some_and(|n| cur.len() >= n)
            || max_lines.is_some_and(|n| eol && lines >= n);
        if full {
            groups.push(std::mem::take(&mut cur));
            lines = 0;
        }
    }
    if !cur.is_empty() {
        groups.push(cur);
    }
    if groups.is_empty() && !no_empty && replace.is_none() {
        groups.push(Vec::new());
    }
    let env = environ();
    let mut status = 0;
    for g in groups {
        let argv: Vec<Vec<u8>> = match &replace {
            Some(r) => {
                let arg = g.concat();
                cmd.iter()
                    .map(|w| {
                        let mut out = Vec::new();
                        let mut k = 0;
                        while k < w.len() {
                            if !r.is_empty() && w[k..].starts_with(r) {
                                out.extend_from_slice(&arg);
                                k += r.len();
                            } else {
                                out.push(w[k]);
                                k += 1;
                            }
                        }
                        out
                    })
                    .collect()
            }
            None => {
                let mut a = cmd.clone();
                a.extend(g);
                a
            }
        };
        if trace {
            let mut l = argv.join(&b' ');
            l.push(b'\n');
            let _ = sys::write_all(2, &l);
        }
        match spawn("xargs", &argv, &env) {
            0 => {}
            127 => return 127,
            126 => return 126,
            255 => {
                err(
                    "xargs",
                    format!(
                        "{}: exited with status 255; aborting",
                        String::from_utf8_lossy(&argv[0])
                    ),
                );
                return 124;
            }
            n if n > 128 => return 125,
            _ => status = 123,
        }
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xargs_quoting() {
        let v = xargs_items(b"'a b' c\\ d\n\"e\"\n").unwrap();
        let words: Vec<&[u8]> = v.iter().map(|x| x.0.as_slice()).collect();
        assert_eq!(words, [&b"a b"[..], b"c d", b"e"]);
        assert!(xargs_items(b"'open\n").is_err());
    }

    #[test]
    fn braces() {
        assert_eq!(replace_braces(b"x{}y{}", b"p"), b"xpyp");
    }
}
