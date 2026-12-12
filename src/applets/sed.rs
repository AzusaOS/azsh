//! `sed`: the commands `s y p P d D n N g G h H x q Q = a i c r b t T :`,
//! blocks `{ }`, `!`; addresses by line number, `$`, `/regex/`,
//! `\cregexc`, `first~step`, ranges `a,b`, `a,+N`, `a,~N`, `0,/re/`;
//! options `-n -e -f -E/-r -i[SUFFIX] -s -z`, as GNU sed. Regular
//! expressions are basic unless `-E`.

use super::{err, fail, read_input};
use crate::regex::Regex;
use crate::sys;
use std::rc::Rc;

#[derive(Clone)]
enum Addr {
    Line(usize),
    Last,
    Re(Rc<Regex>),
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

enum Kind {
    Block(usize),
    End,
    Subst {
        re: Rc<Regex>,
        rep: Vec<Rep>,
        global: bool,
        nth: usize,
        print: bool,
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
    Branch(Option<usize>),
    BranchIf(Option<usize>, bool),
    Label,
    Zap,
    List,
}

struct Cmd {
    a1: Option<Addr>,
    a2: Option<Addr2>,
    negate: bool,
    kind: Kind,
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    ere: bool,
    last_re: Option<Rc<Regex>>,
}

fn is_blank(c: u8) -> bool {
    c == b' ' || c == b'\t'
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
    /// `d`; `\n` stays as written unless `newline_escape`.
    fn delimited(&mut self, d: u8, regex: bool) -> Result<Vec<u8>, String> {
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
                out.push(c);
                continue;
            }
            if c == b'\\' {
                let Some(n) = self.peek() else {
                    out.push(c);
                    break;
                };
                self.i += 1;
                if n == d {
                    out.push(d);
                } else if (n == b'n' && regex) || n == b'\n' {
                    out.push(b'\n');
                } else {
                    out.push(b'\\');
                    out.push(n);
                }
                continue;
            }
            if c == d {
                return Ok(out);
            }
            if c == b'\n' && regex {
                break;
            }
            out.push(c);
        }
        Err("unterminated address regex".to_string())
    }

    fn regex(&mut self, pat: Vec<u8>, icase: bool) -> Result<Rc<Regex>, String> {
        if pat.is_empty() {
            return self
                .last_re
                .clone()
                .ok_or_else(|| "no previous regular expression".to_string());
        }
        let mut p = pat;
        // `\t` is a tab here, as GNU sed.
        let mut k = 0;
        while k + 1 < p.len() {
            if p[k] == b'\\' && p[k + 1] == b't' {
                p.splice(k..k + 2, *b"\t");
            } else if p[k] == b'\\' {
                k += 1;
            }
            k += 1;
        }
        let ere = if self.ere {
            p
        } else {
            super::grep::bre_to_ere(&p)
        };
        let re = Rc::new(Regex::new(&ere, icase)?);
        self.last_re = Some(re.clone());
        Ok(re)
    }

    fn address(&mut self) -> Result<Option<Addr>, String> {
        match self.peek() {
            Some(b'$') => {
                self.i += 1;
                Ok(Some(Addr::Last))
            }
            Some(c) if c.is_ascii_digit() => {
                let n = self.number().ok_or("invalid line number")?;
                if self.peek() == Some(b'~') {
                    self.i += 1;
                    let step = self.number().unwrap_or(0);
                    return Ok(Some(Addr::Step(n, step)));
                }
                Ok(Some(if n == 0 { Addr::Zero } else { Addr::Line(n) }))
            }
            Some(b'/') | Some(b'\\') => {
                let d = if self.peek() == Some(b'\\') {
                    self.i += 1;
                    let d = self.peek().ok_or("unexpected end")?;
                    self.i += 1;
                    d
                } else {
                    self.i += 1;
                    b'/'
                };
                let pat = self.delimited(d, true)?;
                let mut icase = false;
                while matches!(self.peek(), Some(b'I' | b'M')) {
                    icase |= self.peek() == Some(b'I');
                    self.i += 1;
                }
                Ok(Some(Addr::Re(self.regex(pat, icase)?)))
            }
            _ => Ok(None),
        }
    }

