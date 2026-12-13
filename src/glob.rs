//! Shell patterns: `*`, `?`, `[...]`, bash's extended patterns
//! `?(...)`, `*(...)`, `+(...)`, `@(...)`, `!(...)`, with `\` quoting
//! the next byte; and file name generation (`**` with `globstar`,
//! `dotglob`, `nocaseglob`, `GLOBIGNORE`).
//!
//! Expansion marks quoted bytes of a word by putting a backslash before
//! them in its pattern form, so one matcher serves `case`, `[[ == ]]`,
//! `${x#pat}` and file name generation.
//!
//! Text is matched by character: valid UTF-8 sequences are one
//! character each, other bytes stand for themselves.
//!
//! A pattern without extended groups is matched by the classic linear
//! backtracking over its last `*` (O(text × pattern) at worst); one with
//! groups computes, memoized, the set of positions each piece can end at,
//! so no input makes it exponential.

use std::collections::HashMap;

/// How a pattern matches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MatchOpts {
    /// Recognize `?(...)`, `*(...)`, `+(...)`, `@(...)` and `!(...)`.
    pub extglob: bool,
    /// Ignore case (`nocasematch`, `nocaseglob`).
    pub nocase: bool,
    /// A leading `.` of the text must be matched by a `.` in the pattern
    /// (file names without `dotglob`).
    pub period: bool,
}

/// How file names are generated.
#[derive(Clone, Debug, Default)]
pub struct GlobOpts {
    /// `extglob`
    pub extglob: bool,
    /// `nocaseglob`
    pub nocase: bool,
    /// `dotglob`
    pub dotglob: bool,
    /// `globstar`
    pub globstar: bool,
    /// `globskipdots` is off: `.*` also gives `.` and `..`.
    pub no_skipdots: bool,
    /// The patterns of `GLOBIGNORE`: names matching one are left out
    /// (and `.` files are generated, as with `dotglob`).
    pub ignore: Vec<Vec<u8>>,
    /// `GLOBSORT`: how matches are ordered.
    pub sort: GlobSort,
}

/// The order of file name matches (`GLOBSORT`): a key, and whether it
/// is reversed (`-key`). Ties go by name, in the same direction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GlobSort {
    /// What matches are ordered by.
    pub key: SortKey,
    /// `-key`: the other way.
    pub reverse: bool,
}

/// A `GLOBSORT` key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortKey {
    /// `name` (and anything unknown).
    #[default]
    Name,
    /// `size`
    Size,
    /// `mtime`
    Mtime,
    /// `atime`
    Atime,
    /// `ctime` (taken as `mtime`: the change time is not at hand).
    Ctime,
    /// `blocks`
    Blocks,
    /// `numeric`: names as numbers, those that are not after.
    Numeric,
    /// `nosort`: as found (here, by name).
    NoSort,
}

impl GlobSort {
    /// Reads a `GLOBSORT` value; an unknown key is `name`, ascending.
    pub fn parse(v: &[u8]) -> GlobSort {
        let (reverse, k) = match v.first() {
            Some(b'-') => (true, &v[1..]),
            Some(b'+') => (false, &v[1..]),
            _ => (false, v),
        };
        let key = match k {
            b"name" => SortKey::Name,
            b"size" => SortKey::Size,
            b"mtime" => SortKey::Mtime,
            b"atime" => SortKey::Atime,
            b"ctime" => SortKey::Ctime,
            b"blocks" => SortKey::Blocks,
            b"numeric" => SortKey::Numeric,
            b"nosort" => SortKey::NoSort,
            _ => return GlobSort::default(),
        };
        GlobSort { key, reverse }
    }
}

/// Orders matches as `GLOBSORT` says.
fn sort_matches(v: &mut [Vec<u8>], how: GlobSort) {
    use oscall::fs::unix::MetadataExt as _;
    if how.key == SortKey::Name || how.key == SortKey::NoSort {
        v.sort();
    } else if how.key == SortKey::Numeric {
        let num = |n: &[u8]| -> Option<u128> {
            let base = n.strip_suffix(b"/").unwrap_or(n);
            let last = base.rsplit(|&b| b == b'/').next().unwrap_or(base);
            std::str::from_utf8(last).ok()?.parse().ok()
        };
        v.sort_by(|a, b| match (num(a), num(b)) {
            (Some(x), Some(y)) => x.cmp(&y).then_with(|| a.cmp(b)),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.cmp(b),
        });
    } else {
        let key = |p: &[u8]| -> (i64, u32) {
            let m = oscall::fs::metadata(p).or_else(|_| oscall::fs::symlink_metadata(p));
            let Ok(m) = m else { return (0, 0) };
            match how.key {
                SortKey::Size => (m.len() as i64, 0),
                SortKey::Blocks => (m.blocks() as i64, 0),
                SortKey::Atime => (m.accessed().secs, m.accessed().nanos),
                _ => (m.modified().secs, m.modified().nanos),
            }
        };
        let mut keyed: Vec<((i64, u32), Vec<u8>)> = v.iter().map(|p| (key(p), p.clone())).collect();
        keyed.sort();
        for (slot, (_, p)) in v.iter_mut().zip(keyed) {
            *slot = p;
        }
    }
    if how.reverse {
        v.reverse();
    }
}

// ---- characters -------------------------------------------------------------

/// Stands for an invalid byte `b` among characters: `0xDC00 + b` is a
/// surrogate, never decoded from valid UTF-8.
const RAW_BASE: u32 = 0xDC00;

/// Decodes one character at `s[i..]`: its value and length.
pub(crate) fn decode_at(s: &[u8], i: usize) -> (u32, usize) {
    let b = s[i];
    if b < 0x80 {
        return (b as u32, 1);
    }
    let len = match b {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return (RAW_BASE + b as u32, 1),
    };
    if let Some(seq) = s.get(i..i + len)
        && let Ok(st) = std::str::from_utf8(seq)
        && let Some(c) = st.chars().next()
    {
        return (c as u32, len);
    }
    (RAW_BASE + b as u32, 1)
}

