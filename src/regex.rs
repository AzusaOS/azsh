//! POSIX extended regular expressions, as `[[ str =~ re ]]` uses them
//! (bash calls `regcomp` with `REG_EXTENDED`; this follows glibc's
//! dialect and messages).
//!
//! Supported: alternation, groups with capture, `*` `+` `?` `{m}`
//! `{m,}` `{m,n}` `{,n}`, `^` and `$`, `.`, bracket expressions with
//! `[:class:]`, `[=c=]` and `[.c.]`, back-references `\1`..`\9`, and the
//! GNU escapes `\w \W \s \S \b \B \< \> \` \'`.
//!
//! The overall match is POSIX's leftmost-longest. It is found by a
//! Thompson NFA simulation in one pass over the text, so no regular
//! expression takes exponential time. The groups are then those of the
//! first path, in backtracking order (alternatives left to right,
//! repetitions greedy), that gives that exact match: what glibc reports
//! in practice (`(a|ab)(b*)` on `ab` gives `a` and `b`).
//!
//! Back-references cannot be matched by an automaton: a regular
//! expression that has one is matched by backtracking, with a bound on
//! the work done.
//!
//! Text is read by character: valid UTF-8 sequences are one character,
//! other bytes stand for themselves. Offsets returned are byte offsets.

use crate::glob::{Named, decode, decode_at, lower, upper};

/// Assertions: they match no character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Look {
    /// `^`
    Bol,
    /// `$`
    Eol,
    /// `\b`
    WordB,
    /// `\B`
    NotWordB,
    /// `\<`
    WordStart,
    /// `\>`
    WordEnd,
    /// `` \` ``
    BufStart,
    /// `\'`
    BufEnd,
}

#[derive(Clone, Debug)]
enum Item {
    Char(u32),
    Range(u32, u32),
    Class(Named),
}

/// A bracket expression, or `\w`-style class.
#[derive(Clone, Debug)]
struct Set {
    negate: bool,
    items: Vec<Item>,
}

impl Set {
    fn has(&self, c: u32) -> bool {
        self.items.iter().any(|it| match *it {
            Item::Char(x) => x == c,
            Item::Range(lo, hi) => lo <= c && c <= hi,
            Item::Class(n) => n.matches(c),
        })
    }

    fn matches(&self, c: u32, icase: bool) -> bool {
        let hit = self.has(c) || (icase && (self.has(lower(c)) || self.has(upper(c))));
        hit != self.negate
    }
}

#[derive(Clone, Debug)]
enum Node {
    Empty,
    Char(u32),
    Any,
    Set(Box<Set>),
    Look(Look),
    Backref(usize),
    Group(Box<Node>, usize),
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    Repeat(Box<Node>, u32, Option<u32>),
}

/// Bounds above this are refused, as glibc's `RE_DUP_MAX`.
const DUP_MAX: u32 = 0x7fff;
/// Compiled programs larger than this are refused.
const MAX_INSTS: usize = 500_000;
/// Work allowed to the backtracking matcher before it gives up.
const MAX_STEPS: usize = 2_000_000;