    /// The text of `a`, `i`, `c`: `a\` then lines, or `a text`
    /// (one-liner); a backslash at the end of a line continues it.
    fn text(&mut self) -> Vec<u8> {
        self.skip_blanks();
        if self.peek() == Some(b'\\') {
            self.i += 1;
            if self.peek() == Some(b'\n') {
                self.i += 1;
            }
        }
        let mut out = Vec::new();
        while let Some(c) = self.peek() {
            self.i += 1;
            if c == b'\\' {
                if let Some(n) = self.peek() {
                    self.i += 1;
                    out.push(n);
                }
                continue;
            }
            if c == b'\n' {
                break;
            }
            out.push(c);
        }
        out
    }

    fn label(&mut self) -> Vec<u8> {
        self.skip_blanks();
        let start = self.i;
        while self.peek().is_some_and(|c| c != b'\n' && c != b';') {
            self.i += 1;
        }
        self.s[start..self.i].trim_ascii_end().to_vec()
    }

    fn replacement(&mut self, d: u8) -> Result<Vec<Rep>, String> {
        let mut out = Vec::new();
        let mut text = Vec::new();
        loop {
            let Some(c) = self.peek() else {
                return Err("unterminated `s' command".into());
            };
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
                    let Some(n) = self.peek() else {
                        return Err("unterminated `s' command".into());
                    };
                    self.i += 1;
                    match n {
                        b'0'..=b'9' => {
                            if !text.is_empty() {
                                out.push(Rep::Text(std::mem::take(&mut text)));
                            }
                            out.push(Rep::Group(usize::from(n - b'0')));
                        }
                        b'U' | b'L' | b'E' | b'u' | b'l' => {
                            if !text.is_empty() {
                                out.push(Rep::Text(std::mem::take(&mut text)));
                            }
                            out.push(Rep::Case(n));
                        }
                        b'n' => text.push(b'\n'),
                        b't' => text.push(b'\t'),
                        b'r' => text.push(b'\r'),
                        other => text.push(other),
                    }
                }
                other => text.push(other),
            }
        }
        if !text.is_empty() {
            out.push(Rep::Text(text));
        }
        Ok(out)
    }

    /// Parses the script: commands, with `{`/`}` and labels resolved.
    fn script(&mut self) -> Result<Vec<Cmd>, String> {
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
            let Some(_) = self.peek() else {
                break;
            };
            if self.peek() == Some(b'#') {
                while self.peek().is_some_and(|c| c != b'\n') {
                    self.i += 1;
                }
                continue;
            }
            let a1 = self.address()?;
            let mut a2 = None;
            if a1.is_some() && self.peek() == Some(b',') {
                self.i += 1;
                self.skip_blanks();
                a2 = Some(match self.peek() {
                    Some(b'+') => {
                        self.i += 1;
                        Addr2::Plus(self.number().ok_or("expected number")?)
                    }
                    Some(b'~') => {
                        self.i += 1;
                        Addr2::Mult(self.number().ok_or("expected number")?)
                    }
                    _ => Addr2::At(self.address()?.ok_or("unexpected `,'")?),
                });
            }
            self.skip_blanks();
            let mut negate = false;
            while self.peek() == Some(b'!') {
                negate = true;
                self.i += 1;
                self.skip_blanks();
            }
            let Some(c) = self.peek() else {
                return Err("missing command".into());
            };
            self.i += 1;
            let kind = match c {
                b'{' => {
                    open.push(cmds.len());
                    Kind::Block(0)
                }
                b'}' => {
                    let Some(o) = open.pop() else {
                        return Err("unexpected `}'".into());
                    };
                    let here = cmds.len();
                    cmds[o].kind = Kind::Block(here);
                    Kind::End
                }
                b's' => {
                    let d = self.peek().ok_or("unterminated `s' command")?;
                    self.i += 1;
                    let pat = self
                        .delimited(d, true)
                        .map_err(|_| "unterminated `s' command".to_string())?;
                    let rep = self.replacement(d)?;
                    let (mut global, mut nth, mut print, mut icase) = (false, 1, false, false);
                    loop {
                        match self.peek() {
                            Some(b'g') => global = true,
                            Some(b'p') => print = true,
                            Some(b'i' | b'I') => icase = true,
                            Some(b'm' | b'M' | b'e') => {}
                            Some(c) if c.is_ascii_digit() => {
                                nth = self.number().unwrap_or(1).max(1);
                                continue;
                            }
                            _ => break,
                        }
                        self.i += 1;
                    }
                    Kind::Subst {
                        re: self.regex(pat, icase)?,
                        rep,
                        global,
                        nth,
                        print,
                    }
                }
                b'y' => {
                    let d = self.peek().ok_or("unterminated `y' command")?;
                    self.i += 1;
                    let a = self.delimited(d, false)?;
                    let b = self.delimited(d, false)?;
                    let unesc = |v: Vec<u8>| -> Vec<u8> {
                        let mut out = Vec::new();
                        let mut k = 0;
                        while k < v.len() {
                            if v[k] == b'\\' && k + 1 < v.len() {
                                out.push(match v[k + 1] {
                                    b'n' => b'\n',
                                    b't' => b'\t',
                                    o => o,
                                });
                                k += 2;
                            } else {
                                out.push(v[k]);
                                k += 1;
                            }
                        }
                        out
                    };
                    let (a, b) = (unesc(a), unesc(b));
                    if a.len() != b.len() {
                        return Err("strings for `y' command are different lengths".into());
                    }
                    let mut map: [u8; 256] = std::array::from_fn(|i| i as u8);
                    for (x, y) in a.iter().zip(&b) {
                        map[usize::from(*x)] = *y;
                    }
                    Kind::Translate(Box::new(map))
                }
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
                b'=' => Kind::LineNo,
                b'q' | b'Q' => {
                    self.skip_blanks();
                    let code = self.number().unwrap_or(0) as i32;
                    Kind::Quit(code, c == b'q')
                }
                b'a' => Kind::Append(self.text()),
                b'i' => Kind::Insert(self.text()),
                b'c' => Kind::Change(self.text()),
                b'r' => Kind::ReadFile(self.label()),
                b':' => {
                    let l = self.label();
                    if l.is_empty() {
                        return Err("\":\" lacks a label".into());
                    }
                    labels.push((l, cmds.len()));
                    Kind::Label
                }
                b'b' | b't' | b'T' => {
                    let l = self.label();
                    if !l.is_empty() {
                        jumps.push((cmds.len(), l));
                    }
                    match c {
                        b'b' => Kind::Branch(None),
                        _ => Kind::BranchIf(None, c == b't'),
                    }
                }
                b'z' => Kind::Zap,
                b'l' => Kind::List,
                b'w' | b'W' | b'e' | b'F' => {
                    return Err(format!("unsupported command {}", c as char));
                }
                other => return Err(format!("unknown command: `{}'", other as char)),
            };
            cmds.push(Cmd {
                a1,
                a2,
                negate,
                kind,
            });
            self.skip_blanks();
            if self.peek() == Some(b'}') {
                continue;
            }
            match self.peek() {
                None | Some(b'\n' | b';' | b'#') => {}
                Some(_) if matches!(cmds.last().map(|c| &c.kind), Some(Kind::Block(_))) => {}
                Some(c) => return Err(format!("extra characters after command ({})", c as char)),
            }
        }
        if !open.is_empty() {
            return Err("unmatched `{'".into());
        }
        for (at, l) in jumps {
            let Some(&(_, target)) = labels.iter().find(|(n, _)| *n == l) else {
                return Err(format!(
                    "can't find label for jump to '{}'",
                    String::from_utf8_lossy(&l)
                ));
            };
            match &mut cmds[at].kind {
                Kind::Branch(t) | Kind::BranchIf(t, _) => *t = Some(target),
                _ => {}
            }
        }
        Ok(cmds)
    }
}

