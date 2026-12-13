//! `sed`, as GNU sed: the commands `s y p P d D n N g G h H x q Q = a i
//! c r R w W e F l z v b t T :`, blocks `{ }`, `!`; addresses by line
//! number, `$`, `/regex/` and `\cregexc` (flags `I`, `M`), `first~step`,
//! ranges `a,b`, `a,+N`, `a,~N`, `0,/re/`; the `s` flags `g p N i I m M
//! e w`; options `-n -e -f -E/-r -i[SUFFIX] -s -z -l N -u --posix
//! --sandbox --debug`. Input is read as it comes (`yes | sed 3q` ends).
//! Regular expressions are basic unless `-E`.

use super::{err, getenv, quote};
use crate::regex::Regex;
use crate::sys;
use oscall::fs;
use oscall::fs::unix::MetadataExt as _;
use std::collections::VecDeque;
use std::rc::Rc;

/// A regular expression of the script; `None`: the last one used.
type Re = Option<Rc<Regex>>;

#[derive(Clone)]
enum Addr {
    Line(usize),
    Last,
    Re(Re),
    Step(usize, usize),
    Zero,
}

#[derive(Clone)]
enum Addr2 {
    At(Addr),
    Plus(usize),
    Mult(usize),
}

/// A piece of an `s` replacement.
#[derive(Clone, Debug, PartialEq)]
enum Rep {
    Text(Vec<u8>),
    Group(usize),
    /// `\U`, `\L`, `\E`, `\u`, `\l`.
    Case(u8),
}

/// Where `w` writes: a file of the table, or standard output.
#[derive(Clone, Copy)]
enum Dest {
    File(usize),
    Stdout,
}

enum Kind {
    Block(usize),
    End,
    Subst {
        re: Re,
        rep: Vec<Rep>,
        global: bool,
        nth: usize,
        print: u8,
        eval: bool,
        write: Option<Dest>,
    },
    Translate(Box<[u8; 256]>),
    Print,
    PrintFirst,
    Delete,
    DeleteFirst,
    Next,
    NextAppend,
    Get,
    GetAppend,
    Hold,
    HoldAppend,
    Exchange,
    Quit(i32, bool),
    LineNo,
    Append(Vec<u8>),
    Insert(Vec<u8>),
    Change(Vec<u8>),
    ReadFile(Vec<u8>),
    ReadLine(Vec<u8>),
    Write(Dest),
    WriteFirst(Dest),
    Exec(Option<Vec<u8>>),
    FileName,
    Branch(Option<usize>),
    BranchIf(Option<usize>, bool),
    Label,
    Zap,
    List(Option<usize>),
    Nop,
}

struct Cmd {
    a1: Option<Addr>,
    a2: Option<Addr2>,
    negate: bool,
    kind: Kind,
}

/// A parse error and where it was found.
struct ParseError {
    pos: usize,
    msg: String,
    status: i32,
}

fn perr<T>(pos: usize, msg: impl Into<String>) -> Result<T, ParseError> {
    Err(ParseError {
        pos,
        msg: msg.into(),
        status: 1,
    })
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    ere: bool,
    posix: bool,
    sandbox: bool,
    /// Files `w` writes to, opened as the script is read.
    wfiles: Vec<(Vec<u8>, i32)>,
}

fn is_blank(c: u8) -> bool {
    c == b' ' || c == b'\t'
}