const E_PRECEDING: &str = "Invalid preceding regular expression";
const E_BRACKET: &str = "Unmatched [, [^, [:, [., or [=";
const E_PAREN: &str = "Unmatched ( or \\(";
const E_BRACE: &str = "Unmatched \\{";
const E_BADBR: &str = "Invalid content of \\{\\}";
const E_RANGE: &str = "Invalid range end";
const E_CTYPE: &str = "Invalid character class name";
const E_COLLATE: &str = "Invalid collation character";
const E_ESCAPE: &str = "Trailing backslash";
const E_SUBREG: &str = "Invalid back reference";
const E_SIZE: &str = "Regular expression too big";

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    groups: usize,
    /// Groups whose `)` has been read (back-references need one).
    closed: Vec<bool>,
    backrefs: bool,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn alt(&mut self, depth: usize) -> Result<Node, &'static str> {
        let mut alts = vec![self.concat(depth)?];
        while self.peek() == Some(b'|') {
            self.i += 1;
            alts.push(self.concat(depth)?);
        }
        Ok(if alts.len() == 1 {
            alts.pop().unwrap_or(Node::Empty)
        } else {
            Node::Alt(alts)
        })
    }

    fn concat(&mut self, depth: usize) -> Result<Node, &'static str> {
        let mut items: Vec<Node> = Vec::new();
        while let Some(b) = self.peek() {
            match b {
                b'|' => break,
                b')' if depth > 0 => break,
                b'*' | b'+' | b'?' | b'{' => {
                    let Some(last) = items.pop() else {
                        return Err(E_PRECEDING);
                    };
                    if matches!(last, Node::Look(_)) {
                        return Err(E_PRECEDING);
                    }
                    self.i += 1;
                    let (min, max) = match b {
                        b'*' => (0, None),
                        b'+' => (1, None),
                        b'?' => (0, Some(1)),
                        _ => self.bound()?,
                    };
                    items.push(Node::Repeat(Box::new(last), min, max));
                }
                _ => {
                    let atom = self.atom(depth)?;
                    items.push(atom);
                }
            }
        }
        Ok(match items.len() {
            0 => Node::Empty,
            1 => items.pop().unwrap_or(Node::Empty),
            _ => Node::Concat(items),
        })
    }

    /// After `{`: `m}`, `m,}`, `m,n}` or `,n}`.
    fn bound(&mut self) -> Result<(u32, Option<u32>), &'static str> {
        let num = |p: &mut Self| -> Option<u32> {
            let start = p.i;
            while p.peek().is_some_and(|c| c.is_ascii_digit()) {
                p.i += 1;
            }
            if p.i == start {
                return None;
            }
            Some(
                std::str::from_utf8(&p.s[start..p.i])
                    .ok()
                    .and_then(|t| t.parse::<u32>().ok())
                    .unwrap_or(u32::MAX),
            )
        };
        let min = num(self);
        let max = if self.peek() == Some(b',') {
            self.i += 1;
            num(self)
        } else {
            if min.is_none() {
                return Err(if self.peek().is_none() {
                    E_BRACE
                } else {
                    E_BADBR
                });
            }
            min
        };
        match self.peek() {
            None => return Err(E_BRACE),
            Some(b'}') => self.i += 1,
            Some(_) => return Err(E_BADBR),
        }
        let min = min.unwrap_or(0);
        if max.is_some_and(|m| m < min) {
            return Err(E_BADBR);
        }
        if min > DUP_MAX || max.is_some_and(|m| m > DUP_MAX) {
            return Err(E_SIZE);
        }
        Ok((min, max))
    }

    fn atom(&mut self, depth: usize) -> Result<Node, &'static str> {
        let b = self.s[self.i];
        self.i += 1;
        Ok(match b {
            b'(' => {
                self.groups += 1;
                let idx = self.groups;
                self.closed.push(false);
                let inner = self.alt(depth + 1)?;
                if self.peek() != Some(b')') {
                    return Err(E_PAREN);
                }
                self.i += 1;
                self.closed[idx - 1] = true;
                Node::Group(Box::new(inner), idx)
            }
            b'[' => Node::Set(Box::new(self.bracket()?)),
            b'.' => Node::Any,
            b'^' => Node::Look(Look::Bol),
            b'$' => Node::Look(Look::Eol),
            b'\\' => {
                let Some(c) = self.peek() else {
                    return Err(E_ESCAPE);
                };
                let class = |negate, named| {
                    Node::Set(Box::new(Set {
                        negate,
                        items: vec![Item::Class(named)],
                    }))
                };
                match c {
                    b'1'..=b'9' => {
                        self.i += 1;
                        let n = (c - b'0') as usize;
                        if !self.closed.get(n - 1).copied().unwrap_or(false) {
                            return Err(E_SUBREG);
                        }
                        self.backrefs = true;
                        Node::Backref(n)
                    }
                    b'w' | b'W' | b's' | b'S' => {
                        self.i += 1;
                        let named = if c.eq_ignore_ascii_case(&b'w') {
                            Named::Word
                        } else {
                            Named::Space
                        };
                        class(c.is_ascii_uppercase(), named)
                    }
                    b'b' | b'B' | b'<' | b'>' | b'`' | b'\'' => {
                        self.i += 1;
                        Node::Look(match c {
                            b'b' => Look::WordB,
                            b'B' => Look::NotWordB,
                            b'<' => Look::WordStart,
                            b'>' => Look::WordEnd,
                            b'`' => Look::BufStart,
                            _ => Look::BufEnd,
                        })
                    }
                    _ => {
                        let (ch, n) = decode_at(self.s, self.i);
                        self.i += n;
                        Node::Char(ch)
                    }
                }
            }
            _ => {
                let (ch, n) = decode_at(self.s, self.i - 1);
                self.i += n - 1;
                Node::Char(ch)
            }
        })
    }

    /// One element of a bracket expression that can end a range: a
    /// character or `[.c.]`. `None` when it is something else.
    fn collating(&mut self) -> Result<u32, &'static str> {
        if self.s[self.i..].starts_with(b"[.") {
            let rest = &self.s[self.i + 2..];
            let Some(end) = rest.windows(2).position(|w| w == b".]") else {
                return Err(E_BRACKET);
            };
            let inner = &rest[..end];
            if inner.is_empty() {
                return Err(E_COLLATE);
            }
            let (c, n) = decode_at(inner, 0);
            if n != inner.len() {
                return Err(E_COLLATE);
            }
            self.i += 2 + end + 2;
            return Ok(c);
        }
        let (c, n) = decode_at(self.s, self.i);
        self.i += n;
        Ok(c)
    }

    /// After `[`.
    fn bracket(&mut self) -> Result<Set, &'static str> {
        let negate = self.peek() == Some(b'^');
        if negate {
            self.i += 1;
        }
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let Some(b) = self.peek() else {
                return Err(E_BRACKET);
            };
            if b == b']' && !first {
                self.i += 1;
                return Ok(Set { negate, items });
            }
            first = false;
            if b == b'[' && matches!(self.s.get(self.i + 1), Some(b':' | b'=')) {
                let kind = self.s[self.i + 1];
                let rest = &self.s[self.i + 2..];
                let Some(end) = rest.windows(2).position(|w| w[0] == kind && w[1] == b']') else {
                    return Err(E_BRACKET);
                };
                let inner = &rest[..end];
                if kind == b':' {
                    let named = Named::parse(inner);
                    if named == Named::Invalid || named == Named::Word {
                        return Err(E_CTYPE);
                    }
                    items.push(Item::Class(named));
                } else {
                    if inner.is_empty() {
                        return Err(E_COLLATE);
                    }
                    let (c, n) = decode_at(inner, 0);
                    if n != inner.len() {
                        return Err(E_COLLATE);
                    }
                    items.push(Item::Char(c));
                }
                self.i += 2 + end + 2;
                continue;
            }
            let lo = self.collating()?;
            if self.peek() == Some(b'-') && self.s.get(self.i + 1).is_some_and(|&c| c != b']') {
                self.i += 1;
                let hi = self.collating()?;
                if hi < lo {
                    return Err(E_RANGE);
                }
                items.push(Item::Range(lo, hi));
            } else {
                items.push(Item::Char(lo));
            }
        }
    }
}

