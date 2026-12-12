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

/// Reads standard input (or `-a FILE`) a byte at a time, buffered.
struct ByteReader {
    fd: i32,
    buf: Vec<u8>,
    pos: usize,
    len: usize,
    eof: bool,
}

impl ByteReader {
    fn new(fd: i32) -> Self {
        ByteReader {
            fd,
            buf: vec![0; 64 * 1024],
            pos: 0,
            len: 0,
            eof: false,
        }
    }

    fn next(&mut self) -> Option<u8> {
        if self.pos == self.len {
            if self.eof {
                return None;
            }
            match sys::read(self.fd, &mut self.buf) {
                Ok(n) if n > 0 => {
                    self.len = n;
                    self.pos = 0;
                }
                Ok(_) => {
                    self.eof = true;
                    return None;
                }
                Err(e) => {
                    err("xargs", format!("read error: {}", sys::strerror(e)));
                    self.eof = true;
                    return None;
                }
            }
        }
        self.pos += 1;
        Some(self.buf[self.pos - 1])
    }
}

/// How xargs splits its input.
enum Split {
    /// At each of this byte (`-0`, `-d`).
    Delim(u8),
    /// Whole lines, leading blanks dropped (`-I`).
    Lines,
    /// Blanks and newlines, with quotes and backslashes (the default).
    Words,
}

/// An input item and whether a line ends with it (for `-L`).
type Item = (Vec<u8>, bool);

/// The next item, `Ok(None)` at the end; `Err` on an unmatched quote.
fn next_item(
    r: &mut ByteReader,
    split: &Split,
    nul_warned: &mut bool,
) -> Result<Option<Item>, String> {
    match split {
        Split::Delim(d) => {
            let mut cur = Vec::new();
            loop {
                match r.next() {
                    None if cur.is_empty() => return Ok(None),
                    None => return Ok(Some((cur, true))),
                    Some(b) if b == *d => return Ok(Some((cur, true))),
                    Some(b) => cur.push(b),
                }
            }
        }
        Split::Lines => loop {
            let mut cur = Vec::new();
            let mut any = false;
            loop {
                match r.next() {
                    None => break,
                    Some(b'\n') => {
                        any = true;
                        break;
                    }
                    Some(b) => {
                        any = true;
                        if !(cur.is_empty() && (b == b' ' || b == b'\t')) {
                            cur.push(b);
                        }
                    }
                }
            }
            if !any {
                return Ok(None);
            }
            if !cur.is_empty() {
                return Ok(Some((cur, true)));
            }
        },
        Split::Words => {
            let mut cur = Vec::new();
            let mut have = false;
            let mut cut = false;
            loop {
                let Some(c) = r.next() else {
                    return Ok(have.then_some((cur, true)));
                };
                match c {
                    b' ' | b'\t' | b'\n' => {
                        if have {
                            return Ok(Some((cur, c == b'\n')));
                        }
                    }
                    b'\'' | b'"' => {
                        have = true;
                        loop {
                            match r.next() {
                                Some(b) if b == c => break,
                                None | Some(b'\n') => {
                                    return Err(format!(
                                        "unmatched {} quote; by default quotes are special to xargs unless you use the -0 option",
                                        if c == b'"' { "double" } else { "single" }
                                    ));
                                }
                                Some(b) => {
                                    if !cut {
                                        cur.push(b);
                                    }
                                }
                            }
                        }
                    }
                    b'\\' => {
                        have = true;
                        if let Some(b) = r.next()
                            && !cut
                        {
                            cur.push(b);
                        }
                    }
                    0 => {
                        if !*nul_warned {
                            err(
                                "xargs",
                                "WARNING: a NUL character occurred in the input.  It cannot be passed through in the argument list.  Did you mean to use the --null option?",
                            );
                            *nul_warned = true;
                        }
                        // The argument ends there, as a C string does.
                        cut = true;
                        have = true;
                    }
                    _ => {
                        have = true;
                        if !cut {
                            cur.push(c);
                        }
                    }
                }
            }
        }
    }
}