/// GNU sed's escapes producing one byte: `\a \f \n \r \t \v \cX \dNNN
/// \oNNN \xHH`. Returns the byte and the length used after the `\`.
fn escape_byte(s: &[u8]) -> Option<(u8, usize)> {
    let digits = |radix: u32, max: usize| -> Option<(u8, usize)> {
        let n = s[1..]
            .iter()
            .take(max)
            .take_while(|c| (**c as char).is_digit(radix))
            .count();
        if n == 0 {
            return None;
        }
        let v = u32::from_str_radix(std::str::from_utf8(&s[1..=n]).ok()?, radix).ok()?;
        Some(((v & 0xff) as u8, n + 1))
    };
    match s.first()? {
        b'a' => Some((7, 1)),
        b'f' => Some((12, 1)),
        b'n' => Some((b'\n', 1)),
        b'r' => Some((b'\r', 1)),
        b't' => Some((b'\t', 1)),
        b'v' => Some((11, 1)),
        b'c' => s.get(1).map(|c| (c.to_ascii_uppercase() ^ 0x40, 2)),
        b'd' => digits(10, 3),
        b'o' => digits(8, 3),
        b'x' => digits(16, 2),
        _ => None,
    }
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn skip_blanks(&mut self) {
        while self.peek().is_some_and(is_blank) {
            self.i += 1;
        }
    }

    fn number(&mut self) -> Option<usize> {
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        super::number(&self.s[start..self.i])
    }

    /// Text up to the unescaped delimiter `d` (consumed). `\d` becomes
    /// `d` (`\` and `d` when `d` is special in a regex), `\n` a newline;
    /// other escapes are kept for the regex or replacement.
    fn delimited(&mut self, d: u8, regex: bool) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let mut in_bracket = false;
        while let Some(c) = self.peek() {
            self.i += 1;
            if regex && c == b'[' && !in_bracket {
                in_bracket = true;
                out.push(c);
                if self.peek() == Some(b'^') {
                    out.push(b'^');
                    self.i += 1;
                }
                if self.peek() == Some(b']') {
                    out.push(b']');
                    self.i += 1;
                }
                continue;
            }
            if in_bracket {
                if c == b']' {
                    in_bracket = false;
                }
                if c == b'\n' {
                    return None;
                }
                out.push(c);
                continue;
            }
            if c == b'\\' {
                let n = self.peek()?;
                self.i += 1;
                if n == d {
                    if regex && d != b'\n' && b"$*.[]^|+?(){}".contains(&d) && d != b'/' {
                        out.push(b'\\');
                    }
                    out.push(d);
                } else if n == b'n' || n == b'\n' {
                    out.push(b'\n');
                } else {
                    out.push(b'\\');
                    out.push(n);
                }
                continue;
            }
            if c == d {
                return Some(out);
            }
            if c == b'\n' && regex {
                return None;
            }
            out.push(c);
        }
        None
    }

    /// Compiles a regex of the script (`None`: empty, the last one used).
    fn regex(&self, pat: &[u8], icase: bool, multi: bool, at: usize) -> Result<Re, ParseError> {
        if pat.is_empty() {
            return Ok(None);
        }
        // The byte escapes, then the BRE dialect.
        let mut p = Vec::with_capacity(pat.len());
        let mut k = 0;
        while k < pat.len() {
            if pat[k] == b'\\' && k + 1 < pat.len() {
                if let Some((b, n)) = escape_byte(&pat[k + 1..])
                    && pat[k + 1] != b'n'
                {
                    p.push(b);
                    k += 1 + n;
                    continue;
                }
                p.extend_from_slice(&pat[k..k + 2]);
                k += 2;
                continue;
            }
            p.push(pat[k]);
            k += 1;
        }
        let ere = if self.ere {
            p
        } else {
            super::grep::bre_to_ere(&p)
        };
        match Regex::new(&ere, icase) {
            Ok(mut re) => {
                re.set_multiline(multi);
                Ok(Some(Rc::new(re)))
            }
            Err(e) => perr(at, e),
        }
    }

    fn address(&mut self) -> Result<Option<Addr>, ParseError> {
        match self.peek() {
            Some(b'$') => {
                self.i += 1;
                Ok(Some(Addr::Last))
            }
            Some(c) if c.is_ascii_digit() => {
                let n = self.number().unwrap_or(usize::MAX);
                if self.peek() == Some(b'~') && !self.posix {
                    self.i += 1;
                    let step = self.number().unwrap_or(0);
                    return Ok(Some(Addr::Step(n, step)));
                }
                Ok(Some(if n == 0 { Addr::Zero } else { Addr::Line(n) }))
            }
            Some(b'/') | Some(b'\\') => {
                let d = if self.peek() == Some(b'\\') {
                    self.i += 1;
                    let Some(d) = self.peek() else {
                        return perr(self.i, "unexpected end of file");
                    };
                    self.i += 1;
                    d
                } else {
                    self.i += 1;
                    b'/'
                };
                let Some(pat) = self.delimited(d, true) else {
                    return perr(self.i, "unterminated address regex");
                };
                let (mut icase, mut multi) = (false, false);
                while let Some(f @ (b'I' | b'M')) = self.peek() {
                    if f == b'I' {
                        icase = true;
                    } else {
                        multi = true;
                    }
                    self.i += 1;
                }
                Ok(Some(Addr::Re(self.regex(&pat, icase, multi, self.i)?)))
            }
            _ => Ok(None),
        }
    }

    /// The text of `a`, `i`, `c`: `a\` then lines, `a\text`, or `a text`
    /// (GNU's one-liner, leading blanks dropped). A backslash at the end
    /// of a line continues the text; other backslashes are dropped, or
    /// start an escape (`\t`).
    fn text(&mut self, cmd: u8) -> Result<Vec<u8>, ParseError> {
        self.skip_blanks();
        if self.peek().is_none() {
            return perr(self.i, "expected \\ after 'a', 'c' or 'i'");
        }
        let mut classic = false;
        if self.peek() == Some(b'\\') {
            self.i += 1;
            if self.peek() == Some(b'\n') {
                self.i += 1;
                classic = true;
            }
        } else if self.posix {
            return perr(self.i, "expected \\ after 'a', 'c' or 'i'");
        }
        let _ = cmd;
        let mut out = Vec::new();
        while let Some(c) = self.peek() {
            self.i += 1;
            if c == b'\\' {
                let Some(n) = self.peek() else {
                    break;
                };
                if let Some((b, len)) = escape_byte(&self.s[self.i..]) {
                    out.push(b);
                    self.i += len;
                    continue;
                }
                self.i += 1;
                out.push(n);
                continue;
            }
            if c == b'\n' {
                break;
            }
            out.push(c);
        }
        // What is written: the text and a newline (only the newline for
        // an empty `a\` line, nothing at the end of the script).
        if !out.is_empty() || classic {
            out.push(b'\n');
        }
        Ok(out)
    }

    /// A label or file name: the rest of the line (`;` ends a label).
    fn label(&mut self, semicolon: bool) -> Vec<u8> {
        self.skip_blanks();
        let start = self.i;
        while self
            .peek()
            .is_some_and(|c| c != b'\n' && !(semicolon && c == b';'))
        {
            self.i += 1;
        }
        let l = &self.s[start..self.i];
        if semicolon {
            l.trim_ascii_end().to_vec()
        } else {
            l.to_vec()
        }
    }

    /// A file name for `r R w W` (and the `w` flag).
    fn filename(&mut self) -> Result<Vec<u8>, ParseError> {
        let f = self.label(false);
        if f.is_empty() {
            return perr(self.i, "missing filename in r/R/w/W commands");
        }
        Ok(f)
    }

    /// Opens (truncating) a file `w` writes to.
    fn wfile(&mut self, name: Vec<u8>) -> Result<Dest, ParseError> {
        if name == b"/dev/stdout" {
            return Ok(Dest::Stdout);
        }
        if let Some(k) = self.wfiles.iter().position(|(n, _)| *n == name) {
            return Ok(Dest::File(k));
        }
        let fd = if name == b"/dev/stderr" {
            2
        } else {
            match sys::open(&name, sys::OpenMode::Truncate) {
                Ok(fd) => fd,
                Err(e) => {
                    return Err(ParseError {
                        pos: usize::MAX,
                        msg: format!(
                            "couldn't open file {}: {}",
                            String::from_utf8_lossy(&name),
                            sys::strerror(e)
                        ),
                        status: 4,
                    });
                }
            }
        };
        self.wfiles.push((name, fd));
        Ok(Dest::File(self.wfiles.len() - 1))
    }

    fn replacement(&mut self, d: u8) -> Option<Vec<Rep>> {
        let mut out = Vec::new();
        let mut text = Vec::new();
        loop {
            let c = self.peek()?;
            self.i += 1;
            if c == d {
                break;
            }
            match c {
                b'&' => {
                    if !text.is_empty() {
                        out.push(Rep::Text(std::mem::take(&mut text)));
                    }
                    out.push(Rep::Group(0));
                }
                b'\\' => {
                    let n = self.peek()?;
                    match n {
                        b'0'..=b'9' => {
                            self.i += 1;
                            if !text.is_empty() {
                                out.push(Rep::Text(std::mem::take(&mut text)));
                            }
                            out.push(Rep::Group(usize::from(n - b'0')));
                        }
                        b'U' | b'L' | b'E' | b'u' | b'l' => {
                            self.i += 1;
                            if !text.is_empty() {
                                out.push(Rep::Text(std::mem::take(&mut text)));
                            }
                            out.push(Rep::Case(n));
                        }
                        _ => {
                            if let Some((b, len)) = escape_byte(&self.s[self.i..]) {
                                text.push(b);
                                self.i += len;
                            } else {
                                self.i += 1;
                                text.push(n);
                            }
                        }
                    }
                }
                other => text.push(other),
            }
        }
        if !text.is_empty() {
            out.push(Rep::Text(text));
        }
        Some(out)
    }

    /// Parses the script: commands, with `{`/`}` and labels resolved.
    fn script(&mut self) -> Result<Vec<Cmd>, ParseError> {
        let mut cmds: Vec<Cmd> = Vec::new();
        let mut open: Vec<usize> = Vec::new();
        let mut labels: Vec<(Vec<u8>, usize)> = Vec::new();
        let mut jumps: Vec<(usize, Vec<u8>)> = Vec::new();
        loop {
            while self
                .peek()
                .is_some_and(|c| is_blank(c) || c == b'\n' || c == b';')
            {
                self.i += 1;
            }
            if self.peek().is_none() {
                break;
            }
            let a1 = self.address()?;
            let mut a2 = None;
            if a1.is_some() && self.peek() == Some(b',') {
                self.i += 1;
                self.skip_blanks();
                a2 = Some(match self.peek() {
                    Some(b'+') if !self.posix => {
                        self.i += 1;
                        let Some(n) = self.number() else {
                            return perr(self.i, "expected newer version of sed");
                        };
                        Addr2::Plus(n)
                    }
                    Some(b'~') if !self.posix => {
                        self.i += 1;
                        let Some(n) = self.number() else {
                            return perr(self.i, "expected newer version of sed");
                        };
                        Addr2::Mult(n)
                    }
                    _ => match self.address()? {
                        Some(Addr::Zero) => {
                            return perr(self.i, "invalid usage of line address 0");
                        }
                        Some(Addr::Step(n, _)) => Addr2::At(Addr::Line(n)),
                        Some(a) => Addr2::At(a),
                        None => return perr(self.i + 1, "unexpected ','"),
                    },
                });
            }
            if matches!(a1, Some(Addr::Zero)) && !matches!(&a2, Some(Addr2::At(Addr::Re(_)))) {
                return perr(self.i + 1, "invalid usage of line address 0");
            }
            self.skip_blanks();
            let mut negate = false;
            if self.peek() == Some(b'!') {
                negate = true;
                self.i += 1;
                self.skip_blanks();
                if self.peek() == Some(b'!') {
                    return perr(self.i + 1, "multiple '!'s");
                }
            }
            let Some(c) = self.peek() else {
                return perr(self.i, "missing command");
            };
            self.i += 1;
            let has_addr = a1.is_some();
            let one_addr = |p: &Self| -> Result<(), ParseError> {
                if a2.is_some() {
                    return perr(p.i, "command only uses one address");
                }
                Ok(())
            };
            let mut line_cmd = false;
            let kind = match c {
                b'#' => {
                    if has_addr {
                        return perr(self.i, "comments don't accept any addresses");
                    }
                    while self.peek().is_some_and(|c| c != b'\n') {
                        self.i += 1;
                    }
                    continue;
                }
                b'{' => {
                    open.push(cmds.len());
                    Kind::Block(0)
                }
                b'}' => {
                    if has_addr {
                        return perr(self.i, "} doesn't want any addresses");
                    }
                    let Some(o) = open.pop() else {
                        return perr(self.i, "unexpected '}'");
                    };
                    let here = cmds.len();
                    cmds[o].kind = Kind::Block(here);
                    Kind::End
                }
                b's' => self.subst()?,
                b'y' => self.translate()?,
                b'p' => Kind::Print,
                b'P' => Kind::PrintFirst,
                b'd' => Kind::Delete,
                b'D' => Kind::DeleteFirst,
                b'n' => Kind::Next,
                b'N' => Kind::NextAppend,
                b'g' => Kind::Get,
                b'G' => Kind::GetAppend,
                b'h' => Kind::Hold,
                b'H' => Kind::HoldAppend,
                b'x' => Kind::Exchange,
                b'z' => Kind::Zap,
                b'F' => Kind::FileName,
                b'=' => Kind::LineNo,
                b'q' | b'Q' => {
                    one_addr(self)?;
                    self.skip_blanks();
                    let code = self.number().unwrap_or(0) as i32;
                    Kind::Quit(code, c == b'q')
                }
                b'l' => {
                    self.skip_blanks();
                    Kind::List(self.number())
                }
                b'a' | b'i' | b'c' => {
                    if c == b'i' || c == b'a' {
                        // GNU allows two addresses.
                    }
                    line_cmd = true;
                    let t = self.text(c)?;
                    match c {
                        b'a' => Kind::Append(t),
                        b'i' => Kind::Insert(t),
                        _ => Kind::Change(t),
                    }
                }
                b'r' | b'R' | b'w' | b'W' => {
                    if self.sandbox {
                        return perr(self.i, "e/r/w commands disabled in sandbox mode");
                    }
                    line_cmd = true;
                    let f = self.filename()?;
                    match c {
                        b'r' => Kind::ReadFile(f),
                        b'R' => Kind::ReadLine(f),
                        b'w' => Kind::Write(self.wfile(f)?),
                        _ => Kind::WriteFirst(self.wfile(f)?),
                    }
                }
                b'e' => {
                    if self.sandbox {
                        return perr(self.i, "e/r/w commands disabled in sandbox mode");
                    }
                    line_cmd = true;
                    let cmd = self.label(false);
                    Kind::Exec((!cmd.is_empty()).then_some(cmd))
                }
                b'v' => {
                    if has_addr {
                        return perr(self.i, ": doesn't want any addresses");
                    }
                    let v = self.label(true);
                    let newer = std::str::from_utf8(&v)
                        .ok()
                        .and_then(|s| {
                            let mut it = s.split('.').map(|x| x.parse::<u32>().unwrap_or(0));
                            Some((it.next()?, it.next().unwrap_or(0)))
                        })
                        .is_some_and(|(maj, min)| (maj, min) > (4, 10));
                    if newer {
                        return perr(self.i, "expected newer version of sed");
                    }
                    Kind::Nop
                }
                b':' => {
                    if has_addr {
                        return perr(self.i, ": doesn't want any addresses");
                    }
                    let l = self.label(true);
                    if l.is_empty() {
                        return perr(self.i, "\":\" lacks a label");
                    }
                    labels.push((l, cmds.len()));
                    Kind::Label
                }
                b'b' | b't' | b'T' => {
                    let l = self.label(true);
                    if !l.is_empty() {
                        jumps.push((cmds.len(), l));
                    }
                    match c {
                        b'b' => Kind::Branch(None),
                        _ => Kind::BranchIf(None, c == b't'),
                    }
                }
                other => {
                    return perr(self.i, format!("unknown command: '{}'", other as char));
                }
            };
            cmds.push(Cmd {
                a1,
                a2,
                negate,
                kind,
            });
            if line_cmd {
                continue;
            }
            self.skip_blanks();
            match self.peek() {
                None | Some(b'\n' | b';' | b'#' | b'}') => {}
                Some(_) if matches!(cmds.last().map(|c| &c.kind), Some(Kind::Block(_))) => {}
                Some(_) => return perr(self.i + 1, "extra characters after command"),
            }
        }
        if !open.is_empty() {
            return perr(0, "unmatched '{'");
        }
        for (at, l) in jumps {
            let Some(&(_, target)) = labels.iter().find(|(n, _)| *n == l) else {
                return Err(ParseError {
                    pos: usize::MAX,
                    msg: format!(
                        "can't find label for jump to '{}'",
                        String::from_utf8_lossy(&l)
                    ),
                    status: 4,
                });
            };
            match &mut cmds[at].kind {
                Kind::Branch(t) | Kind::BranchIf(t, _) => *t = Some(target),
                _ => {}
            }
        }
        Ok(cmds)
    }

    fn subst(&mut self) -> Result<Kind, ParseError> {
        let Some(d) = self.peek().filter(|&d| d != b'\n' && d != b'\\') else {
            return perr(self.i, "unterminated 's' command");
        };
        self.i += 1;
        let Some(pat) = self.delimited(d, true) else {
            return perr(self.i, "unterminated 's' command");
        };
        let Some(rep) = self.replacement(d) else {
            return perr(self.i, "unterminated 's' command");
        };
        let (mut global, mut nth, mut print, mut icase, mut multi, mut eval) =
            (false, 0usize, 0u8, false, false, false);
        let mut write = None;
        loop {
            match self.peek() {
                Some(b'g') => {
                    if global {
                        return perr(self.i + 1, "multiple 'g' options to 's' command");
                    }
                    global = true;
                }
                Some(b'p') => {
                    if print > 0 && self.posix {
                        return perr(self.i + 1, "multiple 'p' options to 's' command");
                    }
                    print += 1;
                }
                Some(b'i' | b'I') => icase = true,
                Some(b'm' | b'M') => multi = true,
                Some(b'e') => {
                    if self.sandbox {
                        return perr(self.i + 1, "e/r/w commands disabled in sandbox mode");
                    }
                    eval = true;
                }
                Some(b'w') => {
                    if self.sandbox {
                        return perr(self.i + 1, "e/r/w commands disabled in sandbox mode");
                    }
                    self.i += 1;
                    let f = self.filename()?;
                    write = Some(self.wfile(f)?);
                    break;
                }
                Some(c) if c.is_ascii_digit() => {
                    if nth != 0 {
                        return perr(self.i + 1, "multiple number options to 's' command");
                    }
                    let n = self.number().unwrap_or(0);
                    if n == 0 {
                        return perr(self.i, "number option to 's' command may not be zero");
                    }
                    nth = n;
                    continue;
                }
                None | Some(b'\n' | b';' | b'}' | b'#' | b' ' | b'\t') => break,
                Some(_) => return perr(self.i + 1, "unknown option to 's'"),
            }
            self.i += 1;
        }
        let re = self.regex(&pat, icase, multi, self.i)?;
        if let Some(r) = &re {
            let max = rep
                .iter()
                .filter_map(|p| match p {
                    Rep::Group(g) => Some(*g),
                    _ => None,
                })
                .max()
                .unwrap_or(0);
            if max > r.groups() {
                return perr(
                    self.i,
                    format!("invalid reference \\{max} on 's' command's RHS"),
                );
            }
        }
        Ok(Kind::Subst {
            re,
            rep,
            global,
            nth: nth.max(1),
            print,
            eval,
            write,
        })
    }

    fn translate(&mut self) -> Result<Kind, ParseError> {
        let Some(d) = self.peek().filter(|&d| d != b'\n' && d != b'\\') else {
            return perr(self.i, "unterminated 'y' command");
        };
        self.i += 1;
        let mut sides = Vec::new();
        for _ in 0..2 {
            let mut out = Vec::new();
            loop {
                let Some(c) = self.peek() else {
                    return perr(self.i, "unterminated 'y' command");
                };
                self.i += 1;
                if c == d {
                    break;
                }
                if c == b'\\' {
                    let Some(n) = self.peek() else {
                        return perr(self.i, "unterminated 'y' command");
                    };
                    if n == d {
                        out.push(d);
                        self.i += 1;
                    } else if n == b'\\' {
                        out.push(b'\\');
                        self.i += 1;
                    } else if n == b'\n' {
                        out.push(b'\n');
                        self.i += 1;
                    } else if let Some((b, len)) = escape_byte(&self.s[self.i..]) {
                        out.push(b);
                        self.i += len;
                    } else {
                        return perr(self.i, "unknown option to 'y'");
                    }
                    continue;
                }
                out.push(c);
            }
            sides.push(out);
        }
        if sides[0].len() != sides[1].len() {
            return perr(self.i, "'y' command strings have different lengths");
        }
        let mut map: [u8; 256] = std::array::from_fn(|i| i as u8);
        for (x, y) in sides[0].iter().zip(&sides[1]) {
            map[usize::from(*x)] = *y;
        }
        Ok(Kind::Translate(Box::new(map)))
    }
}