#[derive(Clone, Debug)]
enum Inst {
    Char(u32),
    Any,
    Set(Box<Set>),
    Backref(usize),
    Look(Look),
    /// Go on at both, the first preferred.
    Split(usize, usize),
    Jmp(usize),
    /// Records the position in capture slot `n`.
    Save(usize),
    /// Entering the body of an unbounded repetition (loop `n`): for the
    /// backtracking matcher, which must not repeat an empty iteration.
    Loop(usize),
    Match,
}

/// A compiled regular expression.
#[derive(Clone, Debug)]
pub struct Regex {
    insts: Vec<Inst>,
    groups: usize,
    icase: bool,
    /// `^` and `$` also match around newlines, which `.` and `[^...]`
    /// do not match (GNU sed's `M` flag, `REG_NEWLINE`).
    multiline: bool,
    backrefs: bool,
    loops: usize,
}

struct Compiler {
    insts: Vec<Inst>,
    loops: usize,
}

impl Compiler {
    fn emit(&mut self, i: Inst) -> Result<usize, &'static str> {
        if self.insts.len() >= MAX_INSTS {
            return Err(E_SIZE);
        }
        self.insts.push(i);
        Ok(self.insts.len() - 1)
    }

    fn node(&mut self, n: &Node) -> Result<(), &'static str> {
        match n {
            Node::Empty => {}
            Node::Char(c) => {
                self.emit(Inst::Char(*c))?;
            }
            Node::Any => {
                self.emit(Inst::Any)?;
            }
            Node::Set(s) => {
                self.emit(Inst::Set(s.clone()))?;
            }
            Node::Look(l) => {
                self.emit(Inst::Look(*l))?;
            }
            Node::Backref(g) => {
                self.emit(Inst::Backref(*g))?;
            }
            Node::Group(inner, g) => {
                self.emit(Inst::Save(2 * g))?;
                self.node(inner)?;
                self.emit(Inst::Save(2 * g + 1))?;
            }
            Node::Concat(items) => {
                for it in items {
                    self.node(it)?;
                }
            }
            Node::Alt(alts) => {
                let mut jumps = Vec::new();
                for (k, a) in alts.iter().enumerate() {
                    if k + 1 < alts.len() {
                        let split = self.emit(Inst::Split(0, 0))?;
                        self.node(a)?;
                        jumps.push(self.emit(Inst::Jmp(0))?);
                        let next = self.insts.len();
                        self.insts[split] = Inst::Split(split + 1, next);
                    } else {
                        self.node(a)?;
                    }
                }
                let end = self.insts.len();
                for j in jumps {
                    self.insts[j] = Inst::Jmp(end);
                }
            }
            Node::Repeat(inner, min, max) => {
                for _ in 0..*min {
                    self.node(inner)?;
                }
                match max {
                    None => {
                        let lp = self.loops;
                        self.loops += 1;
                        let split = self.emit(Inst::Split(0, 0))?;
                        self.emit(Inst::Loop(lp))?;
                        self.node(inner)?;
                        self.emit(Inst::Jmp(split))?;
                        let end = self.insts.len();
                        self.insts[split] = Inst::Split(split + 1, end);
                    }
                    Some(max) => {
                        let mut splits = Vec::new();
                        for _ in *min..*max {
                            splits.push(self.emit(Inst::Split(0, 0))?);
                            self.node(inner)?;
                        }
                        let end = self.insts.len();
                        for s in splits {
                            self.insts[s] = Inst::Split(s + 1, end);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

const UNSET: usize = usize::MAX;

fn is_word(c: Option<&u32>) -> bool {
    c.is_some_and(|&c| Named::Word.matches(c))
}

impl Regex {
    /// Compiles `pat`. `icase`: ignore case. The error is glibc's message.
    pub fn new(pat: &[u8], icase: bool) -> Result<Regex, String> {
        let mut p = Parser {
            s: pat,
            i: 0,
            groups: 0,
            closed: Vec::new(),
            backrefs: false,
        };
        let node = p.alt(0).map_err(str::to_string)?;
        if p.i < pat.len() {
            // Only an unmatched `)` at the top stops the parser, and it is
            // read as text there; this is not reached.
            return Err(E_PAREN.to_string());
        }
        let mut c = Compiler {
            insts: Vec::new(),
            loops: 0,
        };
        c.emit(Inst::Save(0)).map_err(str::to_string)?;
        c.node(&node).map_err(str::to_string)?;
        c.emit(Inst::Save(1)).map_err(str::to_string)?;
        c.emit(Inst::Match).map_err(str::to_string)?;
        Ok(Regex {
            insts: c.insts,
            groups: p.groups,
            icase,
            multiline: false,
            backrefs: p.backrefs,
            loops: c.loops,
        })
    }

    /// Makes `^` and `$` match at line starts and ends inside the text,
    /// and `.` and non-matching lists not match a newline.
    pub fn set_multiline(&mut self, on: bool) {
        self.multiline = on;
    }

    /// The number of groups.
    pub fn groups(&self) -> usize {
        self.groups
    }

    /// Whether the regular expression matches somewhere in `text`.
    pub fn is_match(&self, text: &[u8]) -> bool {
        self.captures(text).is_some()
    }

    /// Finds the leftmost-longest match in `text`: the byte span of the
    /// whole match, then of each group (`None` for a group that did not
    /// take part).
    pub fn captures(&self, text: &[u8]) -> Option<Vec<Option<(usize, usize)>>> {
        self.captures_at(text, 0)
    }

    /// [`Regex::captures`], for a match starting at byte `start` or
    /// later; what comes before still counts for `^`, `\b` and `\<`
    /// (for `sed s///g`, `grep -o`).
    pub fn captures_at(&self, text: &[u8], start: usize) -> Option<Vec<Option<(usize, usize)>>> {
        let (chars, offs) = decode(text);
        let first = offs.iter().position(|&o| o >= start).unwrap_or(chars.len());
        let slots = if self.backrefs {
            self.backtrack(&chars, first)?
        } else {
            let (s, e) = self.span(&chars, first)?;
            self.groups_of(&chars, s, e)?
        };
        Some(
            (0..=self.groups)
                .map(|g| {
                    let (a, b) = (slots[2 * g], slots[2 * g + 1]);
                    (a != UNSET && b != UNSET).then(|| (offs[a], offs[b]))
                })
                .collect(),
        )
    }

    fn look(&self, l: Look, text: &[u32], pos: usize) -> bool {
        let before = pos.checked_sub(1).and_then(|p| text.get(p));
        let after = text.get(pos);
        match l {
            Look::Bol => pos == 0 || (self.multiline && before == Some(&0x0a)),
            Look::Eol => pos == text.len() || (self.multiline && after == Some(&0x0a)),
            Look::BufStart => pos == 0,
            Look::BufEnd => pos == text.len(),
            Look::WordB => is_word(before) != is_word(after),
            Look::NotWordB => is_word(before) == is_word(after),
            Look::WordStart => !is_word(before) && is_word(after),
            Look::WordEnd => is_word(before) && !is_word(after),
        }
    }

    /// Whether the character instruction `pc` takes `c`.
    fn takes(&self, pc: usize, c: u32) -> bool {
        match &self.insts[pc] {
            Inst::Char(x) => *x == c || (self.icase && lower(*x) == lower(c)),
            Inst::Any => !(self.multiline && c == 0x0a),
            Inst::Set(s) => s.matches(c, self.icase) && !(self.multiline && s.negate && c == 0x0a),
            _ => false,
        }
    }

    /// Adds the threads reachable from `pc` without reading, at `pos`,
    /// in priority order. Each thread carries `T` (a start, or slots).
    #[allow(clippy::too_many_arguments)]
    fn closure<T: Clone>(
        &self,
        list: &mut Vec<(usize, T)>,
        seen: &mut [usize],
        generation: usize,
        pc: usize,
        data: T,
        text: &[u32],
        pos: usize,
        save: impl Fn(&mut T, usize, usize),
    ) {
        let mut stack = vec![(pc, data)];
        while let Some((pc, mut d)) = stack.pop() {
            if seen[pc] == generation {
                continue;
            }
            seen[pc] = generation;
            match &self.insts[pc] {
                Inst::Jmp(t) => stack.push((*t, d)),
                Inst::Split(a, b) => {
                    stack.push((*b, d.clone()));
                    stack.push((*a, d));
                }
                Inst::Save(slot) => {
                    save(&mut d, *slot, pos);
                    stack.push((pc + 1, d));
                }
                Inst::Loop(_) => stack.push((pc + 1, d)),
                Inst::Look(l) => {
                    if self.look(*l, text, pos) {
                        stack.push((pc + 1, d));
                    }
                }
                _ => list.push((pc, d)),
            }
        }
    }

    /// The leftmost-longest match: its start and end (in characters).
    fn span(&self, text: &[u32], start: usize) -> Option<(usize, usize)> {
        let n = text.len();
        let mut seen = vec![0usize; self.insts.len()];
        let mut generation = 1;
        let mut clist: Vec<(usize, usize)> = Vec::new();
        let mut nlist: Vec<(usize, usize)> = Vec::new();
        let mut best: Option<(usize, usize)> = None;
        let nosave = |_: &mut usize, _: usize, _: usize| {};
        let mut pos = start;
        loop {
            if best.is_none() {
                // A new attempt starting here, after all earlier ones.
                self.closure(&mut clist, &mut seen, generation, 0, pos, text, pos, nosave);
            }
            for &(pc, st) in &clist {
                if matches!(self.insts[pc], Inst::Match) {
                    match best {
                        Some((bs, be)) if st > bs || (st == bs && pos <= be) => {}
                        _ => best = Some((st, pos)),
                    }
                }
            }
            if pos == n || (clist.is_empty() && best.is_some()) {
                break;
            }
            generation += 1;
            nlist.clear();
            for &(pc, st) in &clist {
                if best.is_some_and(|(bs, _)| st > bs) {
                    continue;
                }
                if self.takes(pc, text[pos]) {
                    self.closure(
                        &mut nlist,
                        &mut seen,
                        generation,
                        pc + 1,
                        st,
                        text,
                        pos + 1,
                        nosave,
                    );
                }
            }
            std::mem::swap(&mut clist, &mut nlist);
            pos += 1;
        }
        best
    }

    /// The capture slots of the first path, in priority order, that
    /// matches exactly `text[s..e]`.
    fn groups_of(&self, text: &[u32], s: usize, e: usize) -> Option<Vec<usize>> {
        let mut seen = vec![0usize; self.insts.len()];
        let mut generation = 1;
        let slots = vec![UNSET; 2 * self.groups + 2];
        let save = |d: &mut Vec<usize>, slot: usize, pos: usize| d[slot] = pos;
        let mut clist: Vec<(usize, Vec<usize>)> = Vec::new();
        let mut nlist: Vec<(usize, Vec<usize>)> = Vec::new();
        self.closure(&mut clist, &mut seen, generation, 0, slots, text, s, save);
        let mut pos = s;
        loop {
            if pos == e {
                return clist
                    .into_iter()
                    .find(|(pc, _)| matches!(self.insts[*pc], Inst::Match))
                    .map(|(_, d)| d);
            }
            generation += 1;
            nlist.clear();
            for (pc, d) in clist.drain(..) {
                if self.takes(pc, text[pos]) {
                    self.closure(
                        &mut nlist,
                        &mut seen,
                        generation,
                        pc + 1,
                        d,
                        text,
                        pos + 1,
                        save,
                    );
                }
            }
            std::mem::swap(&mut clist, &mut nlist);
            pos += 1;
        }
    }

    /// Leftmost-longest by backtracking, for back-references: the slots
    /// of the first path giving the longest match at the first start
    /// that has one.
    fn backtrack(&self, text: &[u32], start: usize) -> Option<Vec<usize>> {
        let mut steps = 0usize;
        for s in start..=text.len() {
            let mut best: Option<Vec<usize>> = None;
            let slots = vec![UNSET; 2 * self.groups + 2];
            let regs = vec![UNSET; self.loops];
            let mut stack = vec![(0usize, s, slots, regs)];
            while let Some((mut pc, mut pos, mut slots, mut regs)) = stack.pop() {
                loop {
                    steps += 1;
                    if steps > MAX_STEPS {
                        return best;
                    }
                    match &self.insts[pc] {
                        Inst::Match => {
                            if best.as_ref().is_none_or(|b| pos > b[1]) {
                                best = Some(slots.clone());
                            }
                            break;
                        }
                        Inst::Jmp(t) => pc = *t,
                        Inst::Split(a, b) => {
                            stack.push((*b, pos, slots.clone(), regs.clone()));
                            pc = *a;
                        }
                        Inst::Save(k) => {
                            slots[*k] = pos;
                            pc += 1;
                        }
                        Inst::Loop(k) => {
                            if regs[*k] == pos {
                                break;
                            }
                            regs[*k] = pos;
                            pc += 1;
                        }
                        Inst::Look(l) => {
                            if !self.look(*l, text, pos) {
                                break;
                            }
                            pc += 1;
                        }
                        Inst::Backref(g) => {
                            let (a, b) = (slots[2 * g], slots[2 * g + 1]);
                            if a == UNSET || b == UNSET {
                                break;
                            }
                            let len = b - a;
                            if pos + len > text.len()
                                || !(0..len).all(|k| {
                                    let (x, y) = (text[a + k], text[pos + k]);
                                    x == y || (self.icase && lower(x) == lower(y))
                                })
                            {
                                break;
                            }
                            pos += len;
                            pc += 1;
                        }
                        _ => {
                            if pos < text.len() && self.takes(pc, text[pos]) {
                                pos += 1;
                                pc += 1;
                            } else {
                                break;
                            }
                        }
                    }
                }
            }
            if best.is_some() {
                return best;
            }
        }
        None
    }
}

/// Escapes `text` so that it matches itself in a regular expression.
pub fn escape(text: &[u8], out: &mut Vec<u8>) {
    for &b in text {
        if matches!(
            b,
            b'\\'
                | b'.'
                | b'['
                | b']'
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b'?'
                | b'{'
                | b'}'
                | b'|'
                | b'^'
                | b'$'
        ) {
            out.push(b'\\');
        }
        out.push(b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `re` on `text`: the status as `[[ =~ ]]` gives it, then the
    /// groups as bash prints `BASH_REMATCH` (unset groups empty).
    fn r(text: &str, re: &str) -> String {
        match Regex::new(re.as_bytes(), false) {
            Err(e) => format!("2:{e}"),
            Ok(rx) => match rx.captures(text.as_bytes()) {
                None => "1".to_string(),
                Some(g) => {
                    let mut out = "0".to_string();
                    for m in g {
                        out.push('<');
                        if let Some((a, b)) = m {
                            out.push_str(&text[a..b]);
                        }
                        out.push('>');
                    }
                    out
                }
            },
        }
    }

    #[test]
    fn posix_leftmost_longest() {
        // Expected values from bash 5.3 (glibc regcomp/regexec).
        let cases: &[(&str, &str, &str)] = &[
            ("abcd", "(a|ab)(c|bcd)(d*)", "0<abcd><a><bcd><>"),
            ("xyz", "y*", "0<>"),
            ("aaa", "a{2}", "0<aa>"),
            ("abab", "(ab)*", "0<abab><ab>"),
            ("abc", "(a*)*", "0<a><a>"),
            ("ab", "(a|ab)(b*)", "0<ab><a><b>"),
            ("ab", "(ab|a)(b*)", "0<ab><ab><>"),
            ("abcabc", "(a|b|c)*", "0<abcabc><c>"),
            ("aaa", "(a|aa)*", "0<aaa><a>"),
            ("abab", "(a|ab)(ab|b)*", "0<abab><a><ab>"),
            ("xabcx", "(a(b(c)))", "0<abc><abc><bc><c>"),
            ("a", "a{0}", "0<>"),
            ("ab", "a{0}b", "0<b>"),
            ("aaaa", "a{2,3}", "0<aaa>"),
            ("foo", "(fo|foo)$", "0<foo><foo>"),
            ("xyabcabcz", "(abc|ab)+", "0<abcabc><abc>"),
            ("aaa", "a**", "0<aaa>"),
            ("aaa", "a+?", "0<aaa>"),
            ("é", "^.$", "0<é>"),
            ("abcabc", "(a(b)?c)+", "0<abcabc><abc><b>"),
            ("ac", "(a(b)?c)", "0<ac><ac><>"),
            ("zzz", "x?", "0<>"),
            ("a", "a{1,2}{2}", "1"),
            ("ab", "(|a)b", "0<ab><a>"),
            ("abcd", "(a)(b)(c)(d)?(e)?", "0<abcd><a><b><c><d><>"),
            ("ab", "((a)|b)+", "0<ab><b><a>"),
            ("ab12", "[[:alpha:]]+([0-9]+)", "0<ab12><12>"),
            ("a{,2}", "a{,2}", "0<a>"),
            ("aa", "a{,2}", "0<aa>"),
            ("a)", "a)", "0<a)>"),
            ("a", "(a))", "1"),
            ("abc", "", "0<>"),
            ("abc", "()", "0<><>"),
            ("abc", "a||c", "0<a>"),
            ("abc", "^b", "1"),
            ("abc", "c$", "0<c>"),
            ("a^b", "a^b", "1"),
            ("a$b", "a$b", "1"),
            ("]", "[]]", "0<]>"),
            ("b", "[^]a]", "0<b>"),
            ("a-", "[a-]+", "0<a->"),
            ("\\", "[\\]", "0<\\>"),
            ("x", "\\x", "0<x>"),
            ("a.b", "a\\.b", "0<a.b>"),
            ("aXb", "a\\.b", "1"),
            ("foo bar", "\\w+ \\w+", "0<foo bar>"),
            ("foo bar", "\\bbar", "0<bar>"),
            ("ab", "x|^a", "0<a>"),
            ("ab", "$a", "1"),
            ("a", "a|", "0<a>"),
            ("a", "|", "0<>"),
            ("e", "[[=e=]]", "0<e>"),
            ("e", "[[.e.]]", "0<e>"),
            ("a\nb", "a.b", "0<a\nb>"),
            ("a\nb", "^b", "1"),
            ("A", "[[:lower:]]", "1"),
            ("aa", "(a)\\1", "0<aa><a>"),
            ("abcabcx", "(a.c)\\1", "0<abcabc><abc>"),
            ("xyzxy", "(x|xy)(z*)\\1", "0<xyzxy><xy><z>"),
        ];
        for (text, re, want) in cases {
            assert_eq!(r(text, re), *want, "{text:?} =~ {re:?}");
        }
    }

    #[test]
    fn errors() {
        // Messages from bash 5.3 (glibc).
        let cases: &[(&str, &str)] = &[
            ("a{", "Unmatched \\{"),
            ("a{1", "Unmatched \\{"),
            ("a{1,2", "Unmatched \\{"),
            ("a{x}", "Invalid content of \\{\\}"),
            ("a{1a}", "Invalid content of \\{\\}"),
            ("a{2,1}", "Invalid content of \\{\\}"),
            ("*a", "Invalid preceding regular expression"),
            ("a|*b", "Invalid preceding regular expression"),
            ("{1}", "Invalid preceding regular expression"),
            ("(?:a)", "Invalid preceding regular expression"),
            ("(+a)", "Invalid preceding regular expression"),
            ("^*ab", "Invalid preceding regular expression"),
            ("(", "Unmatched ( or \\("),
            ("[a", "Unmatched [, [^, [:, [., or [="),
            ("[]", "Unmatched [, [^, [:, [., or [="),
            ("[[:foo:]]", "Invalid character class name"),
            ("[z-a]", "Invalid range end"),
            ("[[.period.]]", "Invalid collation character"),
            ("[[.ab.]]", "Invalid collation character"),
            ("a\\", "Trailing backslash"),
            ("a\\1", "Invalid back reference"),
            ("(a\\1)", "Invalid back reference"),
        ];
        for (re, msg) in cases {
            assert_eq!(r("a", re), format!("2:{msg}"), "{re:?}");
        }
    }

    #[test]
    fn case_insensitive() {
        let rx = Regex::new("é".as_bytes(), true).unwrap();
        assert!(rx.is_match("É".as_bytes()));
        let rx = Regex::new(b"[[:lower:]]+", true).unwrap();
        assert_eq!(rx.captures(b"ABC").unwrap()[0], Some((0, 3)));
        assert!(!Regex::new(b"abc", false).unwrap().is_match(b"ABC"));
    }

    #[test]
    fn linear_time() {
        let start = std::time::Instant::now();
        let text = "a".repeat(3000);
        let rx = Regex::new(b"(a*)*(a|aa)*b", false).unwrap();
        assert!(!rx.is_match(text.as_bytes()));
        let rx = Regex::new(b"(x+x+)+y", false).unwrap();
        assert!(!rx.is_match("x".repeat(3000).as_bytes()));
        let rx = Regex::new(b"(a|aa)+$", false).unwrap();
        assert_eq!(rx.captures(text.as_bytes()).unwrap()[0], Some((0, 3000)));
        assert!(start.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    fn byte_offsets() {
        let rx = Regex::new(b"b(.)d", false).unwrap();
        let g = rx.captures("aébéd".as_bytes()).unwrap();
        assert_eq!(g, vec![Some((3, 7)), Some((4, 6))]);
        // Invalid UTF-8 is matched byte by byte.
        let rx = Regex::new(b"a.b", false).unwrap();
        assert!(rx.is_match(b"a\xffb"));
    }

    #[test]
    fn escaping() {
        let mut out = Vec::new();
        escape(b"a.b*(c)", &mut out);
        assert_eq!(out, b"a\\.b\\*\\(c\\)");
        let rx = Regex::new(&out, false).unwrap();
        assert!(rx.is_match(b"xa.b*(c)"));
        assert!(!rx.is_match(b"aXbbc"));
    }
}