/// An xargs `-d` delimiter: one character or an escape (`\n`, `\x41`,
/// `\012`).
fn xargs_delim(v: &[u8]) -> Option<u8> {
    match v {
        [c] => Some(*c),
        [b'\\', rest @ ..] if !rest.is_empty() => match rest {
            [b'a'] => Some(7),
            [b'b'] => Some(8),
            [b'f'] => Some(12),
            [b'n'] => Some(b'\n'),
            [b'r'] => Some(b'\r'),
            [b't'] => Some(b'\t'),
            [b'v'] => Some(11),
            [b'\\'] => Some(b'\\'),
            [b'x', hex @ ..] => u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok(),
            oct => u8::from_str_radix(std::str::from_utf8(oct).ok()?, 8).ok(),
        },
        _ => None,
    }
}

/// The system's `ARG_MAX`: a quarter of the stack limit, at least 128 KiB.
fn arg_max() -> u64 {
    let stack = sys::get_rlimit(3).map_or(8 << 20, |(soft, _)| soft);
    (stack / 4).clamp(131_072, 1 << 31)
}

/// How a run of the command ended, as xargs takes it.
enum Ended {
    Ok,
    /// Exit status 1 to 125: carry on, exit 123 in the end.
    Failed,
    /// Stop: with this status.
    Stop(i32),
}

fn judge(cmd: &[u8], st: sys::WaitStatus) -> Ended {
    if let Some(sig) = st.signal() {
        err(
            "xargs",
            format!(
                "{}: terminated by signal {sig}",
                String::from_utf8_lossy(cmd)
            ),
        );
        return Ended::Stop(125);
    }
    match st.code() {
        0 => Ended::Ok,
        255 => {
            err(
                "xargs",
                format!(
                    "{}: exited with status 255; aborting",
                    String::from_utf8_lossy(cmd)
                ),
            );
            Ended::Stop(124)
        }
        c @ (126 | 127) => Ended::Stop(c),
        _ => Ended::Failed,
    }
}