/// An input file read as it comes.
struct Source {
    name: Vec<u8>,
    fd: i32,
    buf: Vec<u8>,
    start: usize,
    eof: bool,
}

impl Drop for Source {
    fn drop(&mut self) {
        if self.fd != 0 {
            sys::close(self.fd);
        }
    }
}

impl Source {
    /// The next record and whether it ended with `eol`.
    fn record(&mut self, eol: u8) -> Result<Option<(Vec<u8>, bool)>, sys::Error> {
        loop {
            if let Some(i) = self.buf[self.start..].iter().position(|&b| b == eol) {
                let r = self.buf[self.start..self.start + i].to_vec();
                self.start += i + 1;
                return Ok(Some((r, true)));
            }
            if self.eof {
                if self.start < self.buf.len() {
                    let r = self.buf[self.start..].to_vec();
                    self.start = self.buf.len();
                    return Ok(Some((r, false)));
                }
                return Ok(None);
            }
            if self.start > 0 {
                self.buf.drain(..self.start);
                self.start = 0;
            }
            let old = self.buf.len();
            self.buf.resize(old + 64 * 1024, 0);
            match sys::read(self.fd, &mut self.buf[old..]) {
                Ok(n) => {
                    self.buf.truncate(old + n);
                    if n == 0 {
                        self.eof = true;
                    }
                }
                Err(e) => {
                    self.buf.truncate(old);
                    self.eof = true;
                    return Err(e);
                }
            }
        }
    }
}