/// The input: lines of every file in turn (or of one, with `-s`/`-i`).
struct Input {
    lines: Vec<Vec<u8>>,
    pos: usize,
    /// Whether the last line had no newline.
    no_eol: bool,
}

impl Input {
    fn next(&mut self) -> Option<Vec<u8>> {
        let l = self.lines.get(self.pos)?.clone();
        self.pos += 1;
        Some(l)
    }

    fn is_last(&self) -> bool {
        self.pos >= self.lines.len()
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
    /// Something was appended after the last line: it keeps its newline.
    force_eol: bool,
}

fn addr_matches(a: &Addr, st: &State, ps: &[u8], last: bool) -> bool {
    match a {
        Addr::Line(n) => st.line == *n,
        Addr::Last => last,
        Addr::Re(r) => r.is_match(ps),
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
                    Addr2::At(Addr::Line(n)) => st.line >= *n,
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
    /// Go on with the next line.
    Next,
    /// Stop: the exit status.
    Quit(i32),
}

fn emit_line(out: &mut Vec<u8>, l: &[u8], eol: u8) {
    out.extend_from_slice(l);
    out.push(eol);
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
                None => return End::Next,
            }
        }
        st.replaced = false;
        let mut pc = 0;
        let mut autoprint = !st.quiet;
        let mut quit: Option<i32> = None;
        while pc < cmds.len() {
            let c = &cmds[pc];
            let last = input.is_last();
            if matches!(c.kind, Kind::End | Kind::Label) {
                pc += 1;
                continue;
            }
            if !selected(pc, c, st, &ps, last) {
                pc = match c.kind {
                    Kind::Block(end) => end + 1,
                    _ => pc + 1,
                };
                continue;
            }
            pc += 1;
            match &c.kind {
                Kind::Block(_) | Kind::End | Kind::Label => {}
                Kind::Subst {
                    re,
                    rep,
                    global,
                    nth,
                    print,
                } => {
                    if substitute(re, rep, *global, *nth, &mut ps) {
                        st.replaced = true;
                        if *print {
                            emit_line(out, &ps, st.eol);
                        }
                    }
                }
                Kind::Translate(map) => {
                    for b in &mut ps {
                        *b = map[usize::from(*b)];
                    }
                }
                Kind::Print => emit_line(out, &ps, st.eol),
                Kind::PrintFirst => {
                    let end = ps.iter().position(|&b| b == b'\n').unwrap_or(ps.len());
                    emit_line(out, &ps[..end], st.eol);
                }
                Kind::Delete => {
                    autoprint = false;
                    break;
                }
                Kind::DeleteFirst => {
                    if let Some(i) = ps.iter().position(|&b| b == b'\n') {
                        restart = Some(ps[i + 1..].to_vec());
                        autoprint = false;
                        break;
                    }
                    autoprint = false;
                    break;
                }
                Kind::Next => {
                    if input.is_last() {
                        // No next line: end as at the end of the script.
                        pc = cmds.len();
                        quit = Some(0);
                        continue;
                    }
                    if !st.quiet {
                        emit_line(out, &ps, st.eol);
                    }
                    flush_append(st, out);
                    ps = input.next().unwrap_or_default();
                    st.line += 1;
                }
                Kind::NextAppend => {
                    if input.is_last() {
                        pc = cmds.len();
                        quit = Some(0);
                        continue;
                    }
                    flush_append(st, out);
                    ps.push(b'\n');
                    ps.extend_from_slice(&input.next().unwrap_or_default());
                    st.line += 1;
                }
                Kind::Zap => ps.clear(),
                Kind::List => out.extend_from_slice(&list_text(&ps)),
                Kind::Get => ps = st.hold.clone(),
                Kind::GetAppend => {
                    ps.push(b'\n');
                    ps.extend_from_slice(&st.hold);
                }
                Kind::Hold => st.hold = ps.clone(),
                Kind::HoldAppend => {
                    st.hold.push(b'\n');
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
                Kind::LineNo => out.extend_from_slice(format!("{}\n", st.line).as_bytes()),
                Kind::Append(t) => {
                    let mut t = t.clone();
                    if t.is_empty() {
                        // `$a\` only ends the output with a newline.
                        st.force_eol = true;
                    } else {
                        t.push(b'\n');
                    }
                    st.append.push(t);
                }
                Kind::Insert(t) => {
                    out.extend_from_slice(t);
                    out.push(b'\n');
                }
                Kind::Change(t) => {
                    // In a range, the text replaces the whole range.
                    let in_range = c.a2.is_some() && st.ranges[pc - 1].0;
                    if !in_range || c.negate {
                        out.extend_from_slice(t);
                        out.push(b'\n');
                    }
                    autoprint = false;
                    break;
                }
                Kind::ReadFile(f) => {
                    if let Ok(d) = std::fs::read(
                        <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(f),
                    ) {
                        st.append.push(d);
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
        }
        if autoprint {
            emit_line(out, &ps, st.eol);
        }
        flush_append(st, out);
        if let Some(code) = quit {
            return End::Quit(code);
        }
    }
}

/// The `l` command's view of the pattern space: escapes, octal for
/// other unprintable bytes, lines folded at 70 columns, a final `$`.
fn list_text(ps: &[u8]) -> Vec<u8> {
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
        if col + piece.len() > 69 {
            out.extend_from_slice(b"\\\n");
            col = 0;
        }
        col += piece.len();
        out.extend_from_slice(&piece);
    }
    out.extend_from_slice(b"$\n");
    out
}

fn flush_append(st: &mut State, out: &mut Vec<u8>) {
    for t in st.append.drain(..) {
        out.extend_from_slice(&t);
    }
}

/// `sed [-n] [-E] [-s] [-i[SUFFIX]] [-z] {SCRIPT | -e SCRIPT... | -f FILE}
/// [FILE]...`
pub fn sed(argv: &[Vec<u8>]) -> i32 {
    let mut scripts: Vec<Vec<u8>> = Vec::new();
    let mut quiet = false;
    let mut ere = false;
    let mut separate = false;
    let mut in_place: Option<Vec<u8>> = None;
    let mut zero = false;
    let mut files = Vec::new();
    let mut i = 1;
    let mut only_files = false;
    while i < argv.len() {
        let a = &argv[i];
        i += 1;
        if only_files || a.len() < 2 || a[0] != b'-' {
            files.push(a.clone());
            continue;
        }
        if let Some(long) = a.strip_prefix(b"--") {
            match long {
                b"" => only_files = true,
                b"quiet" | b"silent" => quiet = true,
                b"regexp-extended" => ere = true,
                b"separate" => separate = true,
                b"null-data" => zero = true,
                b"posix" | b"debug" | b"sandbox" | b"follow-symlinks" => {}
                _ if long.starts_with(b"expression=") => scripts.push(long[11..].to_vec()),
                _ if long.starts_with(b"in-place") => {
                    in_place = Some(long.strip_prefix(b"in-place=").unwrap_or(b"").to_vec());
                }
                _ => {
                    err(
                        "sed",
                        format!("unknown option -- '{}'", String::from_utf8_lossy(long)),
                    );
                    return 1;
                }
            }
            continue;
        }
        let mut j = 1;
        while j < a.len() {
            let c = a[j];
            j += 1;
            match c {
                b'n' => quiet = true,
                b'E' | b'r' => ere = true,
                b's' => separate = true,
                b'z' => zero = true,
                b'u' => {}
                b'i' => {
                    in_place = Some(a[j..].to_vec());
                    break;
                }
                b'e' | b'f' => {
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
                            "sed",
                            format!("option requires an argument -- '{}'", c as char),
                        );
                        return 1;
                    };
                    if c == b'e' {
                        scripts.push(v);
                    } else {
                        let Some(mut d) = read_input("sed", &v) else {
                            return 1;
                        };
                        if d.ends_with(b"\n") {
                            d.pop();
                        }
                        scripts.push(d);
                    }
                }
                _ => {
                    err("sed", format!("invalid option -- '{}'", c as char));
                    return 1;
                }
            }
        }
    }
    if scripts.is_empty() {
        if files.is_empty() {
            err("sed", "no script specified");
            return 1;
        }
        scripts.push(files.remove(0));
    }
    let script = scripts.join(&b'\n');
    let mut p = Parser {
        s: &script,
        i: 0,
        ere,
        last_re: None,
    };
    let cmds = match p.script() {
        Ok(c) => c,
        Err(e) if e.starts_with("can't find label") => {
            err("sed", e);
            return 4;
        }
        Err(e) => {
            err("sed", format!("-e expression #1, char {}: {e}", p.i));
            return 1;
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
        force_eol: false,
    };
    if files.is_empty() {
        if in_place.is_some() {
            err("sed", "no input files");
            return 1;
        }
        files.push(b"-".to_vec());
    }
    let read = |f: &[u8]| -> Option<(Vec<Vec<u8>>, bool)> {
        let d = if f == b"-" {
            read_input("sed", f)?
        } else {
            match std::fs::read(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(f)) {
                Ok(d) => d,
                Err(e) => {
                    let e = sys::Error::from_raw_os_error(e.raw_os_error().unwrap_or(0));
                    err(
                        "sed",
                        format!(
                            "can't read {}: {}",
                            String::from_utf8_lossy(f),
                            sys::strerror(e)
                        ),
                    );
                    return None;
                }
            }
        };
        let no_eol = !d.is_empty() && d.last() != Some(&eol);
        let mut v: Vec<Vec<u8>> = d.split(|&b| b == eol).map(<[u8]>::to_vec).collect();
        if d.is_empty() || !no_eol {
            v.pop();
        }
        Some((v, no_eol))
    };
    let mut status = 0;
    if in_place.is_some() || separate {
        for f in &files {
            let Some((lines, no_eol)) = read(f) else {
                status = 2;
                continue;
            };
            let mut input = Input {
                lines,
                pos: 0,
                no_eol,
            };
            st.line = 0;
            st.ranges.fill((false, 0));
            let mut out = Vec::new();
            let end = run(&cmds, &mut st, &mut input, &mut out);
            if input.no_eol && input.is_last() && !st.force_eol && out.last() == Some(&eol) {
                out.pop();
            }
            if let Some(suffix) = &in_place {
                if !suffix.is_empty() {
                    let mut backup = f.clone();
                    backup.extend_from_slice(suffix);
                    let _ = oscall::fs::rename(&f[..], &backup[..]);
                }
                match sys::open(f, sys::OpenMode::Truncate) {
                    Ok(fd) => {
                        let _ = sys::write_all(fd, &out);
                        sys::close(fd);
                    }
                    Err(e) => {
                        fail("sed", f, e);
                        status = 4;
                    }
                }
            } else if sys::write_all(1, &out).is_err() {
                return 4;
            }
            if let End::Quit(code) = end {
                return code;
            }
        }
        return status;
    }
    let mut lines = Vec::new();
    let mut no_eol = false;
    for f in &files {
        match read(f) {
            Some((l, n)) => {
                lines.extend(l);
                no_eol = n;
            }
            None => status = 2,
        }
    }
    let mut input = Input {
        lines,
        pos: 0,
        no_eol,
    };
    let mut out = Vec::new();
    let end = run(&cmds, &mut st, &mut input, &mut out);
    if input.no_eol && input.is_last() && !st.force_eol && out.last() == Some(&eol) {
        out.pop();
    }
    if sys::write_all(1, &out).is_err() {
        return 4;
    }
    match end {
        End::Quit(code) => code,
        End::Next => status,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sed_str(script: &str, input: &str, quiet: bool) -> String {
        let mut p = Parser {
            s: script.as_bytes(),
            i: 0,
            ere: false,
            last_re: None,
        };
        let cmds = p.script().unwrap();
        let mut st = State {
            hold: Vec::new(),
            line: 0,
            quiet,
            ranges: vec![(false, 0); cmds.len()],
            append: Vec::new(),
            replaced: false,
            eol: b'\n',
            force_eol: false,
        };
        let mut input = Input {
            lines: input.lines().map(|l| l.as_bytes().to_vec()).collect(),
            pos: 0,
            no_eol: false,
        };
        let mut out = Vec::new();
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
    }
}
