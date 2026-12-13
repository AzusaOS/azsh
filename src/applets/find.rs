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
    /// `-execdir`: run from the file's directory with `./name`.
    ExecDir(Vec<Vec<u8>>),
    /// `-ok`/`-okdir`: ask first.
    Ok(Vec<Vec<u8>>, bool),
    Const(bool),
    /// `-printf FORMAT` (to a file with `-fprintf`).
    Printf(Vec<u8>, Option<i32>),
    /// `-fprint`/`-fprint0`.
    FPrint(i32, bool),
    /// `-ls` (to a file with `-fls`).
    Ls(Option<i32>),
    /// `-regex`: the pattern, anchored at both ends.
    Regex(crate::regex::Regex),
    /// `-newerXY`: which time of the file (a, c, m), the reference.
    NewerT(u8, i64, u32),
    /// `-atime`/`-ctime`/`-amin`/`-cmin`/`-mmin`/`-mtime`: which time,
    /// comparison, count, unit.
    Time(u8, i8, i64, i64),
    Uid(Option<u32>, i8, u32),
    Gid(Option<u32>, i8, u32),
    NoUser,
    NoGroup,
    Links(i8, u64),
    Inum(i8, u64),
    SameFile(u64, u64),
    /// `-readable`, `-writable`, `-executable`.
    Access(u8),
    /// `-lname`/`-ilname`.
    LName(Vec<u8>, bool),
    /// `-xtype`.
    XType(u8),
    FsType(Vec<u8>),
}

/// An `-exec ... {} +` command and the paths gathered for it.
type Batch = (Vec<Vec<u8>>, Vec<Vec<u8>>);

struct Find {
    max_depth: usize,
    min_depth: usize,
    follow: bool,
    one_file_system: bool,
    /// Directory identities along the current path, starting at the operand.
    ancestors: Vec<(u64, u64)>,
    depth_first: bool,
    now: i64,
    status: i32,
    quit: bool,
    /// `-exec ... {} +`: the paths gathered for each such command.
    batches: Vec<Batch>,
    /// Standard output, written in blocks.
    out: Vec<u8>,
    /// The starting point being walked (`%H`, `%P`).
    root: Vec<u8>,
    /// The depth of the file being looked at (`%d`).
    depth: usize,
    /// How `-regex` patterns are read.
    regextype: u8,
    /// Files `-fprint` and friends write to.
    files: Vec<(Vec<u8>, i32)>,
}

impl Find {
    fn flush(&mut self) {
        if !self.out.is_empty() {
            if !super::write_output("find", &self.out) {
                self.status = 1;
                self.quit = true;
            }
            self.out.clear();
        }
    }

    /// Writes to standard output (`None`) or to a `-fprint` file.
    fn write(&mut self, fd: Option<i32>, data: &[u8]) {
        match fd {
            None => {
                self.out.extend_from_slice(data);
                if self.out.len() > 1 << 16 {
                    self.flush();
                }
            }
            Some(fd) => {
                if let Err(e) = sys::write_all(fd, data) {
                    self.complain(format!("write error: {}", sys::strerror(e)));
                    self.quit = true;
                }
            }
        }
    }

    fn complain(&mut self, msg: String) {
        self.flush();
        err("find", msg);
        self.status = 1;
    }

    /// The file `-fprint` writes to, opened (truncated) once.
    fn file(&mut self, name: &[u8]) -> Result<i32, String> {
        if name == b"/dev/stdout" {
            return Ok(1);
        }
        if name == b"/dev/stderr" {
            return Ok(2);
        }
        if let Some((_, fd)) = self.files.iter().find(|(n, _)| n == name) {
            return Ok(*fd);
        }
        let fd = sys::open(name, sys::OpenMode::Truncate)
            .map_err(|e| format!("{}: {}", super::quote(name), sys::strerror(e)))?;
        self.files.push((name.to_vec(), fd));
        Ok(fd)
    }
}

/// A user or group id by name or number.
fn id_of(name: &[u8], file: &str) -> Option<u32> {
    if let Some(n) = number::<u32>(name) {
        return Some(n);
    }
    let data = std::fs::read(file).ok()?;
    data.split(|&b| b == b'\n').find_map(|l| {
        let f: Vec<&[u8]> = l.split(|&b| b == b':').collect();
        (f.len() > 2 && f[0] == name)
            .then(|| number::<u32>(f[2]))
            .flatten()
    })
}