/// The input: the records of the files in turn.
struct Input {
    files: VecDeque<Vec<u8>>,
    cur: Option<Source>,
    /// The next record (read ahead to know the last one), its newline,
    /// its file.
    ahead: Option<(Vec<u8>, bool, Vec<u8>)>,
    eol: u8,
    /// The file of the current record (`F`).
    name: Vec<u8>,
    /// Whether the current record lacked its newline.
    no_eol: bool,
    status: i32,
}

impl Input {
    fn new(files: Vec<Vec<u8>>, eol: u8) -> Self {
        Input {
            files: files.into(),
            cur: None,
            ahead: None,
            eol,
            name: Vec::new(),
            no_eol: false,
            status: 0,
        }
    }

    fn fill(&mut self) {
        while self.ahead.is_none() {
            if self.cur.is_none() {
                let Some(f) = self.files.pop_front() else {
                    return;
                };
                let fd = if f == b"-" {
                    0
                } else {
                    match sys::open(&f, sys::OpenMode::Read) {
                        Ok(fd) => {
                            if oscall::fs::metadata(&f[..]).is_ok_and(|m| m.is_dir()) {
                                sys::close(fd);
                                err(
                                    "sed",
                                    format!(
                                        "couldn't edit {}: not a regular file",
                                        String::from_utf8_lossy(&f)
                                    ),
                                );
                                self.status = 4;
                                continue;
                            }
                            fd
                        }
                        Err(e) => {
                            err(
                                "sed",
                                format!(
                                    "can't read {}: {}",
                                    String::from_utf8_lossy(&f),
                                    sys::strerror(e)
                                ),
                            );
                            self.status = self.status.max(2);
                            continue;
                        }
                    }
                };
                self.cur = Some(Source {
                    name: f,
                    fd,
                    buf: Vec::new(),
                    start: 0,
                    eof: false,
                });
            }
            let src = self.cur.as_mut().expect("a source");
            match src.record(self.eol) {
                Ok(Some((r, had_eol))) => self.ahead = Some((r, had_eol, src.name.clone())),
                Ok(None) => self.cur = None,
                Err(e) => {
                    err(
                        "sed",
                        format!(
                            "read error on {}: {}",
                            String::from_utf8_lossy(&src.name),
                            sys::strerror(e)
                        ),
                    );
                    self.status = 4;
                    self.cur = None;
                }
            }
        }
    }

    fn next(&mut self) -> Option<Vec<u8>> {
        self.fill();
        let (r, had_eol, name) = self.ahead.take()?;
        self.no_eol = !had_eol;
        self.name = name;
        Some(r)
    }

    fn is_last(&mut self) -> bool {
        self.fill();
        self.ahead.is_none()
    }
}

struct State {
    hold: Vec<u8>,
    line: usize,
    quiet: bool,
    /// Per command: an active range, and where a `+N` range ends.
    ranges: Vec<(bool, usize)>,
    append: Vec<Vec<u8>>,
    replaced: bool,
    eol: u8,
    /// The regex used last (for `//`).
    last_re: Option<Rc<Regex>>,
    wfiles: Vec<(Vec<u8>, i32)>,
    /// Files `R` reads a line at a time.
    rfiles: Vec<(Vec<u8>, Option<Source>)>,
    line_len: usize,
    unbuffered: bool,
    /// Where the output goes (standard output, or the file for `-i`).
    out_fd: i32,
    /// A fatal error: the exit status.
    fatal: Option<i32>,
    /// The last line written lacked its newline: it comes before more.
    pending_eol: bool,
}

impl State {
    /// The regex `re` stands for (the last one used when empty).
    fn re(&mut self, re: &Re) -> Option<Rc<Regex>> {
        match re {
            Some(r) => {
                self.last_re = Some(r.clone());
                Some(r.clone())
            }
            None => {
                if self.last_re.is_none() {
                    err(
                        "sed",
                        "-e expression #1, char 0: no previous regular expression",
                    );
                    self.fatal = Some(1);
                }
                self.last_re.clone()
            }
        }
    }
}

fn addr_matches(a: &Addr, st: &mut State, ps: &[u8], last: bool) -> bool {
    match a {
        Addr::Line(n) => st.line == *n,
        Addr::Last => last,
        Addr::Re(r) => st.re(r).is_some_and(|r| r.is_match(ps)),
        Addr::Step(f, s) => {
            if *s == 0 {
                st.line == *f
            } else {
                st.line >= *f && (st.line - f).is_multiple_of(*s)
            }
        }
        Addr::Zero => false,
    }
}