/// The characters of `s`, and the byte offset of each (plus the end).
pub(crate) fn decode(s: &[u8]) -> (Vec<u32>, Vec<usize>) {
    let mut chars = Vec::with_capacity(s.len());
    let mut offs = Vec::with_capacity(s.len() + 1);
    let mut i = 0;
    while i < s.len() {
        let (c, n) = decode_at(s, i);
        chars.push(c);
        offs.push(i);
        i += n;
    }
    offs.push(s.len());
    (chars, offs)
}

fn as_char(c: u32) -> Option<char> {
    if (RAW_BASE..RAW_BASE + 0x100).contains(&c) {
        None
    } else {
        char::from_u32(c)
    }
}

/// The lower case of `c`.
pub(crate) fn lower(c: u32) -> u32 {
    if c < 0x80 {
        return (c as u8).to_ascii_lowercase() as u32;
    }
    match as_char(c) {
        Some(ch) => ch.to_lowercase().next().map_or(c, |l| l as u32),
        None => c,
    }
}

/// The upper case of `c`.
pub(crate) fn upper(c: u32) -> u32 {
    if c < 0x80 {
        return (c as u8).to_ascii_uppercase() as u32;
    }
    match as_char(c) {
        Some(ch) => ch.to_uppercase().next().map_or(c, |l| l as u32),
        None => c,
    }
}

/// A POSIX character class (`[:alpha:]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Named {
    Alpha,
    Digit,
    Alnum,
    Upper,
    Lower,
    Space,
    Blank,
    Punct,
    Xdigit,
    Cntrl,
    Print,
    Graph,
    Word,
    /// `[:ascii:]` (bash's own).
    Ascii,
    /// An unknown name: matches nothing.
    Invalid,
}

impl Named {
    pub(crate) fn parse(name: &[u8]) -> Named {
        match name {
            b"alpha" => Named::Alpha,
            b"digit" => Named::Digit,
            b"alnum" => Named::Alnum,
            b"upper" => Named::Upper,
            b"lower" => Named::Lower,
            b"space" => Named::Space,
            b"blank" => Named::Blank,
            b"punct" => Named::Punct,
            b"xdigit" => Named::Xdigit,
            b"cntrl" => Named::Cntrl,
            b"print" => Named::Print,
            b"graph" => Named::Graph,
            b"word" => Named::Word,
            b"ascii" => Named::Ascii,
            _ => Named::Invalid,
        }
    }

    pub(crate) fn matches(self, c: u32) -> bool {
        if self == Named::Ascii {
            return c < 128;
        }
        let Some(ch) = as_char(c) else {
            return false;
        };
        match self {
            Named::Alpha => ch.is_alphabetic(),
            Named::Digit => ch.is_ascii_digit(),
            Named::Alnum => ch.is_alphabetic() || ch.is_ascii_digit(),
            Named::Upper => ch.is_uppercase(),
            Named::Lower => ch.is_lowercase(),
            Named::Space => ch.is_whitespace(),
            Named::Blank => ch == ' ' || ch == '\t',
            Named::Punct => ch.is_ascii_punctuation(),
            Named::Xdigit => ch.is_ascii_hexdigit(),
            Named::Cntrl => ch.is_control(),
            Named::Print => !ch.is_control(),
            Named::Graph => !ch.is_control() && !ch.is_whitespace(),
            Named::Word => ch.is_alphanumeric() || ch == '_',
            Named::Invalid | Named::Ascii => false,
        }
    }
}

// ---- pattern syntax ---------------------------------------------------------

#[derive(Clone, Debug)]
enum Item {
    Char(u32),
    Range(u32, u32),
    Class(Named),
}

#[derive(Clone, Debug)]
struct Bracket {
    negate: bool,
    items: Vec<Item>,
}

impl Bracket {
    fn has(&self, c: u32) -> bool {
        self.items.iter().any(|it| match *it {
            Item::Char(x) => x == c,
            Item::Range(lo, hi) => lo <= c && c <= hi,
            Item::Class(n) => n.matches(c),
        })
    }