/// An Emacs-style regex (find's default) as an extended one: `\(`,
/// `\)`, `\|` group and alternate, `+` and `?` repeat, `{` is literal.
fn emacs_to_ere(p: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < p.len() {
        match p[i] {
            b'\\' if i + 1 < p.len() => {
                match p[i + 1] {
                    b'(' | b')' | b'|' => out.push(p[i + 1]),
                    c => {
                        out.push(b'\\');
                        out.push(c);
                    }
                }
                i += 2;
                continue;
            }
            b'(' | b')' | b'|' | b'{' | b'}' => {
                out.push(b'\\');
                out.push(p[i]);
            }
            b'[' => {
                let start = i;
                i += 1;
                if p.get(i) == Some(&b'^') {
                    i += 1;
                }
                if p.get(i) == Some(&b']') {
                    i += 1;
                }
                while i < p.len() && p[i] != b']' {
                    i += 1;
                }
                out.extend_from_slice(&p[start..(i + 1).min(p.len())]);
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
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
            .ok_or_else(|| format!("missing argument to `{}'", String::from_utf8_lossy(opt)))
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
                let m = fs::metadata(&v[..])
                    .map_err(|e| format!("{}: {}", super::quote(&v), sys::strerror(e)))?;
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
            b"-mtime" | b"-mmin" | b"-atime" | b"-amin" | b"-ctime" | b"-cmin" => {
                let v = self.arg(&a)?;
                let (c, rest) = cmp_num(&v).ok_or_else(|| bad(&v))?;
                let unit = if a.ends_with(b"time") { 86400 } else { 60 };
                let n = number(rest).ok_or_else(|| bad(&v))?;
                if a[1] == b'm' {
                    Expr::Mtime(c, n, unit)
                } else {
                    Expr::Time(a[1], c, n, unit)
                }
            }
            b"-anewer" | b"-cnewer" => {
                let v = self.arg(&a)?;
                let m = std_meta(&v, true)
                    .map_err(|e| format!("{}: {}", super::quote(&v), sys::strerror(e)))?;
                let (s, n) = time_of(&m, b'm');
                Expr::NewerT(a[1], s, n)
            }
            _ if a.starts_with(b"-newer") && a.len() == 8 => {
                let (x, y) = (a[6], a[7]);
                let v = self.arg(&a)?;
                if !b"acm".contains(&x) || !b"acmt".contains(&y) {
                    return Err(format!(
                        "unknown predicate `{}'",
                        String::from_utf8_lossy(&a)
                    ));
                }
                let (s, n) = if y == b't' {
                    super::datetime::parse(&v, super::getenv(b"TZ").as_deref(), (self.f.now, 0))
                        .ok_or_else(|| {
                            format!(
                                "I cannot figure out how to interpret {} as a date or time",
                                super::quote(&v)
                            )
                        })?
                } else {
                    let m = std_meta(&v, true)
                        .map_err(|e| format!("{}: {}", super::quote(&v), sys::strerror(e)))?;
                    time_of(&m, y)
                };
                Expr::NewerT(x, s, n)
            }
            b"-printf" | b"-fprintf" => {
                self.has_action = true;
                let fd = if a == b"-fprintf" {
                    let f = self.arg(&a)?;
                    Some(self.f.file(&f)?)
                } else {
                    None
                };
                Expr::Printf(self.arg(&a)?, fd)
            }
            b"-fprint" | b"-fprint0" => {
                self.has_action = true;
                let f = self.arg(&a)?;
                Expr::FPrint(self.f.file(&f)?, a == b"-fprint0")
            }
            b"-ls" | b"-fls" => {
                self.has_action = true;
                let fd = if a == b"-fls" {
                    let f = self.arg(&a)?;
                    Some(self.f.file(&f)?)
                } else {
                    None
                };
                Expr::Ls(fd)
            }
            b"-regextype" => {
                let v = self.arg(&a)?;
                self.f.regextype = match v.as_slice() {
                    b"emacs" | b"findutils-default" => b'e',
                    b"posix-basic" | b"ed" | b"sed" | b"grep" => b'b',
                    b"posix-extended" | b"egrep" | b"posix-egrep" | b"awk" | b"posix-awk"
                    | b"gnu-awk" => b'E',
                    _ => {
                        return Err(format!(
                            "Unknown regular expression type {}; valid types are `findutils-default', `ed', `emacs', `gnu-awk', `grep', `posix-awk', `awk', `posix-basic', `posix-egrep', `egrep', `posix-extended', `posix-minimal-basic', `sed'.",
                            super::quote(&v)
                        ));
                    }
                };
                Expr::Const(true)
            }
            b"-regex" | b"-iregex" => {
                let v = self.arg(&a)?;
                let ere = match self.f.regextype {
                    b'E' => v.clone(),
                    b'b' => super::grep::bre_to_ere(&v),
                    _ => emacs_to_ere(&v),
                };
                let mut anchored = b"^(".to_vec();
                anchored.extend_from_slice(&ere);
                anchored.extend_from_slice(b")$");
                Expr::Regex(crate::regex::Regex::new(&anchored, a == b"-iregex")?)
            }
            b"-user" | b"-group" => {
                let v = self.arg(&a)?;
                let file = if a == b"-user" {
                    "/etc/passwd"
                } else {
                    "/etc/group"
                };
                let id = id_of(&v, file).ok_or_else(|| {
                    format!(
                        "{} {} is not the name of a known {}",
                        if a == b"-user" { "-user" } else { "-group" },
                        super::quote(&v),
                        if a == b"-user" { "user" } else { "group" }
                    )
                })?;
                if a == b"-user" {
                    Expr::Uid(Some(id), 0, 0)
                } else {
                    Expr::Gid(Some(id), 0, 0)
                }
            }
            b"-uid" | b"-gid" => {
                let v = self.arg(&a)?;
                let (c, rest) = cmp_num(&v).ok_or_else(|| bad(&v))?;
                let n = number::<u32>(rest).ok_or_else(|| bad(&v))?;
                if a == b"-uid" {
                    Expr::Uid(None, c, n)
                } else {
                    Expr::Gid(None, c, n)
                }
            }
            b"-nouser" => Expr::NoUser,
            b"-nogroup" => Expr::NoGroup,
            b"-links" | b"-inum" => {
                let v = self.arg(&a)?;
                let (c, rest) = cmp_num(&v).ok_or_else(|| bad(&v))?;
                let n = number::<u64>(rest).ok_or_else(|| bad(&v))?;
                if a == b"-links" {
                    Expr::Links(c, n)
                } else {
                    Expr::Inum(c, n)
                }
            }
            b"-samefile" => {
                let v = self.arg(&a)?;
                let m = fs::metadata(&v[..])
                    .map_err(|e| format!("{}: {}", super::quote(&v), sys::strerror(e)))?;
                Expr::SameFile(m.device(), m.inode())
            }
            b"-readable" => Expr::Access(b'r'),
            b"-writable" => Expr::Access(b'w'),
            b"-executable" => Expr::Access(b'x'),
            b"-lname" | b"-ilname" => Expr::LName(self.arg(&a)?, a == b"-ilname"),
            b"-xtype" => {
                let t = self.arg(&a)?;
                if t.len() != 1 || !b"fdlbcps".contains(&t[0]) {
                    return Err(format!(
                        "Unknown argument to -xtype: {}",
                        String::from_utf8_lossy(&t)
                    ));
                }
                Expr::XType(t[0])
            }
            b"-fstype" => Expr::FsType(self.arg(&a)?),
            b"-xdev" | b"-mount" => {
                self.f.one_file_system = true;
                Expr::Const(true)
            }
            b"-noleaf"
            | b"-ignore_readdir_race"
            | b"-noignore_readdir_race"
            | b"-daystart"
            | b"-nowarn"
            | b"-warn" => Expr::Const(true),
            b"-execdir" | b"-okdir" => {
                self.has_action = true;
                let mut cmd = Vec::new();
                loop {
                    let Some(w) = self.peek().map(<[u8]>::to_vec) else {
                        return Err(format!(
                            "missing argument to `{}'",
                            String::from_utf8_lossy(&a)
                        ));
                    };
                    self.pos += 1;
                    if w == b";" || (w == b"+" && cmd.last().is_some_and(|l| l == b"{}")) {
                        break;
                    }
                    cmd.push(w);
                }
                if a == b"-okdir" {
                    Expr::Ok(cmd, true)
                } else {
                    Expr::ExecDir(cmd)
                }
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
            b"-quit" => {
                self.has_action = true;
                Expr::Quit
            }
            b"-true" => Expr::Const(true),
            b"-false" => Expr::Const(false),
            b"-exec" | b"-ok" => {
                self.has_action = true;
                let mut cmd = Vec::new();
                loop {
                    let Some(w) = self.peek().map(<[u8]>::to_vec) else {
                        return Err(format!(
                            "missing argument to `{}'",
                            String::from_utf8_lossy(&a)
                        ));
                    };
                    self.pos += 1;
                    if w == b";" {
                        if a == b"-ok" {
                            break Expr::Ok(cmd, false);
                        }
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
                self.write(None, &l);
                true
            }
            Expr::FPrint(fd, nul) => {
                let mut l = path.to_vec();
                l.push(if *nul { 0 } else { b'\n' });
                self.write(Some(*fd), &l);
                true
            }
            Expr::Printf(fmt, fd) => {
                let t = self.printf(fmt, path, m);
                self.write(*fd, &t);
                true
            }
            Expr::Ls(fd) => {
                let t = self.ls_line(path, m);
                self.write(*fd, &t);
                true
            }
            Expr::Regex(re) => re.is_match(path),
            Expr::NewerT(which, s, n) => {
                let t = if *which == b'm' {
                    let t = m.modified();
                    (t.secs, t.nanos)
                } else {
                    std_meta(path, self.follow).map_or((0, 0), |sm| time_of(&sm, *which))
                };
                t > (*s, *n)
            }
            Expr::Time(which, c, n, unit) => {
                let t = std_meta(path, self.follow).map_or(0, |sm| time_of(&sm, *which).0);
                let age = (self.now - t).div_euclid(*unit);
                match c {
                    1 => age > *n,
                    -1 => age < *n,
                    _ => age == *n,
                }
            }
            Expr::Uid(name, c, n) => match name {
                Some(id) => m.uid() == *id,
                None => cmp3(*c, u64::from(m.uid()), u64::from(*n)),
            },
            Expr::Gid(name, c, n) => match name {
                Some(id) => m.gid() == *id,
                None => cmp3(*c, u64::from(m.gid()), u64::from(*n)),
            },
            Expr::NoUser => super::sysinfo_id_name("/etc/passwd", m.uid()).is_none(),
            Expr::NoGroup => super::sysinfo_id_name("/etc/group", m.gid()).is_none(),
            Expr::Links(c, n) => cmp3(*c, m.links(), *n),
            Expr::Inum(c, n) => cmp3(*c, m.inode(), *n),
            Expr::SameFile(d, i) => (m.device(), m.inode()) == (*d, *i),
            Expr::Access(k) => {
                use oscall::fs::unix::{Access, AccessFlags, access};
                let a = match k {
                    b'r' => Access::READ,
                    b'w' => Access::WRITE,
                    _ => Access::EXECUTE,
                };
                access(path, a, AccessFlags::empty()).is_ok()
            }
            Expr::LName(p, icase) => {
                m.is_symlink()
                    && fs::read_link_vec(path).is_ok_and(|t| {
                        crate::glob::matches_with(
                            p,
                            &t,
                            crate::glob::MatchOpts {
                                nocase: *icase,
                                ..Default::default()
                            },
                        )
                    })
            }
            Expr::XType(t) => {
                let other = if self.follow {
                    fs::symlink_metadata(path)
                } else {
                    fs::metadata(path).or_else(|_| fs::symlink_metadata(path))
                };
                other.is_ok_and(|o| {
                    matches!(
                        (t, o.file_type()),
                        (b'f', FileType::File)
                            | (b'd', FileType::Directory)
                            | (b'l', FileType::Symlink)
                            | (b'b', FileType::BlockDevice)
                            | (b'c', FileType::CharDevice)
                            | (b'p', FileType::Fifo)
                            | (b's', FileType::Socket)
                    )
                })
            }
            Expr::FsType(t) => super::fs::mount_type(path).is_some_and(|x| x == *t),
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
                        self.complain(format!(
                            "cannot delete {}: {}",
                            super::quote(path),
                            sys::strerror(e)
                        ));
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
                self.flush();
                spawn("find", &argv, &environ()) == 0
            }
            Expr::ExecDir(cmd) => {
                self.flush();
                self.exec_dir(cmd, path)
            }
            Expr::Ok(cmd, dir) => {
                self.flush();
                let argv: Vec<Vec<u8>> = cmd.iter().map(|w| replace_braces(w, path)).collect();
                let q = format!(
                    "< {} ... {} > ? ",
                    String::from_utf8_lossy(&argv[0]),
                    String::from_utf8_lossy(path)
                );
                if !super::ask(&q) {
                    return false;
                }
                if *dir {
                    self.exec_dir(cmd, path)
                } else {
                    spawn("find", &argv, &environ()) == 0
                }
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
                self.complain(format!("{}: {}", super::quote(path), sys::strerror(err_)));
                return;
            }
        };
        let id = (m.device(), m.inode());
        if m.is_dir() && self.ancestors.contains(&id) {
            self.complain(format!(
                "File system loop detected at {}",
                super::quote(path)
            ));
            return;
        }
        self.depth = depth;
        let mut prune = false;
        let here = depth >= self.min_depth;
        if here && !self.depth_first {
            self.eval(e, path, &m, &mut prune);
        }
        // A mount point is still evaluated. Only the descent is skipped.
        let crosses_device = self.one_file_system
            && self
                .ancestors
                .first()
                .is_some_and(|root| root.0 != m.device());
        if m.is_dir() && !prune && !crosses_device && !self.quit && depth < self.max_depth {
            match fs::Dir::open(path) {
                Ok(mut d) => {
                    let mut names = Vec::new();
                    while let Ok(Some(ent)) = d.next() {
                        let n = ent.name();
                        if n != b"." && n != b".." {
                            names.push(n.to_vec());
                        }
                    }
                    self.ancestors.push(id);
                    for n in names {
                        self.walk(e, &join(path, &n), depth + 1);
                        if self.quit {
                            break;
                        }
                    }
                    self.ancestors.pop();
                }
                Err(err_) => {
                    self.complain(format!("{}: {}", super::quote(path), sys::strerror(err_)));
                }
            }
        }
        if here && self.depth_first && !self.quit {
            self.depth = depth;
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
        one_file_system: false,
        ancestors: Vec::new(),
        depth_first: false,
        now: crate::tz::now(),
        status: 0,
        quit: false,
        batches: Vec::new(),
        out: Vec::new(),
        root: Vec::new(),
        depth: 0,
        regextype: b'e',
        files: Vec::new(),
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
        f.root = r.clone();
        f.walk(&expr, r, 0);
        if f.quit {
            break;
        }
    }
    f.flush();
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
    for (_, fd) in &f.files {
        if *fd > 2
            && let Err(e) = sys::close_checked(*fd)
        {
            err("find", format!("write error: {}", sys::strerror(e)));
            f.status = 1;
        }
    }
    f.status
}

/// `<`, `=` or `>` as `-links` and friends compare.
fn cmp3(c: i8, v: u64, n: u64) -> bool {
    match c {
        1 => v > n,
        -1 => v < n,
        _ => v == n,
    }
}

/// The std metadata of `p` (for its change and access times).
fn std_meta(p: &[u8], follow: bool) -> Result<std::fs::Metadata, sys::Error> {
    let os = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(p);
    let r = if follow {
        std::fs::metadata(os).or_else(|_| std::fs::symlink_metadata(os))
    } else {
        std::fs::symlink_metadata(os)
    };
    r.map_err(|e| sys::Error::from_raw_os_error(e.raw_os_error().unwrap_or(0)))
}

/// Access (`a`), change (`c`) or modification (`m`) time.
fn time_of(m: &std::fs::Metadata, which: u8) -> (i64, u32) {
    use std::os::unix::fs::MetadataExt as _;
    match which {
        b'a' => (m.atime(), m.atime_nsec() as u32),
        b'c' => (m.ctime(), m.ctime_nsec() as u32),
        _ => (m.mtime(), m.mtime_nsec() as u32),
    }
}

impl Find {
    /// Runs `-execdir COMMAND` for `path`: in its directory, as `./name`.
    fn exec_dir(&mut self, cmd: &[Vec<u8>], path: &[u8]) -> bool {
        let (dir, name) = match path.iter().rposition(|&b| b == b'/') {
            Some(0) => (b"/".to_vec(), path[1..].to_vec()),
            Some(i) => (path[..i].to_vec(), path[i + 1..].to_vec()),
            None => (b".".to_vec(), path.to_vec()),
        };
        let mut local = b"./".to_vec();
        local.extend_from_slice(&name);
        let argv: Vec<Vec<u8>> = cmd.iter().map(|w| replace_braces(w, &local)).collect();
        let Ok(old) = sys::getcwd() else {
            return false;
        };
        if sys::chdir(&dir).is_err() {
            return false;
        }
        let r = spawn("find", &argv, &environ()) == 0;
        let _ = sys::chdir(&old);
        r
    }

    /// A `-ls` line.
    fn ls_line(&self, path: &[u8], m: &Metadata) -> Vec<u8> {
        let mut ids = Vec::new();
        let user = super::ls::user_name(&mut ids, false, m.uid());
        let group = super::ls::user_name(&mut ids, true, m.gid());
        let t = m.modified();
        let date = super::ls::ls_date(t.secs, t.nanos, self.now);
        let mut l = format!(
            "{:>6} {:>6} {} {:>3} {:<8} {:<8} {:>8} {} ",
            m.inode(),
            m.blocks().div_ceil(2),
            super::ls::mode_string_raw(m.raw_mode(), super::ls::type_letter(m)),
            m.links(),
            user,
            group,
            m.len(),
            date
        )
        .into_bytes();
        l.extend_from_slice(path);
        if m.is_symlink()
            && let Ok(t) = fs::read_link_vec(path)
        {
            l.extend_from_slice(b" -> ");
            l.extend_from_slice(&t);
        }
        l.push(b'\n');
        l
    }

    /// Expands a `-printf` format for `path`.
    fn printf(&self, fmt: &[u8], path: &[u8], m: &Metadata) -> Vec<u8> {
        let mut out = Vec::new();
        let mut i = 0;
        let tz = super::getenv(b"TZ");
        while i < fmt.len() {
            let c = fmt[i];
            i += 1;
            if c == b'\\' && i < fmt.len() {
                let e = fmt[i];
                i += 1;
                match e {
                    b'n' => out.push(b'\n'),
                    b't' => out.push(b'\t'),
                    b'r' => out.push(b'\r'),
                    b'a' => out.push(7),
                    b'b' => out.push(8),
                    b'f' => out.push(12),
                    b'v' => out.push(11),
                    b'0'..=b'7' => {
                        let mut v = u32::from(e - b'0');
                        let mut k = 0;
                        while k < 2 && i < fmt.len() && (b'0'..=b'7').contains(&fmt[i]) {
                            v = v * 8 + u32::from(fmt[i] - b'0');
                            i += 1;
                            k += 1;
                        }
                        out.push(v as u8);
                    }
                    b'\\' => out.push(b'\\'),
                    b'c' => return out,
                    other => {
                        out.push(b'\\');
                        out.push(other);
                    }
                }
                continue;
            }
            if c != b'%' || i >= fmt.len() {
                out.push(c);
                continue;
            }
            let mut flags = Vec::new();
            while i < fmt.len() && b"-+ #0".contains(&fmt[i]) {
                flags.push(fmt[i]);
                i += 1;
            }
            let mut width = None;
            while i < fmt.len() && fmt[i].is_ascii_digit() {
                width = Some(width.unwrap_or(0) * 10 + usize::from(fmt[i] - b'0'));
                i += 1;
            }
            let mut prec = None;
            if i < fmt.len() && fmt[i] == b'.' {
                i += 1;
                let mut p = 0;
                while i < fmt.len() && fmt[i].is_ascii_digit() {
                    p = p * 10 + usize::from(fmt[i] - b'0');
                    i += 1;
                }
                prec = Some(p);
            }
            let Some(&d) = fmt.get(i) else {
                break;
            };
            i += 1;
            let numeric = b"dsknbmGUi".contains(&d);
            let time_text = |which: u8, k: u8| -> Vec<u8> {
                let (secs, nanos) = if which == b'm' {
                    let t = m.modified();
                    (t.secs, t.nanos)
                } else {
                    std_meta(path, self.follow).map_or((0, 0), |sm| time_of(&sm, which))
                };
                let tm = crate::tz::localtime(secs, tz.as_deref());
                let frac = format!("{nanos:09}0");
                match k {
                    b'@' => format!("{secs}.{frac}").into_bytes(),
                    b'S' => {
                        let mut v = crate::tz::strftime(b"%S", &tm);
                        v.extend_from_slice(format!(".{frac}").as_bytes());
                        v
                    }
                    b'+' => {
                        let mut v = crate::tz::strftime(b"%Y-%m-%d+%H:%M:%S", &tm);
                        v.extend_from_slice(format!(".{frac}").as_bytes());
                        v
                    }
                    b'T' => {
                        let mut v = crate::tz::strftime(b"%H:%M:%S", &tm);
                        v.extend_from_slice(format!(".{frac}").as_bytes());
                        v
                    }
                    0 => {
                        let mut v = crate::tz::strftime(b"%a %b %e %H:%M:%S", &tm);
                        v.extend_from_slice(format!(".{frac} ").as_bytes());
                        v.extend_from_slice(&crate::tz::strftime(b"%Y", &tm));
                        v
                    }
                    k => crate::tz::strftime(&[b'%', k], &tm),
                }
            };
            let val: Vec<u8> = match d {
                b'%' => b"%".to_vec(),
                b'p' => path.to_vec(),
                b'f' => super::base(path).to_vec(),
                b'h' => match path.iter().rposition(|&b| b == b'/') {
                    Some(0) => b"/".to_vec(),
                    Some(k) => path[..k].to_vec(),
                    None => b".".to_vec(),
                },
                b'P' => {
                    let r = &self.root;
                    let rest = path.strip_prefix(r.as_slice()).unwrap_or(path);
                    rest.strip_prefix(b"/").unwrap_or(rest).to_vec()
                }
                b'H' => self.root.clone(),
                b'd' => self.depth.to_string().into_bytes(),
                b's' => m.len().to_string().into_bytes(),
                b'k' => m.blocks().div_ceil(2).to_string().into_bytes(),
                b'b' => m.blocks().to_string().into_bytes(),
                b'm' => {
                    let v = format!("{:o}", m.raw_mode() & 0o7777);
                    if flags.contains(&b'#') {
                        format!("0{v}")
                    } else {
                        v
                    }
                    .into_bytes()
                }
                b'M' => {
                    super::ls::mode_string_raw(m.raw_mode(), super::ls::type_letter(m)).into_bytes()
                }
                b'u' => super::sysinfo_id_name("/etc/passwd", m.uid())
                    .unwrap_or_else(|| m.uid().to_string().into_bytes()),
                b'U' => m.uid().to_string().into_bytes(),
                b'g' => super::sysinfo_id_name("/etc/group", m.gid())
                    .unwrap_or_else(|| m.gid().to_string().into_bytes()),
                b'G' => m.gid().to_string().into_bytes(),
                b'i' => m.inode().to_string().into_bytes(),
                b'n' => m.links().to_string().into_bytes(),
                b'l' => {
                    if m.is_symlink() {
                        fs::read_link_vec(path).unwrap_or_default()
                    } else {
                        Vec::new()
                    }
                }
                b'y' => vec![
                    super::ls::type_letter(m)
                        .to_string()
                        .replace('-', "f")
                        .as_bytes()[0],
                ],
                b'Y' => {
                    let t = if m.is_symlink() {
                        match fs::metadata(path) {
                            Ok(t) => super::ls::type_letter(&t).to_string().replace('-', "f"),
                            Err(e) if e.raw_os_error() == 40 => "L".into(),
                            Err(_) => "N".into(),
                        }
                    } else {
                        super::ls::type_letter(m).to_string().replace('-', "f")
                    };
                    t.into_bytes()
                }
                b't' => time_text(b'm', 0),
                b'a' => time_text(b'a', 0),
                b'c' => time_text(b'c', 0),
                b'T' | b'A' | b'C' => {
                    let Some(&k) = fmt.get(i) else {
                        break;
                    };
                    i += 1;
                    let which = match d {
                        b'T' => b'm',
                        b'A' => b'a',
                        _ => b'c',
                    };
                    time_text(which, k)
                }
                b'D' => m.device().to_string().into_bytes(),
                b'F' => super::fs::mount_type(path).unwrap_or_default(),
                b'S' => {
                    let sparse = if m.len() == 0 {
                        1.0
                    } else {
                        (m.blocks() * 512) as f64 / m.len() as f64
                    };
                    format!("{sparse}").into_bytes()
                }
                b'Z' => b"?".to_vec(),
                other => {
                    out.push(b'%');
                    out.push(other);
                    continue;
                }
            };
            out.extend_from_slice(&super::fs::pad_text(&val, &flags, width, prec, numeric));
        }
        out
    }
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