fn selected(k: usize, c: &Cmd, st: &mut State, ps: &[u8], last: bool) -> bool {
    let r = match (&c.a1, &c.a2) {
        (None, _) => true,
        (Some(a), None) => addr_matches(a, st, ps, last),
        (Some(a1), Some(a2)) => {
            let (active, end) = st.ranges[k];
            if active {
                let done = match a2 {
                    Addr2::At(Addr::Line(n)) => {
                        if st.line > *n {
                            // Past the end already: this line is out.
                            st.ranges[k].0 = false;
                            return c.negate;
                        }
                        st.line >= *n
                    }
                    Addr2::At(a) => addr_matches(a, st, ps, last),
                    Addr2::Plus(_) | Addr2::Mult(_) => st.line >= end,
                };
                if done {
                    st.ranges[k].0 = false;
                }
                true
            } else {
                let start = match a1 {
                    Addr::Zero => st.line == 1,
                    a => addr_matches(a, st, ps, last),
                };
                if start {
                    // `0,/re/`: the end may match on the first line.
                    let zero_end = matches!(a1, Addr::Zero)
                        && matches!(a2, Addr2::At(a) if addr_matches(a, st, ps, last));
                    let (single, end) = match a2 {
                        Addr2::At(Addr::Line(n)) => (*n <= st.line, 0),
                        Addr2::Plus(n) => (*n == 0, st.line + n),
                        Addr2::Mult(n) => {
                            let end = if *n == 0 {
                                st.line
                            } else {
                                st.line.div_ceil(*n) * n
                            };
                            (end <= st.line, end)
                        }
                        _ => (zero_end, 0),
                    };
                    st.ranges[k] = (!single, end);
                    true
                } else {
                    false
                }
            }
        }
    };
    r != c.negate
}

/// Applies an `s` command; returns whether it replaced anything.
fn substitute(re: &Regex, rep: &[Rep], global: bool, nth: usize, ps: &mut Vec<u8>) -> bool {
    let text = std::mem::take(ps);
    let mut out = Vec::with_capacity(text.len());
    let mut last = 0;
    let mut pos = 0;
    let mut count = 0;
    let mut prev_end: Option<usize> = None;
    let mut done = false;
    while pos <= text.len() {
        let Some(caps) = re.captures_at(&text, pos) else {
            break;
        };
        let Some((s, e)) = caps[0] else {
            break;
        };
        if s == e && prev_end == Some(s) {
            pos = s + 1;
            continue;
        }
        count += 1;
        prev_end = Some(e);
        if count >= nth {
            out.extend_from_slice(&text[last..s]);
            render(rep, &caps, &text, &mut out);
            last = e;
            done = true;
            if !global {
                break;
            }
        }
        pos = if e > s { e } else { e + 1 };
    }
    out.extend_from_slice(&text[last.min(text.len())..]);
    *ps = out;
    done
}

fn render(rep: &[Rep], caps: &[Option<(usize, usize)>], text: &[u8], out: &mut Vec<u8>) {
    // Case conversion: `\U`/`\L` until `\E`, `\u`/`\l` for one char.
    let mut mode = 0u8;
    let mut one = 0u8;
    let push = |out: &mut Vec<u8>, bytes: &[u8], mode: u8, one: &mut u8| {
        for &b in bytes {
            let mut c = match mode {
                b'U' => b.to_ascii_uppercase(),
                b'L' => b.to_ascii_lowercase(),
                _ => b,
            };
            match *one {
                b'u' => c = c.to_ascii_uppercase(),
                b'l' => c = c.to_ascii_lowercase(),
                _ => {}
            }
            *one = 0;
            out.push(c);
        }
    };
    for r in rep {
        match r {
            Rep::Text(t) => push(out, t, mode, &mut one),
            Rep::Group(g) => {
                if let Some(Some((s, e))) = caps.get(*g) {
                    push(out, &text[*s..*e], mode, &mut one);
                }
            }
            Rep::Case(c) => match c {
                b'u' | b'l' => one = *c,
                b'E' => mode = 0,
                _ => mode = *c,
            },
        }
    }
}

enum End {
    /// The input is over.
    Done,
    /// Stop: the exit status.
    Quit(i32),
}

/// Adds `data` to the output, after the newline a last line lacked.
fn put(st: &mut State, out: &mut Vec<u8>, data: &[u8]) {
    if st.pending_eol {
        out.push(st.eol);
        st.pending_eol = false;
    }
    out.extend_from_slice(data);
}

/// Adds a line to the output; `no_eol`: it is the last line and lacked
/// its newline, which then comes only if more output follows.
fn emit(st: &mut State, out: &mut Vec<u8>, l: &[u8], no_eol: bool) {
    put(st, out, l);
    if no_eol {
        st.pending_eol = true;
    } else {
        out.push(st.eol);
    }
}

/// Writes `out` to where the output goes.
fn flush(st: &mut State, out: &mut Vec<u8>) {
    if !out.is_empty() {
        if let Err(e) = sys::write_all(st.out_fd, out) {
            let dest = if st.out_fd == 1 {
                "stdout"
            } else {
                "temporary file"
            };
            err(
                "sed",
                format!("couldn't flush {dest}: {}", sys::strerror(e)),
            );
            st.fatal = Some(4);
        }
        out.clear();
    }
}

/// Writes `data` (and an end of line) for `w`/`W`.
fn write_to(st: &mut State, out: &mut Vec<u8>, dest: Dest, data: &[u8]) {
    match dest {
        Dest::Stdout => emit(st, out, data, false),
        Dest::File(k) => {
            let fd = st.wfiles[k].1;
            let mut v = data.to_vec();
            v.push(st.eol);
            if let Err(e) = sys::write_all(fd, &v) {
                err(
                    "sed",
                    format!(
                        "couldn't write {}: {}",
                        String::from_utf8_lossy(&st.wfiles[k].0),
                        sys::strerror(e)
                    ),
                );
                st.fatal = Some(4);
            }
        }
    }
}

/// Runs `cmd` with sh; returns its output.
fn shell_output(cmd: &[u8]) -> Vec<u8> {
    let argv = vec![b"sh".to_vec(), b"-c".to_vec(), cmd.to_vec()];
    super::capture(&argv, &super::environ())
}