    fn matches(&self, c: u32, nocase: bool) -> bool {
        let hit = self.has(c) || (nocase && (self.has(lower(c)) || self.has(upper(c))));
        hit != self.negate
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ext {
    /// `?(...)`
    Opt,
    /// `*(...)`
    Star,
    /// `+(...)`
    Plus,
    /// `@(...)`
    One,
    /// `!(...)`
    Not,
}

#[derive(Clone, Debug)]
enum Tok {
    Char(u32),
    Any,
    Star,
    Bracket(Box<Bracket>),
    /// An extended group: its kind and the ids of its alternatives.
    Group(Ext, Vec<usize>),
}

/// Parses a bracket expression at `pat[i..]` (just after `[`). Returns it
/// and the index after `]`, or `None` if it is not closed.
fn parse_bracket(pat: &[u8], mut i: usize) -> Option<(Bracket, usize)> {
    let negate = matches!(pat.get(i), Some(b'!' | b'^'));
    if negate {
        i += 1;
    }
    let mut items = Vec::new();
    let mut first = true;
    loop {
        let &b = pat.get(i)?;
        if b == b']' && !first {
            return Some((Bracket { negate, items }, i + 1));
        }
        first = false;
        if b == b'['
            && let Some(&kind @ (b':' | b'=' | b'.')) = pat.get(i + 1)
        {
            let rest = &pat[i + 2..];
            if let Some(end) = rest.windows(2).position(|w| w[0] == kind && w[1] == b']') {
                let inner = &rest[..end];
                let after = i + 2 + end + 2;
                if kind == b':' {
                    items.push(Item::Class(Named::parse(inner)));
                    i = after;
                    continue;
                }
                match collating(inner, kind) {
                    // A collating element: a character, maybe the start
                    // of a range.
                    Some(c) => i = range_or_char(pat, c, after, &mut items)?,
                    None => {
                        // A multi-character collating element: matches
                        // nothing here.
                        if !inner.is_empty() {
                            items.push(Item::Class(Named::Invalid));
                        }
                        i = after;
                    }
                }
                continue;
            }
        }
        let (lo, next) = if b == b'\\' {
            pat.get(i + 1)?;
            let (c, n) = decode_at(pat, i + 1);
            (c, i + 1 + n)
        } else {
            let (c, n) = decode_at(pat, i);
            (c, i + n)
        };
        i = range_or_char(pat, lo, next, &mut items)?;
    }
}

/// The character of a collating element `[.x.]` or `[=x=]` (`inner` is
/// `x`): a single character, or for `[.name.]` one of POSIX's names
/// (`hyphen`, `space`...), as bash knows them.
fn collating(inner: &[u8], kind: u8) -> Option<u32> {
    if inner.is_empty() {
        return None;
    }
    let (c, n) = decode_at(inner, 0);
    if n == inner.len() {
        return Some(c);
    }
    if kind != b'.' {
        return None;
    }
    const NAMES: &[(&str, u8)] = &[
        ("NUL", 0),
        ("SOH", 1),
        ("STX", 2),
        ("ETX", 3),
        ("EOT", 4),
        ("ENQ", 5),
        ("ACK", 6),
        ("alert", 7),
        ("BS", 8),
        ("backspace", 8),
        ("HT", 9),
        ("tab", 9),
        ("LF", 10),
        ("newline", 10),
        ("VT", 11),
        ("vertical-tab", 11),
        ("FF", 12),
        ("form-feed", 12),
        ("CR", 13),
        ("carriage-return", 13),
        ("SO", 14),
        ("SI", 15),
        ("DLE", 16),
        ("DC1", 17),
        ("DC2", 18),
        ("DC3", 19),
        ("DC4", 20),
        ("NAK", 21),
        ("SYN", 22),
        ("ETB", 23),
        ("CAN", 24),
        ("EM", 25),
        ("SUB", 26),
        ("ESC", 27),
        ("IS4", 28),
        ("FS", 28),
        ("IS3", 29),
        ("GS", 29),
        ("IS2", 30),
        ("RS", 30),
        ("IS1", 31),
        ("US", 31),
        ("space", b' '),
        ("exclamation-mark", b'!'),
        ("quotation-mark", b'"'),
        ("number-sign", b'#'),
        ("dollar-sign", b'$'),
        ("percent-sign", b'%'),
        ("ampersand", b'&'),
        ("apostrophe", b'\''),
        ("left-parenthesis", b'('),
        ("right-parenthesis", b')'),
        ("asterisk", b'*'),
        ("plus-sign", b'+'),
        ("comma", b','),
        ("hyphen", b'-'),
        ("hyphen-minus", b'-'),
        ("minus", b'-'),
        ("dash", b'-'),
        ("period", b'.'),
        ("full-stop", b'.'),
        ("slash", b'/'),
        ("solidus", b'/'),
        ("zero", b'0'),
        ("one", b'1'),
        ("two", b'2'),
        ("three", b'3'),
        ("four", b'4'),
        ("five", b'5'),
        ("six", b'6'),
        ("seven", b'7'),
        ("eight", b'8'),
        ("nine", b'9'),
        ("colon", b':'),
        ("semicolon", b';'),
        ("less-than-sign", b'<'),
        ("equals-sign", b'='),
        ("greater-than-sign", b'>'),
        ("question-mark", b'?'),
        ("commercial-at", b'@'),
        ("left-square-bracket", b'['),
        ("backslash", b'\\'),
        ("reverse-solidus", b'\\'),
        ("right-square-bracket", b']'),
        ("circumflex", b'^'),
        ("circumflex-accent", b'^'),
        ("underscore", b'_'),
        ("grave-accent", b'`'),
        ("left-brace", b'{'),
        ("left-curly-bracket", b'{'),
        ("vertical-line", b'|'),
        ("right-brace", b'}'),
        ("right-curly-bracket", b'}'),
        ("tilde", b'~'),
        ("DEL", 127),
    ];
    NAMES
        .iter()
        .find(|(n, _)| n.as_bytes() == inner)
        .map(|&(_, c)| u32::from(c))
}

/// After the character `lo` of a bracket expression, ending at
/// `pat[next]`: `lo-hi` (a range) or `lo` alone. Returns where the
/// next item starts.
fn range_or_char(pat: &[u8], lo: u32, next: usize, items: &mut Vec<Item>) -> Option<usize> {
    if pat.get(next) == Some(&b'-') && pat.get(next + 1).is_some_and(|&x| x != b']') {
        let (hi, after) = if pat[next + 1] == b'\\' {
            pat.get(next + 2)?;
            let (c, n) = decode_at(pat, next + 2);
            (c, next + 2 + n)
        } else if pat[next + 1] == b'['
            && let Some(&kind @ (b'.' | b'=')) = pat.get(next + 2)
            && let Some(end) = pat[next + 3..]
                .windows(2)
                .position(|w| w[0] == kind && w[1] == b']')
        {
            let after = next + 3 + end + 2;
            match collating(&pat[next + 3..next + 3 + end], kind) {
                Some(c) => (c, after),
                // As bash: a range to an invalid collating element is
                // left out, the rest of the bracket still counts.
                None => return Some(after),
            }
        } else {
            let (c, n) = decode_at(pat, next + 1);
            (c, next + 1 + n)
        };
        items.push(Item::Range(lo, hi));
        Some(after)
    } else {
        items.push(Item::Char(lo));
        Some(next)
    }
}

/// The patterns of a `GLOBIGNORE` value: split at colons, except those
/// of a bracket expression (`[[:alnum:]]`), as bash does.
pub(crate) fn split_ignore(v: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < v.len() {
        match v[i] {
            b'\\' => i += 1,
            b'[' => {
                if let Some((_, next)) = parse_bracket(v, i + 1) {
                    i = next;
                    continue;
                }
            }
            b':' => {
                out.push(v[start..i].to_vec());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(v[start.min(v.len())..].to_vec());
    out.retain(|p| !p.is_empty());
    out
}

/// Where the extended group whose `(` is at `pat[open]` ends: the index
/// of its `)`.
fn group_end(pat: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open;
    while i < pat.len() {
        match pat[i] {
            b'\\' => i += 1,
            // As bash, a `[` with no `]` leaves the group unclosed.
            b'[' => match parse_bracket(pat, i + 1) {
                Some((_, next)) => {
                    i = next;
                    continue;
                }
                None => return None,
            },
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// A compiled pattern.
#[derive(Clone, Debug)]
pub struct Pattern {
    /// Sequences of tokens; 0 is the whole pattern, the others are the
    /// alternatives of extended groups.
    seqs: Vec<Vec<Tok>>,
    has_groups: bool,
    opts: MatchOpts,
}

impl Pattern {
    /// Compiles `pat` (in pattern form: `\` quotes the next byte).
    pub fn new(pat: &[u8], opts: MatchOpts) -> Pattern {
        let mut p = Pattern {
            seqs: vec![Vec::new()],
            has_groups: false,
            opts,
        };
        let top = p.parse_seq(pat);
        p.seqs[0] = top;
        p
    }

    fn parse_seq(&mut self, pat: &[u8]) -> Vec<Tok> {
        let mut toks = Vec::new();
        let mut i = 0;
        while i < pat.len() {
            let b = pat[i];
            if self.opts.extglob
                && matches!(b, b'?' | b'*' | b'+' | b'@' | b'!')
                && pat.get(i + 1) == Some(&b'(')
                && let Some(close) = group_end(pat, i + 1)
            {
                let kind = match b {
                    b'?' => Ext::Opt,
                    b'*' => Ext::Star,
                    b'+' => Ext::Plus,
                    b'@' => Ext::One,
                    _ => Ext::Not,
                };
                let mut alts = Vec::new();
                for alt in split_alts(&pat[i + 2..close]) {
                    let seq = self.parse_seq(alt);
                    self.seqs.push(seq);
                    alts.push(self.seqs.len() - 1);
                }
                self.has_groups = true;
                toks.push(Tok::Group(kind, alts));
                i = close + 1;
                continue;
            }
            match b {
                b'*' => {
                    if !matches!(toks.last(), Some(Tok::Star)) {
                        toks.push(Tok::Star);
                    }
                    i += 1;
                }
                b'?' => {
                    toks.push(Tok::Any);
                    i += 1;
                }
                b'[' => match parse_bracket(pat, i + 1) {
                    Some((br, next)) => {
                        toks.push(Tok::Bracket(Box::new(br)));
                        i = next;
                    }
                    None => {
                        toks.push(Tok::Char(b'[' as u32));
                        i += 1;
                    }
                },
                b'\\' if i + 1 < pat.len() => {
                    let (c, n) = decode_at(pat, i + 1);
                    toks.push(Tok::Char(c));
                    i += 1 + n;
                }
                _ => {
                    let (c, n) = decode_at(pat, i);
                    toks.push(Tok::Char(c));
                    i += n;
                }
            }
        }
        toks
    }

    /// Whether `text` matches all of the pattern.
    pub fn matches(&self, text: &[u8]) -> bool {
        self.matches_chars(&decode(text).0)
    }

    /// Whether the characters `text` (see [`decode`]) match all of the
    /// pattern.
    pub(crate) fn matches_chars(&self, text: &[u32]) -> bool {
        if self.opts.period && text.first() == Some(&(b'.' as u32)) && !self.has_groups {
            // Only a literal `.` matches a leading one.
            if !matches!(self.seqs[0].first(), Some(Tok::Char(c)) if *c == b'.' as u32) {
                return false;
            }
        }
        if self.has_groups {
            let mut m = Matcher {
                pat: self,
                text,
                memo: HashMap::new(),
            };
            m.ends(0, 0, 0).contains(&text.len())
        } else {
            self.simple(&self.seqs[0], text)
        }
    }

    fn single(&self, t: &Tok, c: u32) -> bool {
        match t {
            Tok::Char(x) => *x == c || (self.opts.nocase && lower(*x) == lower(c)),
            Tok::Any => true,
            Tok::Bracket(b) => b.matches(c, self.opts.nocase),
            _ => false,
        }
    }

    /// For each `i` in `0..=text.len()`, whether the pattern matches
    /// `text[..i]` (all of them in one pass). The `period` option is not
    /// applied.
    pub(crate) fn prefix_ends(&self, text: &[u32]) -> Vec<bool> {
        let mut out = vec![false; text.len() + 1];
        if self.has_groups {
            let mut m = Matcher {
                pat: self,
                text,
                memo: HashMap::new(),
            };
            for &e in m.ends(0, 0, 0).iter() {
                out[e] = true;
            }
            return out;
        }
        self.nfa(self.seqs[0].iter(), text.iter().copied(), &mut out);
        out
    }

    /// For each `i` in `0..=text.len()`, whether the pattern matches
    /// `text[i..]`. The `period` option is not applied.
    pub(crate) fn suffix_starts(&self, text: &[u32]) -> Vec<bool> {
        let n = text.len();
        let mut out = vec![false; n + 1];
        if self.has_groups {
            let mut m = Matcher {
                pat: self,
                text,
                memo: HashMap::new(),
            };
            for (i, o) in out.iter_mut().enumerate() {
                *o = m.ends(0, 0, i).binary_search(&n).is_ok();
            }
            return out;
        }
        // The same automaton, both reversed.
        let mut rev = vec![false; n + 1];
        self.nfa(
            self.seqs[0].iter().rev(),
            text.iter().rev().copied(),
            &mut rev,
        );
        for (i, r) in rev.into_iter().enumerate() {
            out[n - i] = r;
        }
        out
    }

    /// Runs the tokens (without groups) as an automaton over `text`,
    /// marking in `accept[i]` whether the first `i` characters match.
    fn nfa<'t>(
        &self,
        toks: impl Iterator<Item = &'t Tok>,
        text: impl Iterator<Item = u32>,
        accept: &mut [bool],
    ) {
        let toks: Vec<&Tok> = toks.collect();
        let m = toks.len();
        let closure = |set: &mut Vec<bool>| {
            for p in 0..m {
                if set[p] && matches!(toks[p], Tok::Star) {
                    set[p + 1] = true;
                }
            }
        };
        let mut cur = vec![false; m + 1];
        cur[0] = true;
        closure(&mut cur);
        accept[0] = cur[m];
        for (i, c) in text.enumerate() {
            let mut next = vec![false; m + 1];
            let mut any = false;
            for p in 0..m {
                if !cur[p] {
                    continue;
                }
                if matches!(toks[p], Tok::Star) {
                    next[p] = true;
                    any = true;
                } else if self.single(toks[p], c) {
                    next[p + 1] = true;
                    any = true;
                }
            }
            if !any {
                break;
            }
            closure(&mut next);
            accept[i + 1] = next[m];
            cur = next;
        }
    }

    /// Finds a match in `text`: the leftmost, and at it the longest or
    /// the shortest; `anchor_start`/`anchor_end`: it must start at the
    /// beginning, end at the end (as `${v/#pat}`, `${v/%pat}`). Returns
    /// byte offsets. The `period` option is not applied.
    pub fn find(
        &self,
        text: &[u8],
        longest: bool,
        anchor_start: bool,
        anchor_end: bool,
    ) -> Option<(usize, usize)> {
        let (chars, offs) = decode(text);
        let n = chars.len();
        if anchor_end && !anchor_start {
            let starts = self.suffix_starts(&chars);
            let mut it: Box<dyn Iterator<Item = usize>> = if longest {
                Box::new(0..=n)
            } else {
                Box::new((0..=n).rev())
            };
            return it.find(|&i| starts[i]).map(|i| (offs[i], offs[n]));
        }
        let last_start = if anchor_start { 0 } else { n };
        for s in 0..=last_start {
            let ends = self.prefix_ends(&chars[s..]);
            let pick = if anchor_end {
                ends[n - s].then_some(n - s)
            } else if longest {
                ends.iter().rposition(|&e| e)
            } else {
                ends.iter().position(|&e| e)
            };
            if let Some(len) = pick {
                return Some((offs[s], offs[s + len]));
            }
        }
        None
    }

    /// Matching without groups: backtracking to the last `*` only.
    fn simple(&self, toks: &[Tok], text: &[u32]) -> bool {
        let (mut p, mut t) = (0, 0);
        let mut star: Option<(usize, usize)> = None;
        while t < text.len() {
            if p < toks.len() {
                if let Tok::Star = toks[p] {
                    star = Some((p, t));
                    p += 1;
                    continue;
                }
                if self.single(&toks[p], text[t]) {
                    p += 1;
                    t += 1;
                    continue;
                }
            }
            match star {
                Some((sp, st)) => {
                    p = sp + 1;
                    t = st + 1;
                    star = Some((sp, st + 1));
                }
                None => return false,
            }
        }
        toks[p..].iter().all(|t| matches!(t, Tok::Star))
    }
}

/// Splits the inside of a group on its top-level `|`.
fn split_alts(s: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b'\\' => i += 1,
            b'[' => {
                if let Some((_, next)) = parse_bracket(s, i + 1) {
                    i = next;
                    continue;
                }
            }
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b'|' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&s[start..]);
    out
}

/// Matching with groups: the positions each piece can end at, memoized.
struct Matcher<'a> {
    pat: &'a Pattern,
    text: &'a [u32],
    memo: HashMap<(usize, usize, usize), std::rc::Rc<Vec<usize>>>,
}

impl Matcher<'_> {
    /// At position 0 of a name starting with `.` that only a literal `.`
    /// may match.
    fn guarded(&self, pos: usize) -> bool {
        pos == 0 && self.pat.opts.period && self.text.first() == Some(&(b'.' as u32))
    }

    /// Where `seqs[seq][i..]` can end when it starts at `pos`.
    fn ends(&mut self, seq: usize, i: usize, pos: usize) -> std::rc::Rc<Vec<usize>> {
        if let Some(r) = self.memo.get(&(seq, i, pos)) {
            return r.clone();
        }
        let pat = self.pat;
        let toks = &pat.seqs[seq];
        let n = self.text.len();
        let result: Vec<usize> = if i == toks.len() {
            vec![pos]
        } else {
            match &toks[i] {
                Tok::Star => {
                    let last = if self.guarded(pos) { pos } else { n };
                    let mut acc = Vec::new();
                    for q in pos..=last {
                        let e = self.ends(seq, i + 1, q);
                        acc.extend_from_slice(&e);
                    }
                    sort_dedup(acc)
                }
                Tok::Group(kind, alts) => {
                    let starts = self.group(*kind, alts, pos);
                    let mut acc = Vec::new();
                    for q in starts {
                        let e = self.ends(seq, i + 1, q);
                        acc.extend_from_slice(&e);
                    }
                    sort_dedup(acc)
                }
                t => {
                    if pos < n
                        && !(self.guarded(pos) && !matches!(t, Tok::Char(_)))
                        && pat.single(t, self.text[pos])
                    {
                        (*self.ends(seq, i + 1, pos + 1)).clone()
                    } else {
                        Vec::new()
                    }
                }
            }
        };
        let r = std::rc::Rc::new(result);
        self.memo.insert((seq, i, pos), r.clone());
        r
    }

    fn alts(&mut self, alts: &[usize], pos: usize) -> Vec<usize> {
        let mut acc = Vec::new();
        for &a in alts {
            acc.extend_from_slice(&self.ends(a, 0, pos));
        }
        sort_dedup(acc)
    }

    /// Where a group starting at `pos` can end.
    fn group(&mut self, kind: Ext, alts: &[usize], pos: usize) -> Vec<usize> {
        match kind {
            Ext::One => self.alts(alts, pos),
            Ext::Opt => {
                let mut v = self.alts(alts, pos);
                v.push(pos);
                sort_dedup(v)
            }
            Ext::Star | Ext::Plus => {
                let mut seen = vec![false; self.text.len() + 1];
                let mut work = vec![pos];
                let mut out = Vec::new();
                if kind == Ext::Star {
                    seen[pos] = true;
                    out.push(pos);
                }
                while let Some(r) = work.pop() {
                    for q in self.alts(alts, r) {
                        if !seen[q] {
                            seen[q] = true;
                            out.push(q);
                            work.push(q);
                        }
                    }
                }
                sort_dedup(out)
            }
            // As bash, `!(...)` never matches the leading `.` of a name
            // that only a literal `.` may match, not even empty.
            Ext::Not if self.guarded(pos) => Vec::new(),
            Ext::Not => {
                let hit = self.alts(alts, pos);
                let last = if self.guarded(pos) {
                    pos
                } else {
                    self.text.len()
                };
                (pos..=last)
                    .filter(|q| hit.binary_search(q).is_err())
                    .collect()
            }
        }
    }
}

fn sort_dedup(mut v: Vec<usize>) -> Vec<usize> {
    v.sort_unstable();
    v.dedup();
    v
}

// ---- helpers ----------------------------------------------------------------

/// Whether `pat` has an unquoted `*`, `?` or `[`.
pub fn has_magic(pat: &[u8]) -> bool {
    has_magic_with(pat, false)
}

/// Whether `pat` has an unquoted `*`, `?` or `[`, or (with `extglob`) an
/// extended group.
pub fn has_magic_with(pat: &[u8], extglob: bool) -> bool {
    let mut i = 0;
    // As bash, a `[` counts once a `]` follows it with no `/` between.
    let mut open = false;
    while i < pat.len() {
        match pat[i] {
            b'\\' => i += 1,
            b'*' | b'?' => return true,
            b'[' => open = true,
            b']' if open => return true,
            b'/' => open = false,
            b'+' | b'@' | b'!' if extglob && pat.get(i + 1) == Some(&b'(') => return true,
            _ => {}
        }
        i += 1;
    }
    false
}

/// Removes the quoting backslashes of a pattern.
pub fn unescape(pat: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pat.len());
    let mut i = 0;
    while i < pat.len() {
        if pat[i] == b'\\' && i + 1 < pat.len() {
            i += 1;
        }
        out.push(pat[i]);
        i += 1;
    }
    out
}

/// Puts a backslash before every byte a pattern would treat specially.
pub fn escape(text: &[u8], out: &mut Vec<u8>) {
    for &b in text {
        if matches!(
            b,
            b'*' | b'?'
                | b'['
                | b']'
                | b'\\'
                | b'('
                | b')'
                | b'|'
                | b'@'
                | b'+'
                | b'!'
                | b'-'
                | b'^'
                // Not special, but a quoted `/` keeps a `[` before it
                // open (`[a\/b]` is a pattern, `[a/b]` is not).
                | b'/'
        ) {
            out.push(b'\\');
        }
        out.push(b);
    }
}

/// Whether `text` matches all of `pat`, with extended groups and case
/// sensitivity.
pub fn matches(pat: &[u8], text: &[u8]) -> bool {
    matches_with(
        pat,
        text,
        MatchOpts {
            extglob: true,
            ..MatchOpts::default()
        },
    )
}

/// Whether `text` matches all of `pat`.
pub fn matches_with(pat: &[u8], text: &[u8], opts: MatchOpts) -> bool {
    Pattern::new(pat, opts).matches(text)
}

// ---- file names -------------------------------------------------------------

/// Splits a file name pattern on its `/`s (not those in extended groups).
fn components(pat: &[u8], extglob: bool) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    let mut i = 0;
    while i < pat.len() {
        match pat[i] {
            // A quoted `/` still separates.
            b'\\' if depth == 0 && pat.get(i + 1) == Some(&b'/') => {
                out.push(&pat[start..i]);
                start = i + 2;
                i += 1;
            }
            b'\\' => i += 1,
            b'(' if extglob && i > 0 && matches!(pat[i - 1], b'?' | b'*' | b'+' | b'@' | b'!') => {
                depth += 1
            }
            b'(' if depth > 0 => depth += 1,
            b')' if depth > 0 => depth -= 1,
            b'/' if depth == 0 => {
                out.push(&pat[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&pat[start..]);
    out
}

fn is_dir_entry(path: &[u8], ft: Option<oscall::fs::FileType>, follow: bool) -> bool {
    use oscall::fs::FileType;
    match ft {
        Some(FileType::Directory) => true,
        Some(FileType::Symlink) if !follow => false,
        Some(FileType::File | FileType::Fifo | FileType::Socket) => false,
        Some(FileType::BlockDevice | FileType::CharDevice) => false,
        _ => {
            if follow {
                oscall::fs::metadata(path).is_ok_and(|m| m.is_dir())
            } else {
                oscall::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
            }
        }
    }
}

/// The entries of `dir` (`base`, `""` for the current directory), with
/// whether each is a directory and whether it is one through a link.
fn list(base: &[u8]) -> Vec<(Vec<u8>, Option<oscall::fs::FileType>)> {
    let dir: &[u8] = if base.is_empty() { b"." } else { base };
    let Ok(mut d) = oscall::fs::Dir::open(dir) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    while let Ok(Some(e)) = d.next() {
        names.push((e.name().to_vec(), e.file_type()));
    }
    names.sort_by(|a, b| a.0.cmp(&b.0));
    names
}

/// `**`: every entry under `base`, recursively, not following links to
/// directories. `dirs_only`: only directories, each with a `/` (and with
/// `links`, links to directories too, not walked into).
fn walk(base: &[u8], o: &GlobOpts, dirs_only: bool, links: bool, out: &mut Vec<Vec<u8>>) {
    let hidden_ok = o.dotglob || !o.ignore.is_empty();
    for (name, ft) in list(base) {
        if name.first() == Some(&b'.') && !hidden_ok {
            continue;
        }
        let mut p = base.to_vec();
        p.extend_from_slice(&name);
        let real_dir = is_dir_entry(&p, ft, false);
        if dirs_only {
            if real_dir || (links && is_dir_entry(&p, ft, true)) {
                let mut d = p.clone();
                d.push(b'/');
                out.push(d.clone());
                if real_dir {
                    walk(&d, o, true, links, out);
                }
            }
        } else {
            out.push(p.clone());
            if real_dir {
                p.push(b'/');
                walk(&p, o, false, false, out);
            }
        }
    }
}

/// Expands a file name pattern. Returns the sorted matches, empty when
/// nothing matches.
pub fn glob(pat: &[u8]) -> Vec<Vec<u8>> {
    glob_with(pat, &GlobOpts::default())
}

/// Expands a file name pattern with options. Returns the sorted matches,
/// empty when nothing matches.
pub fn glob_with(pat: &[u8], o: &GlobOpts) -> Vec<Vec<u8>> {
    let absolute = pat.first() == Some(&b'/');
    let mut comps: Vec<&[u8]> = components(pat, o.extglob)
        .into_iter()
        .filter(|c| !c.is_empty())
        .collect();
    // `**/**` is `**`, as bash reads it (what comes before is then
    // a pattern: see below).
    let mut collapsed = false;
    if o.globstar {
        let n = comps.len();
        comps.dedup_by(|a, b| *a == b"**" && *b == b"**");
        collapsed = comps.len() != n;
    }
    // A component with a pattern has been seen: as bash, the directory
    // a final `**` starts from is then given without its `/`.
    let mut magic_before = collapsed;
    let dotglob = o.dotglob || !o.ignore.is_empty();
    let mopts = MatchOpts {
        extglob: o.extglob,
        nocase: o.nocase,
        period: !dotglob,
    };
    // `pat/`: only directories, as `pat/` too.
    let dirs = pat.ends_with(b"/");
    let mut bases: Vec<Vec<u8>> = vec![if absolute { b"/".to_vec() } else { Vec::new() }];
    for (i, comp) in comps.iter().enumerate() {
        let final_comp = i + 1 == comps.len();
        let last = final_comp && !dirs;
        let mut next = Vec::new();
        if o.globstar && *comp == b"**" {
            for base in &bases {
                if last {
                    if !base.is_empty() && base != b"/" {
                        let mut b = base.clone();
                        if magic_before && b.len() > 1 {
                            b.pop();
                        }
                        next.push(b);
                    }
                    walk(base, o, false, false, &mut next);
                } else {
                    if !(final_comp && (base.is_empty() || base == b"/")) {
                        next.push(base.clone());
                    }
                    walk(base, o, true, final_comp, &mut next);
                }
            }
            bases = next;
            magic_before = true;
            continue;
        }
        if !has_magic_with(comp, o.extglob) {
            for base in &bases {
                let mut p = base.clone();
                p.extend_from_slice(&unescape(comp));
                if last {
                    if oscall::fs::symlink_metadata(&p[..]).is_ok() {
                        next.push(p);
                    }
                } else if (!final_comp && !magic_before)
                    || oscall::fs::metadata(&p[..]).is_ok_and(|m| m.is_dir())
                {
                    p.push(b'/');
                    next.push(p);
                }
            }
            bases = next;
            continue;
        }
        magic_before = true;
        let pattern = Pattern::new(comp, mopts);
        // `@(.?)`: a group with alternatives starting with `.`; `.` and
        // `..` are names only those match (as bash).
        let dot_alts = if o.extglob
            && matches!(comp.first(), Some(b'?' | b'*' | b'+' | b'@'))
            && comp.get(1) == Some(&b'(')
            && let Some(e) = group_end(comp, 1)
        {
            let alts: Vec<&[u8]> = comp[2..e]
                .split(|&b| b == b'|')
                .filter(|a| a.first() == Some(&b'.'))
                .collect();
            (!alts.is_empty()).then(|| {
                let mut p = b"@(".to_vec();
                p.extend_from_slice(&alts.join(&b'|'));
                p.push(b')');
                p.extend_from_slice(&comp[e + 1..]);
                Pattern::new(&p, mopts)
            })
        } else {
            None
        };
        let explicit_dot = comp.first() == Some(&b'.')
            || (comp.starts_with(b"\\.") && comp.len() > 1)
            || dot_alts.is_some();
        for base in &bases {
            let mut entries = list(base);
            if o.no_skipdots && o.ignore.is_empty() && explicit_dot {
                entries.push((b".".to_vec(), None));
                entries.push((b"..".to_vec(), None));
                entries.sort_by(|a, b| a.0.cmp(&b.0));
            }
            for (name, ft) in entries {
                if let Some(dp) = &dot_alts
                    && (name == b"." || name == b"..")
                    && !dp.matches(&name)
                {
                    continue;
                }
                if !pattern.matches(&name) {
                    continue;
                }
                let mut p = base.clone();
                p.extend_from_slice(&name);
                if !last {
                    if !is_dir_entry(&p, ft, true) {
                        continue;
                    }
                    p.push(b'/');
                }
                next.push(p);
            }
        }
        bases = next;
        if bases.is_empty() {
            break;
        }
    }
    if dirs && comps.is_empty() {
        bases.clear();
    }
    if !o.ignore.is_empty() {
        let ignore: Vec<Pattern> = o
            .ignore
            .iter()
            .map(|p| {
                Pattern::new(
                    p,
                    MatchOpts {
                        extglob: o.extglob,
                        ..MatchOpts::default()
                    },
                )
            })
            .collect();
        bases.retain(|b| {
            let name = b.strip_suffix(b"/").unwrap_or(b);
            let lastc = name.rsplit(|&c| c == b'/').next().unwrap_or(name);
            lastc != b"." && lastc != b".." && !ignore.iter().any(|p| p.matches(b))
        });
    }
    // Sorted; as bash, a name reached twice (`**/a/**`) is kept twice.
    sort_matches(&mut bases, o.sort);
    bases
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ext(pat: &str, text: &str) -> bool {
        matches_with(
            pat.as_bytes(),
            text.as_bytes(),
            MatchOpts {
                extglob: true,
                ..MatchOpts::default()
            },
        )
    }

    #[test]
    fn basic_matching() {
        assert!(matches(b"*.rs", b"main.rs"));
        assert!(!matches(b"*.rs", b"main.c"));
        assert!(matches(b"a?c", b"abc"));
        assert!(matches(b"[a-c]x", b"bx"));
        assert!(!matches(b"[!a-c]x", b"bx"));
        assert!(matches(b"[[:digit:]]*", b"9lives"));
        assert!(matches(b"*", b""));
        assert!(matches(b"a*b*c", b"aXXbYYc"));
        assert!(!matches(b"a*b*c", b"aXXbYY"));
        assert!(matches(b"\\*", b"*"));
        assert!(!matches(b"\\*", b"x"));
        assert!(matches(b"[x", b"[x"));
    }

    #[test]
    fn brackets() {
        // Expected values from bash 5.3.
        let cases: &[(&str, &str, bool)] = &[
            ("[z-a]", "a", false),
            ("[]]", "]", true),
            ("[]a]", "a", true),
            ("[a-]", "-", true),
            ("[!a]", "b", true),
            ("[^a]", "b", true),
            ("[!]", "!", false),
            ("[[:foo:]]", "a", false),
            ("[[:alpha:]", "a", false),
            ("[\\]]", "]", true),
            ("[\\]", "\\", false),
            ("?", "é", true),
            ("[é]", "é", true),
            ("[[.a.]]b", "ab", true),
            ("[[=a=]]", "a", true),
            ("[", "[", true),
            ("[a", "[a", true),
            ("a[", "ab", false),
            ("a]", "a]", true),
            ("[]-]-", "--", true),
            ("[[:upper:][:digit:]]", "7", true),
            ("[a-cx-z]", "y", true),
            ("[!a-cx-z]", "y", false),
        ];
        for (p, t, want) in cases {
            assert_eq!(matches(p.as_bytes(), t.as_bytes()), *want, "{p} vs {t}");
        }
    }

    #[test]
    fn extended() {
        // Expected values from bash 5.3.
        let cases: &[(&str, &str, bool)] = &[
            ("@(abc|x)", "abc", true),
            ("+(ab)", "abab", true),
            ("*(ab)", "", true),
            ("!(a)", "x", true),
            ("!(a)", "a", false),
            ("!(a)*", "abc", true),
            ("!(*.h)", "foo.c", true),
            ("!(*.h)", "foo.h", false),
            ("*(a|aa)b", "aaab", true),
            ("?(a)b", "ab", true),
            ("?(a)b", "b", true),
            ("?(a)b", "aab", false),
            ("a\\(b", "a(b", true),
            ("@(a|ab)@(c|bcd)", "abcd", true),
            ("+(f|o)", "foo", true),
            ("!(foo)", "foo", false),
            ("@(f@(o|x))", "fo", true),
            ("a\\|b", "a|b", true),
            ("+([0-9]).+([0-9])", "12.345", true),
            ("+([0-9]).+([0-9])", "12.", false),
            ("@(a", "@(a", true),
            ("*(", "*(", true),
        ];
        for (p, t, want) in cases {
            assert_eq!(ext(p, t), *want, "{p} vs {t}");
        }
        // Without extglob, groups are plain text.
        assert!(!matches_with(b"@(a|b)", b"a", MatchOpts::default()));
        assert!(matches_with(b"@(a|b)", b"@(a|b)", MatchOpts::default()));
    }

    #[test]
    fn case_and_period() {
        let nc = MatchOpts {
            nocase: true,
            ..MatchOpts::default()
        };
        assert!(matches_with(b"abc", b"ABC", nc));
        assert!(matches_with(b"[a-c]*", b"ABC", nc));
        assert!(matches_with(b"[!x]", b"A", nc));
        assert!(!matches_with(b"[!a]", b"A", nc));
        let per = MatchOpts {
            period: true,
            extglob: true,
            ..MatchOpts::default()
        };
        assert!(!matches_with(b"*", b".x", per));
        assert!(!matches_with(b"?x", b".x", per));
        assert!(matches_with(b".*", b".x", per));
        assert!(!matches_with(b"!(*.c)", b".h", per));
        assert!(matches_with(b"@(.x|a.c)", b".x", per));
        assert!(matches_with(b"?(.)x", b".x", per));
        assert!(matches_with(b"*", b"a.x", per));
    }

    #[test]
    fn no_exponential_backtracking() {
        let start = std::time::Instant::now();
        let text = "a".repeat(5000);
        let pat = "*a*a*a*a*a*a*a*a*a*a*b";
        assert!(!matches(pat.as_bytes(), text.as_bytes()));
        let text = "a".repeat(300);
        assert!(!ext("*(a|aa|aaa)b", &text));
        assert!(ext("+(a|aa)", &text));
        assert!(!ext("@(*a*a*a*a*b)", &text[..120]));
        assert!(!ext("!(*a)b", &text[..200]));
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "took {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn prefixes_suffixes_and_find() {
        let texts = ["", "a", "abcabc", "a.b.c", "xaayaa", "é/é/x"];
        let pats = [
            "*", "a*", "*c", "*.", ".*", "a?c", "[ab]*", "*a*", "@(a|ab)", "+(a|b)c", "!(*.*)",
            "*/", "?",
        ];
        let opts = MatchOpts {
            extglob: true,
            ..MatchOpts::default()
        };
        for p in pats {
            let pat = Pattern::new(p.as_bytes(), opts);
            for t in texts {
                let chars = decode(t.as_bytes()).0;
                let pre = pat.prefix_ends(&chars);
                let suf = pat.suffix_starts(&chars);
                for i in 0..=chars.len() {
                    assert_eq!(
                        pre[i],
                        pat.matches_chars(&chars[..i]),
                        "{p} prefix {i} of {t}"
                    );
                    assert_eq!(
                        suf[i],
                        pat.matches_chars(&chars[i..]),
                        "{p} suffix {i} of {t}"
                    );
                }
            }
        }
        let p = Pattern::new(b"b*", opts);
        assert_eq!(p.find(b"abcabc", true, false, false), Some((1, 6)));
        assert_eq!(p.find(b"abcabc", false, false, false), Some((1, 2)));
        assert_eq!(p.find(b"abcabc", true, true, false), None);
        let p = Pattern::new(b"c", opts);
        assert_eq!(p.find(b"abcabc", true, false, true), Some((5, 6)));
        let p = Pattern::new(b"*", opts);
        assert_eq!(p.find("é".as_bytes(), true, false, false), Some((0, 2)));
    }

    #[test]
    fn magic_and_escape() {
        assert!(has_magic(b"a*"));
        assert!(!has_magic(b"a\\*"));
        assert!(has_magic_with(b"@(a)", true));
        assert!(!has_magic_with(b"@(a)", false));
        let mut e = Vec::new();
        escape(b"a*b", &mut e);
        assert_eq!(e, b"a\\*b");
        assert_eq!(unescape(&e), b"a*b");
    }

    #[test]
    fn split_components() {
        assert_eq!(
            components(b"a/@(b/c|d)/e", true),
            vec![&b"a"[..], b"@(b/c|d)", b"e"]
        );
        assert_eq!(components(b"/x/", false), vec![&b""[..], b"x", b""]);
    }
}