/// `xargs [-0rtpx] [-a FILE] [-d DELIM] [-E EOF] [-I R] [-L N] [-n N] [-P N] [-s N] [COMMAND [ARG]...]`
pub fn xargs(argv: &[Vec<u8>]) -> i32 {
    use super::HasArg::{No, Optional, Yes};
    const LONG: &[super::LongOpt] = &[
        ("null", b'0', No),
        ("arg-file", b'a', Yes),
        ("delimiter", b'd', Yes),
        ("eof", b'e', Optional),
        ("replace", b'i', Optional),
        ("max-lines", b'l', Optional),
        ("max-args", b'n', Yes),
        ("open-tty", b'o', No),
        ("interactive", b'p', No),
        ("no-run-if-empty", b'r', No),
        ("max-chars", b's', Yes),
        ("verbose", b't', No),
        ("exit", b'x', No),
        ("max-procs", b'P', Yes),
        ("process-slot-var", b'S', Yes),
        ("show-limits", b'T', No),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, cmd)) =
        super::getopt("xargs", argv, "0a:d:E:e::I:i::L:l::n:oprs:txP:", LONG, true)
    else {
        return 1;
    };
    let mut split = Split::Words;
    let mut arg_file: Option<Vec<u8>> = None;
    let mut eof_str: Option<Vec<u8>> = None;
    let mut replace: Option<Vec<u8>> = None;
    let mut max_lines: Option<u64> = None;
    let mut max_args: Option<u64> = None;
    let mut max_chars: Option<u64> = None;
    let mut procs: u64 = 1;
    let (mut no_empty, mut trace, mut prompt, mut exit_on_size, mut show_limits) =
        (false, false, false, false, false);
    let mut slot_var: Option<Vec<u8>> = None;
    let num = |opt: char, v: &[u8], min: u64| -> Result<u64, i32> {
        match std::str::from_utf8(v)
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
        {
            Some(n) if n >= min => Ok(n),
            Some(n) => {
                err(
                    "xargs",
                    format!("value {n} for -{opt} option should be >= {min}"),
                );
                super::usage_hint("xargs");
                Err(1)
            }
            None => {
                err(
                    "xargs",
                    format!(
                        "invalid number \"{}\" for -{opt} option",
                        String::from_utf8_lossy(v)
                    ),
                );
                super::usage_hint("xargs");
                Err(1)
            }
        }
    };
    for (c, v) in &opts {
        let val = v.clone().unwrap_or_default();
        match c {
            b'h' => return super::help("xargs", "[OPTION]... COMMAND [INITIAL-ARGS]..."),
            b'V' => return super::version("xargs"),
            b'0' => split = Split::Delim(0),
            b'a' => arg_file = Some(val),
            b'd' => match xargs_delim(&val) {
                Some(d) => split = Split::Delim(d),
                None => {
                    err(
                        "xargs",
                        format!(
                            "invalid input delimiter specification {}: the delimiter must be either a single character or an escape sequence starting with \\",
                            String::from_utf8_lossy(&val)
                        ),
                    );
                    return 1;
                }
            },
            b'E' | b'e' => eof_str = (!val.is_empty()).then_some(val),
            b'I' | b'i' => {
                replace = Some(if *c == b'i' && v.is_none() {
                    b"{}".to_vec()
                } else {
                    val
                });
                max_lines = None;
                max_args = None;
            }
            b'L' | b'l' => {
                let n = if *c == b'l' && v.is_none() {
                    1
                } else {
                    match num(*c as char, &val, 1) {
                        Ok(n) => n,
                        Err(e) => return e,
                    }
                };
                max_lines = Some(n);
                max_args = None;
                replace = None;
            }
            b'n' => {
                match num('n', &val, 1) {
                    Ok(n) => max_args = Some(n),
                    Err(e) => return e,
                }
                max_lines = None;
                replace = None;
            }
            b's' => match std::str::from_utf8(&val)
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
            {
                Some(n) => max_chars = Some(n),
                None => {
                    err(
                        "xargs",
                        format!(
                            "invalid number \"{}\" for -s option",
                            String::from_utf8_lossy(&val)
                        ),
                    );
                    super::usage_hint("xargs");
                    return 1;
                }
            },
            b'P' => match num('P', &val, 0) {
                Ok(n) => procs = n,
                Err(e) => return e,
            },
            b'r' => no_empty = true,
            b't' => trace = true,
            b'p' => {
                prompt = true;
                trace = true;
            }
            b'x' => exit_on_size = true,
            b'S' => slot_var = Some(val),
            b'T' => show_limits = true,
            _ => {}
        }
    }
    if replace.is_some() {
        split = match split {
            Split::Delim(d) => Split::Delim(d),
            _ => Split::Lines,
        };
        exit_on_size = true;
    }
    let mut cmd = cmd;
    if cmd.is_empty() {
        cmd.push(b"echo".to_vec());
    }
    let env = environ();
    let env_size: u64 = env.iter().map(|e| e.len() as u64 + 1).sum();
    let posix_max = arg_max().saturating_sub(2048).saturating_sub(env_size);
    let usable = posix_max.saturating_sub(env_size);
    let limit = match max_chars {
        Some(0) => {
            err("xargs", "value 0 for -s option should be >= 1");
            1
        }
        Some(n) if n > posix_max => {
            err(
                "xargs",
                format!("value {n} for -s option should be <= {posix_max}"),
            );
            posix_max
        }
        Some(n) => n,
        None => usable.min(131_072),
    };
    if show_limits {
        let text = format!(
            "Your environment variables take up {env_size} bytes\n\
POSIX upper limit on argument length (this system): {posix_max}\n\
POSIX smallest allowable upper limit on argument length (all systems): 4096\n\
Maximum length of command we could actually use: {usable}\n\
Size of command buffer we are actually using: {limit}\n\
Maximum parallelism (--max-procs must be no greater): 2147483647\n\n"
        );
        let _ = sys::write_all(2, text.as_bytes());
    }
    let base: u64 = cmd.iter().map(|a| a.len() as u64 + 1).sum();
    if base > limit {
        err(
            "xargs",
            "cannot fit single argument within argument list size limit",
        );
        return 1;
    }
    let input_fd = match &arg_file {
        Some(f) if f != b"-" => match sys::open(f, sys::OpenMode::Read) {
            Ok(fd) => fd,
            Err(e) => {
                err(
                    "xargs",
                    format!(
                        "Cannot open input file {}: {}",
                        super::quote(f),
                        sys::strerror(e)
                    ),
                );
                return 1;
            }
        },
        _ => 0,
    };
    let mut x = Runner {
        env,
        procs: if procs == 0 { u64::MAX } else { procs },
        running: Vec::new(),
        status: 0,
        stop: None,
        trace,
        prompt,
        slot_var,
    };
    let mut reader = ByteReader::new(input_fd);
    let mut nul_warned = false;
    let mut batch: Vec<Vec<u8>> = Vec::new();
    let mut batch_size = 0u64;
    let mut lines = 0u64;
    let mut ran = false;
    let mut failure = 0;
    loop {
        if x.stop.is_some() {
            break;
        }
        let item = match next_item(&mut reader, &split, &mut nul_warned) {
            Ok(Some(i)) => i,
            Ok(None) => break,
            Err(e) => {
                err("xargs", e);
                failure = 1;
                break;
            }
        };
        if eof_str.as_ref().is_some_and(|e| *e == item.0) {
            break;
        }
        let (arg, eol) = item;
        if let Some(r) = &replace {
            let words: Vec<Vec<u8>> = cmd.iter().map(|w| replace_all(w, r, &arg)).collect();
            let size: u64 = words.iter().map(|a| a.len() as u64 + 1).sum();
            if size > limit {
                err(
                    "xargs",
                    "cannot fit single argument within argument list size limit",
                );
                failure = 1;
                break;
            }
            x.run(words);
            ran = true;
            continue;
        }
        let size = arg.len() as u64 + 1;
        if base + batch_size + size > limit {
            if batch.is_empty() {
                err("xargs", "argument line too long");
                failure = 1;
                break;
            }
            if exit_on_size && max_args.is_some_and(|n| (batch.len() as u64) < n) {
                err("xargs", "argument list too long");
                failure = 1;
                break;
            }
            let mut words = cmd.clone();
            words.append(&mut batch);
            x.run(words);
            ran = true;
            batch_size = 0;
            lines = 0;
        }
        batch.push(arg);
        batch_size += size;
        if eol {
            lines += 1;
        }
        let full = max_args.is_some_and(|n| batch.len() as u64 >= n)
            || max_lines.is_some_and(|n| eol && lines >= n);
        if full {
            let mut words = cmd.clone();
            words.append(&mut batch);
            x.run(words);
            ran = true;
            batch_size = 0;
            lines = 0;
        }
    }
    if x.stop.is_none()
        && (!batch.is_empty() || (!ran && !no_empty && replace.is_none() && failure == 0))
    {
        let mut words = cmd.clone();
        words.append(&mut batch);
        x.run(words);
    }
    x.finish();
    if input_fd != 0 {
        sys::close(input_fd);
    }
    if let Some(s) = x.stop {
        return s;
    }
    if failure != 0 {
        return failure;
    }
    x.status
}