/// Runs the script over `input`, writing to `out`.
fn run(cmds: &[Cmd], st: &mut State, input: &mut Input, out: &mut Vec<u8>) -> End {
    let mut ps: Vec<u8>;
    let mut restart: Option<Vec<u8>> = None;
    loop {
        if let Some(p) = restart.take() {
            ps = p;
        } else {
            match input.next() {
                Some(l) => {
                    ps = l;
                    st.line += 1;
                }
                None => return End::Done,
            }
        }
        st.replaced = false;
        let mut pc = 0;
        let mut autoprint = !st.quiet;
        let mut quit: Option<i32> = None;
        let mut no_eol = input.no_eol && input.is_last();
        while pc < cmds.len() {
            let c = &cmds[pc];
            if matches!(c.kind, Kind::End | Kind::Label | Kind::Nop) {
                pc += 1;
                continue;
            }
            let last = input.is_last();
            let sel = selected(pc, c, st, &ps, last);
            if let Some(code) = st.fatal {
                return End::Quit(code);
            }
            if !sel {
                pc = match c.kind {
                    Kind::Block(end) => end + 1,
                    _ => pc + 1,
                };
                continue;
            }
            pc += 1;
            match &c.kind {
                Kind::Block(_) | Kind::End | Kind::Label | Kind::Nop => {}
                Kind::Subst {
                    re,
                    rep,
                    global,
                    nth,
                    print,
                    eval,
                    write,
                } => {
                    let Some(re) = st.re(re) else {
                        return End::Quit(st.fatal.unwrap_or(1));
                    };
                    if substitute(&re, rep, *global, *nth, &mut ps) {
                        st.replaced = true;
                        if *eval {
                            flush(st, out);
                            let mut o = shell_output(&ps);
                            if o.last() == Some(&b'\n') {
                                o.pop();
                            }
                            ps = o;
                        }
                        for _ in 0..*print {
                            emit(st, out, &ps, no_eol);
                        }
                        if let Some(d) = write {
                            write_to(st, out, *d, &ps);
                        }
                    }
                }
                Kind::Translate(map) => {
                    for b in &mut ps {
                        *b = map[usize::from(*b)];
                    }
                }
                Kind::Print => emit(st, out, &ps, no_eol),
                Kind::PrintFirst => {
                    let end = ps.iter().position(|&b| b == st.eol).unwrap_or(ps.len());
                    let first = ps[..end].to_vec();
                    emit(st, out, &first, no_eol && end == ps.len());
                }
                Kind::Delete => {
                    autoprint = false;
                    break;
                }
                Kind::DeleteFirst => {
                    autoprint = false;
                    if let Some(i) = ps.iter().position(|&b| b == st.eol) {
                        restart = Some(ps[i + 1..].to_vec());
                    }
                    break;
                }
                Kind::Next => {
                    if input.is_last() {
                        // No next line: GNU prints and ends.
                        pc = cmds.len();
                        if st.quiet {
                            autoprint = false;
                        }
                        quit = Some(0);
                        continue;
                    }
                    if !st.quiet {
                        emit(st, out, &ps, false);
                    }
                    flush_append(st, out);
                    ps = input.next().unwrap_or_default();
                    st.line += 1;
                    no_eol = input.no_eol && input.is_last();
                }
                Kind::NextAppend => {
                    if input.is_last() {
                        pc = cmds.len();
                        quit = Some(0);
                        continue;
                    }
                    flush_append(st, out);
                    ps.push(st.eol);
                    ps.extend_from_slice(&input.next().unwrap_or_default());
                    st.line += 1;
                    no_eol = input.no_eol && input.is_last();
                }
                Kind::Zap => ps.clear(),
                Kind::List(n) => {
                    let w = n.unwrap_or(st.line_len);
                    let t = list_text(&ps, w, st.eol);
                    put(st, out, &t);
                }
                Kind::Get => ps = st.hold.clone(),
                Kind::GetAppend => {
                    ps.push(st.eol);
                    ps.extend_from_slice(&st.hold);
                }
                Kind::Hold => st.hold = ps.clone(),
                Kind::HoldAppend => {
                    st.hold.push(st.eol);
                    st.hold.extend_from_slice(&ps);
                }
                Kind::Exchange => std::mem::swap(&mut ps, &mut st.hold),
                Kind::Quit(code, print) => {
                    if !*print {
                        autoprint = false;
                    }
                    quit = Some(*code);
                    break;
                }
                Kind::LineNo => {
                    let t = format!("{}\n", st.line);
                    put(st, out, t.as_bytes());
                }
                Kind::FileName => {
                    let name = if input.name == b"-" || input.name.is_empty() {
                        b"-".to_vec()
                    } else {
                        input.name.clone()
                    };
                    let mut t = name;
                    t.push(b'\n');
                    put(st, out, &t);
                }
                Kind::Append(t) => st.append.push(t.clone()),
                Kind::Insert(t) => put(st, out, t),
                Kind::Change(t) => {
                    // In a range, the text replaces the whole range.
                    let in_range = c.a2.is_some() && st.ranges[pc - 1].0;
                    if !in_range || c.negate {
                        put(st, out, t);
                    }
                    autoprint = false;
                    break;
                }
                Kind::ReadFile(f) => {
                    let data = if f == b"/dev/stdin" {
                        let mut d = Vec::new();
                        let _ = sys::read_to_end(0, &mut d);
                        Some(d)
                    } else {
                        std::fs::read(
                            <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(f),
                        )
                        .ok()
                    };
                    if let Some(mut d) = data
                        && !d.is_empty()
                    {
                        if d.last() != Some(&b'\n') {
                            d.push(b'\n');
                        }
                        st.append.push(d);
                    }
                }
                Kind::ReadLine(f) => {
                    let k = match st.rfiles.iter().position(|(n, _)| n == f) {
                        Some(k) => k,
                        None => {
                            let fd = if f == b"/dev/stdin" {
                                Ok(0)
                            } else {
                                sys::open(f, sys::OpenMode::Read)
                            };
                            let src = fd.ok().map(|fd| Source {
                                name: f.clone(),
                                fd,
                                buf: Vec::new(),
                                start: 0,
                                eof: false,
                            });
                            st.rfiles.push((f.clone(), src));
                            st.rfiles.len() - 1
                        }
                    };
                    let eol = st.eol;
                    if let Some(src) = st.rfiles[k].1.as_mut()
                        && let Ok(Some((mut l, _))) = src.record(eol)
                    {
                        l.push(b'\n');
                        st.append.push(l);
                    }
                }
                Kind::Write(d) => write_to(st, out, *d, &ps),
                Kind::WriteFirst(d) => {
                    let end = ps.iter().position(|&b| b == st.eol).unwrap_or(ps.len());
                    let first = ps[..end].to_vec();
                    write_to(st, out, *d, &first);
                }
                Kind::Exec(cmd) => {
                    flush(st, out);
                    match cmd {
                        Some(cmd) => {
                            let o = shell_output(cmd);
                            put(st, out, &o);
                        }
                        None => {
                            let mut o = shell_output(&ps);
                            if o.last() == Some(&b'\n') {
                                o.pop();
                            }
                            ps = o;
                        }
                    }
                }
                Kind::Branch(t) => pc = t.unwrap_or(cmds.len()),
                Kind::BranchIf(t, on) => {
                    if st.replaced == *on {
                        st.replaced = false;
                        pc = t.unwrap_or(cmds.len());
                    }
                }
            }
            if let Some(code) = st.fatal {
                return End::Quit(code);
            }
        }
        if autoprint {
            emit(st, out, &ps, no_eol);
        }
        flush_append(st, out);
        if st.unbuffered || out.len() > 1 << 16 {
            flush(st, out);
        }
        if let Some(code) = st.fatal.or(quit) {
            return End::Quit(code);
        }
    }
}

/// The `l` command's view of the pattern space: escapes, octal for
/// other unprintable bytes, lines folded to `width` (0: not folded), a
/// final `$`.
fn list_text(ps: &[u8], width: usize, eol: u8) -> Vec<u8> {
    let mut out = Vec::new();
    let mut col = 0;
    for &b in ps {
        let piece = match b {
            b'\\' => b"\\\\".to_vec(),
            7 => b"\\a".to_vec(),
            8 => b"\\b".to_vec(),
            b'\t' => b"\\t".to_vec(),
            b'\n' => b"\\n".to_vec(),
            11 => b"\\v".to_vec(),
            12 => b"\\f".to_vec(),
            b'\r' => b"\\r".to_vec(),
            32..=126 => vec![b],
            _ => format!("\\{b:03o}").into_bytes(),
        };
        if width > 0 && col + piece.len() > width - 1 {
            out.extend_from_slice(b"\\\n");
            col = 0;
        }
        col += piece.len();
        out.extend_from_slice(&piece);
    }
    out.extend_from_slice(b"$");
    out.push(eol);
    out
}

fn flush_append(st: &mut State, out: &mut Vec<u8>) {
    for t in std::mem::take(&mut st.append) {
        put(st, out, &t);
    }
}

const USAGE: &str = "Usage: sed [OPTION]... {script-only-if-no-other-script} [input-file]...

  -n, --quiet, --silent
                 suppress automatic printing of pattern space
      --debug
                 annotate program execution
  -e script, --expression=script
                 add the script to the commands to be executed
  -f script-file, --file=script-file
                 add the contents of script-file to the commands to be executed
  --follow-symlinks
                 follow symlinks when processing in place
  -i[SUFFIX], --in-place[=SUFFIX]
                 edit files in place (makes backup if SUFFIX supplied)
  -l N, --line-length=N
                 specify the desired line-wrap length for the 'l' command
  --posix
                 disable all GNU extensions.
  -E, -r, --regexp-extended
                 use extended regular expressions in the script
                 (for portability use POSIX -E).
  -s, --separate
                 consider files as separate rather than as a single,
                 continuous long stream.
      --sandbox
                 operate in sandbox mode (disable e/r/w commands).
  -u, --unbuffered
                 load minimal amounts of data from the input files and flush
                 the output buffers more often
  -z, --null-data
                 separate lines by NUL characters
      --help     display this help and exit
      --version  output version information and exit

If no -e, --expression, -f, or --file option is given, then the first
non-option argument is taken as the sed script to interpret.  All
remaining arguments are names of input files; if no input files are
specified, then the standard input is read.

";

/// Where a piece of the script came from, for error messages.
enum Origin {
    Expr(usize),
    File(Vec<u8>),
}

/// The backup name for `-i SUFFIX`: `*` stands for the file's name.
fn backup_name(file: &[u8], suffix: &[u8]) -> Vec<u8> {
    if !suffix.contains(&b'*') {
        let mut b = file.to_vec();
        b.extend_from_slice(suffix);
        return b;
    }
    let (dir, name) = match file.iter().rposition(|&c| c == b'/') {
        Some(i) => (&file[..=i], &file[i + 1..]),
        None => (&b""[..], file),
    };
    let mut b = Vec::new();
    for &c in suffix {
        if c == b'*' {
            b.extend_from_slice(name);
        } else {
            b.push(c);
        }
    }
    if b.contains(&b'/') {
        b
    } else {
        let mut full = dir.to_vec();
        full.extend_from_slice(&b);
        full
    }
}

/// `sed [-nEsuz] [-i[SUFFIX]] [-l N] {SCRIPT | -e SCRIPT... | -f FILE...} [FILE]...`
pub fn sed(argv: &[Vec<u8>]) -> i32 {
    use super::HasArg::{No, Optional, Yes};
    const LONG: &[super::LongOpt] = &[
        ("quiet", b'n', No),
        ("silent", b'n', No),
        ("debug", 0x80, No),
        ("expression", b'e', Yes),
        ("file", b'f', Yes),
        ("follow-symlinks", 0x81, No),
        ("in-place", b'i', Optional),
        ("line-length", b'l', Yes),
        ("null-data", b'z', No),
        ("zero-terminated", b'z', No),
        ("posix", 0x82, No),
        ("regexp-extended", b'E', No),
        ("separate", b's', No),
        ("sandbox", 0x83, No),
        ("unbuffered", b'u', No),
        ("binary", b'b', No),
        ("help", 0x84, No),
        ("version", 0x85, No),
    ];
    // GNU prints its usage after an option error.
    let mut quiet_errors = Vec::new();
    let parsed = {
        let r = super::getopt("sed", argv, "bnrsuEe:f:l:i::z", LONG, false);
        if r.is_none() {
            quiet_errors.push(());
        }
        r
    };
    let Some((opts, mut files)) = parsed else {
        let _ = sys::write_all(2, USAGE.as_bytes());
        return 1;
    };
    let mut pieces: Vec<(Vec<u8>, Origin)> = Vec::new();
    let (mut quiet, mut ere, mut separate, mut zero, mut posix, mut sandbox, mut unbuffered) =
        (false, false, false, false, false, false, false);
    let mut in_place: Option<Vec<u8>> = None;
    let mut follow_symlinks = false;
    let mut line_len = getenv(b"COLS")
        .and_then(|c| super::number::<usize>(&c))
        .map_or(70, |c| c.saturating_sub(1).max(1));
    let mut nexpr = 0;
    for (c, v) in &opts {
        let v = v.clone().unwrap_or_default();
        match c {
            b'n' => quiet = true,
            b'E' | b'r' => ere = true,
            b's' => separate = true,
            b'z' => zero = true,
            b'u' => unbuffered = true,
            0x81 => follow_symlinks = true,
            0x82 => posix = true,
            0x83 => sandbox = true,
            b'i' => {
                in_place = Some(v);
                separate = true;
            }
            b'l' => match super::number::<usize>(&v) {
                Some(n) => line_len = n,
                None => {
                    err("sed", format!("invalid line length: {}", quote(&v)));
                    return 1;
                }
            },
            b'e' => {
                nexpr += 1;
                pieces.push((v, Origin::Expr(nexpr)));
            }
            b'f' => {
                let Some(mut d) = super::read_input("sed", &v) else {
                    return 1;
                };
                if d.ends_with(b"\n") {
                    d.pop();
                }
                pieces.push((d, Origin::File(v)));
            }
            0x84 => {
                let mut t = USAGE.to_string();
                t.push_str("azsh's built-in sed.\n");
                return i32::from(sys::write_all(1, t.as_bytes()).is_err());
            }
            0x85 => return super::version("sed"),
            _ => {}
        }
    }
    if pieces.is_empty() {
        if files.is_empty() {
            let _ = sys::write_all(2, USAGE.as_bytes());
            return 1;
        }
        pieces.push((files.remove(0), Origin::Expr(1)));
    }
    // `#n` alone on the first line is -n.
    let first = &pieces[0].0;
    if first.starts_with(b"#n") && matches!(first.get(2), None | Some(b'\n')) {
        quiet = true;
    }
    // The pieces make one script, a newline between them.
    let mut script = Vec::new();
    let mut starts = Vec::new();
    for (k, (p, _)) in pieces.iter().enumerate() {
        if k > 0 {
            script.push(b'\n');
        }
        starts.push(script.len());
        script.extend_from_slice(p);
    }
    let mut p = Parser {
        s: &script,
        i: 0,
        ere,
        posix,
        sandbox,
        wfiles: Vec::new(),
    };
    let cmds = match p.script() {
        Ok(c) => c,
        Err(e) => {
            if e.pos == usize::MAX {
                err("sed", e.msg);
                return e.status;
            }
            // Which piece, and where in it.
            let k = starts.iter().rposition(|&s| s < e.pos.max(1)).unwrap_or(0);
            let pos = if e.pos == 0 { 0 } else { e.pos - starts[k] };
            match &pieces[k].1 {
                Origin::Expr(n) => {
                    err("sed", format!("-e expression #{n}, char {pos}: {}", e.msg));
                }
                Origin::File(f) => {
                    let line = pieces[k].0[..pos.min(pieces[k].0.len())]
                        .iter()
                        .filter(|&&b| b == b'\n')
                        .count()
                        + 1;
                    err(
                        "sed",
                        format!("file {} line {line}: {}", String::from_utf8_lossy(f), e.msg),
                    );
                }
            }
            return e.status;
        }
    };
    let eol = if zero { 0 } else { b'\n' };
    let mut st = State {
        hold: Vec::new(),
        line: 0,
        quiet,
        ranges: vec![(false, 0); cmds.len()],
        append: Vec::new(),
        replaced: false,
        eol,
        last_re: None,
        wfiles: std::mem::take(&mut p.wfiles),
        rfiles: Vec::new(),
        line_len,
        unbuffered,
        out_fd: 1,
        fatal: None,
        pending_eol: false,
    };
    let mut status = sed_files(
        &cmds,
        &mut st,
        files,
        separate,
        in_place.as_deref(),
        follow_symlinks,
    );
    for (path, fd) in &st.wfiles {
        if *fd > 2
            && let Err(e) = sys::close_checked(*fd)
        {
            err(
                "sed",
                format!(
                    "couldn't close {}: {}",
                    String::from_utf8_lossy(path),
                    sys::strerror(e)
                ),
            );
            status = 4;
        }
    }
    status
}