/// `w` with each `r` in it replaced by `arg`.
fn replace_all(w: &[u8], r: &[u8], arg: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut k = 0;
    while k < w.len() {
        if !r.is_empty() && w[k..].starts_with(r) {
            out.extend_from_slice(arg);
            k += r.len();
        } else {
            out.push(w[k]);
            k += 1;
        }
    }
    out
}

/// Runs xargs' commands, up to `procs` at a time.
struct Runner {
    env: Vec<Vec<u8>>,
    procs: u64,
    /// Running children: pid, slot and command name.
    running: Vec<(u32, usize, Vec<u8>)>,
    status: i32,
    stop: Option<i32>,
    trace: bool,
    prompt: bool,
    slot_var: Option<Vec<u8>>,
}

impl Runner {
    fn note(&mut self, cmd: &[u8], st: sys::WaitStatus) {
        match judge(cmd, st) {
            Ended::Ok => {}
            Ended::Failed => self.status = 123,
            Ended::Stop(s) => {
                if self.stop.is_none() {
                    self.stop = Some(s);
                }
            }
        }
    }

    /// Waits for one child (any, polling) to end.
    fn reap_one(&mut self) {
        loop {
            for k in 0..self.running.len() {
                let pid = self.running[k].0;
                if let Ok(Some((_, st))) = sys::wait(pid as i32, true)
                    && !matches!(st, sys::WaitStatus::Stopped(_) | sys::WaitStatus::Continued)
                {
                    let (_, _, name) = self.running.remove(k);
                    self.note(&name, st);
                    return;
                }
            }
            let _ = oscall::time::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn run(&mut self, words: Vec<Vec<u8>>) {
        if self.stop.is_some() {
            return;
        }
        if self.trace {
            let mut l = words.join(&b' ');
            if self.prompt {
                l.extend_from_slice(b" ?...");
                let _ = sys::write_all(2, &l);
                let yes = match sys::open(b"/dev/tty", sys::OpenMode::Read) {
                    Ok(fd) => {
                        let mut ans = Vec::new();
                        let mut b = [0u8; 1];
                        while let Ok(1) = sys::read(fd, &mut b) {
                            if b[0] == b'\n' {
                                break;
                            }
                            ans.push(b[0]);
                        }
                        sys::close(fd);
                        matches!(ans.first(), Some(b'y' | b'Y'))
                    }
                    Err(_) => false,
                };
                if !yes {
                    return;
                }
            } else {
                l.push(b'\n');
                let _ = sys::write_all(2, &l);
            }
        }
        while self.running.len() as u64 >= self.procs {
            self.reap_one();
            if self.stop.is_some() {
                return;
            }
        }
        let slot = (0..)
            .find(|s| !self.running.iter().any(|r| r.1 == *s))
            .unwrap_or(0);
        let mut env = self.env.clone();
        if let Some(v) = &self.slot_var {
            let mut e = v.clone();
            e.push(b'=');
            env.retain(|x| !x.starts_with(&e));
            e.extend_from_slice(slot.to_string().as_bytes());
            env.push(e);
        }
        match super::start("xargs", &words, &env, "failed to run command ") {
            super::Started::Child(pid) => {
                if self.procs == 1 {
                    let st = super::wait_child(pid);
                    self.note(&words[0], st);
                } else {
                    self.running.push((pid, slot, words[0].clone()));
                }
            }
            super::Started::Done(st) => self.note(&words[0], st),
        }
    }

    fn finish(&mut self) {
        while !self.running.is_empty() {
            self.reap_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xargs_delimiters() {
        assert_eq!(xargs_delim(b"\\n"), Some(b'\n'));
        assert_eq!(xargs_delim(b"\\x41"), Some(b'A'));
        assert_eq!(xargs_delim(b"\\012"), Some(b'\n'));
        assert_eq!(xargs_delim(b":"), Some(b':'));
        assert_eq!(xargs_delim(b"ab"), None);
    }

    #[test]
    fn braces() {
        assert_eq!(replace_braces(b"x{}y{}", b"p"), b"xpyp");
    }
}