/// Resolve the final symlink one component at a time. Relative link targets
/// are interpreted from the link's own directory. Keep relative names for F
/// and the backup template.
fn follow_links(mut path: Vec<u8>) -> Result<Vec<u8>, sys::Error> {
    for _ in 0..=40 {
        if !fs::symlink_metadata(&path[..])?.is_symlink() {
            return Ok(path);
        }
        let target = fs::read_link_vec(&path[..])?;
        let dir_end = path.iter().rposition(|&c| c == b'/').map_or(0, |i| i + 1);
        path.truncate(if target.starts_with(b"/") { 0 } else { dir_end });
        path.extend_from_slice(&target);
    }
    Err(sys::Error::from_raw_os_error(40)) // ELOOP
}

/// Runs the script over the files: as one stream, or one at a time
/// (`-s`, `-i`: then line numbers, ranges and the hold space start
/// afresh for each).
fn sed_files(
    cmds: &[Cmd],
    st: &mut State,
    mut files: Vec<Vec<u8>>,
    separate: bool,
    in_place: Option<&[u8]>,
    follow_symlinks: bool,
) -> i32 {
    if files.is_empty() {
        if in_place.is_some() {
            err("sed", "no input files");
            return 4;
        }
        files.push(b"-".to_vec());
    }
    let mut out = Vec::new();
    if !separate {
        let mut input = Input::new(files, st.eol);
        let end = run(cmds, st, &mut input, &mut out);
        flush(st, &mut out);
        return st.fatal.unwrap_or(match end {
            End::Quit(code) => code,
            End::Done => input.status,
        });
    }
    let mut status = 0;
    for mut f in files {
        st.line = 0;
        st.ranges.fill((false, 0));
        st.hold.clear();
        let mut tmp = None;
        if let Some(suffix) = in_place {
            if f == b"-" {
                err("sed", "couldn't edit -: not a regular file");
                status = 4;
                continue;
            }
            if follow_symlinks {
                f = match follow_links(f.clone()) {
                    Ok(path) => path,
                    Err(e) => {
                        err(
                            "sed",
                            format!(
                                "couldn't readlink {}: {}",
                                String::from_utf8_lossy(&f),
                                sys::strerror(e)
                            ),
                        );
                        return 4;
                    }
                };
            }
            let meta = match fs::metadata(&f[..]) {
                Ok(m) => m,
                Err(e) => {
                    err(
                        "sed",
                        format!(
                            "can't read {}: {}",
                            String::from_utf8_lossy(&f),
                            sys::strerror(e)
                        ),
                    );
                    status = status.max(2);
                    continue;
                }
            };
            if !meta.is_file() {
                err(
                    "sed",
                    format!(
                        "couldn't edit {}: not a regular file",
                        String::from_utf8_lossy(&f)
                    ),
                );
                status = 4;
                continue;
            }
            let backup = (!suffix.is_empty() && suffix != b"*").then(|| backup_name(&f, suffix));
            match super::fs::PendingFile::create(&f, backup.as_deref()) {
                Ok((t, fd)) => {
                    st.out_fd = fd;
                    st.pending_eol = false;
                    tmp = Some((t, meta, backup));
                }
                Err(e) => {
                    err(
                        "sed",
                        format!(
                            "couldn't open temporary file for {}: {}",
                            String::from_utf8_lossy(&f),
                            sys::strerror(e)
                        ),
                    );
                    return 4;
                }
            }
        }
        let mut input = Input::new(vec![f.clone()], st.eol);
        let end = run(cmds, st, &mut input, &mut out);
        flush(st, &mut out);
        status = status.max(input.status);
        if let Some((t, meta, backup)) = tmp {
            let fd = std::mem::replace(&mut st.out_fd, 1);
            if let Err(e) = sys::close_checked(fd) {
                err(
                    "sed",
                    format!("couldn't close temporary file: {}", sys::strerror(e)),
                );
                return 4;
            }
            // A deliberate q, even with a nonzero status, saves the edited
            // prefix. A failed command, read, or write must discard it.
            if st.fatal.is_none() && input.status == 0 {
                let _ = fs::unix::chown(&t.0[..], Some(meta.uid()), Some(meta.gid()));
                let perms = fs::Permissions::from_mode(meta.raw_mode() & 0o7777);
                if let Err(e) = fs::set_permissions(&t.0[..], perms) {
                    err(
                        "sed",
                        format!("couldn't set permissions: {}", sys::strerror(e)),
                    );
                    return 4;
                }
                if !t.replace("sed", &f, backup.as_deref()) {
                    return 4;
                }
            }
        }
        if let Some(code) = st.fatal {
            return code;
        }
        if let End::Quit(code) = end {
            return code;
        }
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sed_str(script: &str, input: &str, quiet: bool) -> String {
        let mut p = Parser {
            s: script.as_bytes(),
            i: 0,
            ere: false,
            posix: false,
            sandbox: false,
            wfiles: Vec::new(),
        };
        let cmds = p.script().ok().unwrap();
        let mut st = State {
            hold: Vec::new(),
            line: 0,
            quiet,
            ranges: vec![(false, 0); cmds.len()],
            append: Vec::new(),
            replaced: false,
            eol: b'\n',
            last_re: None,
            wfiles: Vec::new(),
            rfiles: Vec::new(),
            line_len: 70,
            unbuffered: false,
            out_fd: 1,
            fatal: None,
            pending_eol: false,
        };
        let (r, w) = sys::pipe().unwrap();
        let _ = sys::write_all(w, input.as_bytes());
        sys::close(w);
        let mut input = Input::new(Vec::new(), b'\n');
        input.cur = Some(Source {
            name: b"-".to_vec(),
            fd: r,
            buf: Vec::new(),
            start: 0,
            eof: false,
        });
        let mut out = Vec::new();
        // `run` closes `r` at end of input: closing it again here could
        // close a descriptor another test thread has just opened.
        run(&cmds, &mut st, &mut input, &mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn commands() {
        let n = "one\ntwo\nthree\nfour\nfive\n";
        assert_eq!(
            sed_str("s/o/0/g", n, false),
            "0ne\ntw0\nthree\nf0ur\nfive\n"
        );
        assert_eq!(sed_str("2,4d", n, false), "one\nfive\n");
        assert_eq!(sed_str("/two/,/four/d", n, false), "one\nfive\n");
        assert_eq!(
            sed_str("$!N;s/\\n/ /", n, false),
            "one two\nthree four\nfive\n"
        );
        assert_eq!(sed_str("h;n;G;p", n, true), "two\none\nfour\nthree\n");
        assert_eq!(sed_str("0,/o/d", n, false), "two\nthree\nfour\nfive\n");
        assert_eq!(sed_str("1~2p", n, true), "one\nthree\nfive\n");
        assert_eq!(sed_str("s/x*/-/g", "abc\n", false), "-a-b-c-\n");
        assert_eq!(sed_str("s/\\(o\\)\\(n\\)/\\2\\1/", "one\n", false), "noe\n");
        assert_eq!(sed_str("s/\\w\\+/\\u&/g", "ab cd\n", false), "Ab Cd\n");
        assert_eq!(
            sed_str(":a;s/^.\\{1,4\\}$/ &/;ta", "ab\n", false),
            "   ab\n"
        );
        assert_eq!(sed_str("N;s/^c/X/M", "ab\ncd\n", false), "ab\nXd\n");
        assert_eq!(sed_str("y/abc/\\n\\t\\\\/", "abc\n", false), "\n\t\\\n");
    }

    #[test]
    fn backups() {
        assert_eq!(backup_name(b"d/f", b".bak"), b"d/f.bak");
        assert_eq!(backup_name(b"d/f", b"old_*"), b"d/old_f");
        assert_eq!(backup_name(b"d/f", b"bk/*.orig"), b"bk/f.orig");
    }
}
