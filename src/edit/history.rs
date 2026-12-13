//! The command history: the list, `HISTCONTROL`/`HISTIGNORE` filtering,
//! the history file, and history expansion (`!!`, `!$`, `^old^new`...).

use crate::glob;

/// The history list.
#[derive(Clone, Debug)]
pub struct History {
    /// The entries, oldest first.
    pub entries: Vec<Vec<u8>>,
    /// History number of `entries[0]` (numbers go on growing when old
    /// entries are dropped).
    pub base: usize,
    /// Entries before this index are already in the history file (for
    /// `history -a`).
    pub saved: usize,
    /// When each entry was added (seconds since the epoch; 0: unknown;
    /// negative: read then from a file that had no time for it), as long
    /// as `entries`.
    pub times: Vec<i64>,
    /// How many entries of the history file this shell has seen (for
    /// `history -n`).
    pub file_lines: usize,
    /// Entries not saved yet were dropped (`HISTSIZE`): saving rewrites
    /// the file rather than appending.
    pub stifled: bool,
    /// The line being run was added to the list (it is the newest
    /// entry): `history -s` and `fc` take its place.
    pub last_added: bool,
}

impl Default for History {
    fn default() -> Self {
        History {
            entries: Vec::new(),
            base: 1,
            saved: 0,
            times: Vec::new(),
            file_lines: 0,
            stifled: false,
            last_added: false,
        }
    }
}

/// What filters lines on their way into the list.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    /// `ignorespace`
    pub ignore_space: bool,
    /// `ignoredups`
    pub ignore_dups: bool,
    /// `erasedups`
    pub erase_dups: bool,
    /// `HISTIGNORE` patterns (`&` is the previous entry).
    pub ignore: Vec<Vec<u8>>,
    /// `HISTSIZE`: `None` for no limit.
    pub size: Option<usize>,
}

impl Filter {
    /// From the values of `HISTCONTROL`, `HISTIGNORE` and `HISTSIZE`.
    pub fn new(control: Option<&[u8]>, ignore: Option<&[u8]>, size: Option<&[u8]>) -> Filter {
        let mut f = Filter {
            size: parse_size(size, 500),
            ..Filter::default()
        };
        for w in control.unwrap_or_default().split(|&c| c == b':') {
            match w {
                b"ignorespace" => f.ignore_space = true,
                b"ignoredups" => f.ignore_dups = true,
                b"ignoreboth" => {
                    f.ignore_space = true;
                    f.ignore_dups = true;
                }
                b"erasedups" => f.erase_dups = true,
                _ => {}
            }
        }
        if let Some(ig) = ignore {
            f.ignore = split_unescaped_colons(ig);
        }
        f
    }
}

/// A `HISTSIZE`-like value: unset or not a number gives `default`,
/// negative gives no limit.
pub fn parse_size(v: Option<&[u8]>, default: usize) -> Option<usize> {
    match v.and_then(|v| std::str::from_utf8(v).ok()?.trim().parse::<i64>().ok()) {
        None => Some(default),
        Some(n) if n < 0 => None,
        Some(n) => Some(n as usize),
    }
}

fn split_unescaped_colons(s: &[u8]) -> Vec<Vec<u8>> {
    let mut out = vec![Vec::new()];
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'\\' && s.get(i + 1) == Some(&b':') {
            out.last_mut().unwrap().push(b':');
            i += 2;
            continue;
        }
        if s[i] == b':' {
            out.push(Vec::new());
        } else {
            out.last_mut().unwrap().push(s[i]);
        }
        i += 1;
    }
    out.retain(|p| !p.is_empty());
    out
}

impl History {
    /// The history number of entry `i`.
    pub fn number(&self, i: usize) -> usize {
        self.base + i
    }

    /// The index of history number `n`.
    pub fn index(&self, n: usize) -> Option<usize> {
        n.checked_sub(self.base).filter(|&i| i < self.entries.len())
    }

    /// Adds a line as `filter` says. Returns whether it was added.
    pub fn add(&mut self, line: &[u8], filter: &Filter) -> bool {
        if line.iter().all(u8::is_ascii_whitespace) {
            return false;
        }
        if filter.ignore_space && line[0] == b' ' {
            return false;
        }
        let prev = self.entries.last();
        if filter.ignore_dups && prev.is_some_and(|p| p == line) {
            return false;
        }
        for pat in &filter.ignore {
            if pat == b"&" {
                if prev.is_some_and(|p| p == line) {
                    return false;
                }
            } else if glob::matches(pat, line) {
                return false;
            }
        }
        if filter.erase_dups {
            let mut i = 0;
            while i < self.entries.len() {
                if self.entries[i] == line {
                    self.delete(i);
                } else {
                    i += 1;
                }
            }
        }
        self.push(line.to_vec(), crate::tz::now());
        if let Some(n) = filter.size {
            self.trim(n);
        }
        true
    }

    /// Adds an entry as it is, added at time `t`.
    pub fn push(&mut self, line: Vec<u8>, t: i64) {
        self.times.resize(self.entries.len(), 0);
        self.entries.push(line);
        self.times.push(t);
    }

    /// Removes the newest entry.
    pub fn pop(&mut self) -> Option<Vec<u8>> {
        self.times.resize(self.entries.len(), 0);
        self.times.pop();
        let e = self.entries.pop();
        self.saved = self.saved.min(self.entries.len());
        e
    }

    /// When entry `i` was added (or read, for one that came from a file
    /// without a time); 0: unknown.
    pub fn time(&self, i: usize) -> i64 {
        self.times.get(i).copied().unwrap_or(0).abs()
    }

    /// Keeps the newest `n` entries.
    pub fn trim(&mut self, n: usize) {
        if self.entries.len() > n {
            let drop = self.entries.len() - n;
            self.times.resize(self.entries.len(), 0);
            self.entries.drain(..drop);
            self.times.drain(..drop);
            self.base += drop;
            if drop > self.saved {
                self.stifled = true;
            }
            self.saved = self.saved.saturating_sub(drop);
        }
    }

    /// Deletes entry `i`.
    pub fn delete(&mut self, i: usize) {
        if i < self.entries.len() {
            self.times.resize(self.entries.len(), 0);
            self.entries.remove(i);
            self.times.remove(i);
            if i < self.saved {
                self.saved -= 1;
            }
        }
    }

    /// Empties the list.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.times.clear();
        self.saved = 0;
    }

    /// Adds the entries of a history file's contents: `#` and digits is
    /// the time of the entry that follows; with `multiline`, the lines
    /// between two times are one entry (as `lithist` writes them).
    /// Returns how many entries it had.
    pub fn read(&mut self, data: &[u8], multiline: bool) -> usize {
        let mut count = 0;
        let mut t = 0i64;
        let now = crate::tz::now();
        let mut timed = false;
        let mut cur: Option<Vec<u8>> = None;
        let mut flush = |h: &mut History, cur: &mut Option<Vec<u8>>, t: &mut i64| {
            if let Some(mut e) = cur.take() {
                while e.ends_with(b"\n") {
                    e.pop();
                }
                if !e.is_empty() {
                    // An entry without a time shows the time it is read,
                    // and is written back without one.
                    h.push(e, if *t == 0 { -now } else { *t });
                    count += 1;
                }
                *t = 0;
            }
        };
        for line in data.split(|&c| c == b'\n') {
            if line.len() > 1 && line[0] == b'#' && line[1..].iter().all(u8::is_ascii_digit) {
                flush(self, &mut cur, &mut t);
                t = std::str::from_utf8(&line[1..])
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                timed = true;
                continue;
            }
            if multiline
                && timed
                && let Some(e) = cur.as_mut()
            {
                e.push(b'\n');
                e.extend_from_slice(line);
                continue;
            }
            flush(self, &mut cur, &mut t);
            if line.is_empty() {
                continue;
            }
            cur = Some(line.to_vec());
        }
        flush(self, &mut cur, &mut t);
        self.saved = self.entries.len();
        count
    }

    /// The entries from `from` on, as a history file holds them; with
    /// `stamps`, each after a `#<time>` line.
    pub fn serialize(&self, from: usize, stamps: bool) -> Vec<u8> {
        let mut out = Vec::new();
        for (i, e) in self.entries.iter().enumerate().skip(from) {
            let t = self.times.get(i).copied().unwrap_or(0);
            if stamps && t >= 0 {
                let t = if t == 0 { crate::tz::now() } else { t };
                out.extend_from_slice(format!("#{t}\n").as_bytes());
            }
            out.extend_from_slice(e);
            out.push(b'\n');
        }
        out
    }
}

/// Keeps the last `max` lines of a history file's contents (timestamp
/// lines are not counted, and stay with the line they are for).
pub fn truncate_lines(data: &[u8], max: usize) -> &[u8] {
    let is_stamp = |l: &[u8]| l.len() > 1 && l[0] == b'#' && l[1..].iter().all(u8::is_ascii_digit);
    // Starts of the lines.
    let mut starts = vec![0];
    for (i, &c) in data.iter().enumerate() {
        if c == b'\n' && i + 1 < data.len() {
            starts.push(i + 1);
        }
    }
    if data.is_empty() {
        return data;
    }
    let line = |k: usize| {
        let s = starts[k];
        let e = starts.get(k + 1).map_or(data.len(), |&e| e - 1);
        &data[s..e]
    };
    if max == 0 {
        return &[];
    }
    let mut count = 0;
    for k in (0..starts.len()).rev() {
        if is_stamp(line(k)) {
            continue;
        }
        count += 1;
        if count == max {
            let k = if k > 0 && is_stamp(line(k - 1)) {
                k - 1
            } else {
                k
            };
            return &data[starts[k]..];
        }
    }
    data
}

/// Splits a command line into the words history expansion counts:
/// blank-separated, quotes kept together, and runs of `;&|<>()` on their
/// own.
pub fn split_words(line: &[u8]) -> Vec<Vec<u8>> {
    let mut words = Vec::new();
    let mut cur = Vec::new();
    let mut i = 0;
    let meta = |c: u8| b";&|<>()".contains(&c);
    while i < line.len() {
        let c = line[i];
        if c.is_ascii_whitespace() {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            i += 1;
        } else if meta(c) {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            let s = i;
            while i < line.len() && meta(line[i]) {
                i += 1;
            }
            words.push(line[s..i].to_vec());
        } else if c == b'\\' {
            cur.push(c);
            if let Some(&n) = line.get(i + 1) {
                cur.push(n);
            }
            i += 2;
        } else if c == b'\'' || c == b'"' || c == b'`' {
            let s = i;
            i += 1;
            while i < line.len() && line[i] != c {
                if line[i] == b'\\' && c != b'\'' {
                    i += 1;
                }
                i += 1;
            }
            i = (i + 1).min(line.len());
            cur.extend_from_slice(&line[s..i]);
        } else {
            cur.push(c);
            i += 1;
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

/// What history expansion remembers between lines: the last `:s`
/// strings and the last `!?string?`.
#[derive(Clone, Debug, Default)]
pub struct ExpandState {
    /// Last `:s/old/new/`.
    pub subst: Option<(Vec<u8>, Vec<u8>)>,
    /// Last `!?string?` searched for.
    pub search: Vec<u8>,
}

/// The result of history expansion of a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expanded {
    /// No `!` or `^` designator in the line.
    Unchanged,
    /// The line with its designators replaced.
    Changed(Vec<u8>),
    /// As `Changed`, but a `:p` asks to print it, not run it.
    Print(Vec<u8>),
}

struct Exp<'a> {
    line: &'a [u8],
    i: usize,
    hist: &'a [Vec<u8>],
    base: usize,
    st: &'a mut ExpandState,
    print: bool,
}

fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

impl Exp<'_> {
    fn peek(&self) -> Option<u8> {
        self.line.get(self.i).copied()
    }

    /// An event: returns the line it designates.
    fn event(&mut self, sofar: &[u8]) -> Result<Vec<u8>, String> {
        let start = self.i - 1;
        let last = || self.hist.last().cloned();
        let not_found = |s: &[u8]| format!("{}: event not found", lossy(s));
        match self.peek() {
            Some(b'!') => {
                self.i += 1;
                last().ok_or_else(|| not_found(b"!!"))
            }
            Some(b'#') => {
                self.i += 1;
                Ok(sofar.to_vec())
            }
            Some(c)
                if c.is_ascii_digit()
                    || c == b'-' && self.line.get(self.i + 1).is_some_and(u8::is_ascii_digit) =>
            {
                let s = self.i;
                self.i += 1;
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.i += 1;
                }
                let text = &self.line[s..self.i];
                let n: i64 = std::str::from_utf8(text)
                    .ok()
                    .and_then(|t| t.parse().ok())
                    .unwrap_or(0);
                let idx = if n < 0 {
                    self.hist.len().checked_sub(n.unsigned_abs() as usize)
                } else {
                    (n as usize)
                        .checked_sub(self.base)
                        .filter(|&i| i < self.hist.len())
                };
                idx.map(|i| self.hist[i].clone())
                    .ok_or_else(|| not_found(&self.line[start..self.i]))
            }
            Some(b'?') => {
                self.i += 1;
                let s = self.i;
                while self.peek().is_some_and(|c| c != b'?' && c != b'\n') {
                    self.i += 1;
                }
                let mut q = self.line[s..self.i].to_vec();
                if self.peek() == Some(b'?') {
                    self.i += 1;
                }
                if q.is_empty() {
                    q = self.st.search.clone();
                }
                self.st.search = q.clone();
                self.hist
                    .iter()
                    .rev()
                    .find(|e| contains(e, &q))
                    .cloned()
                    .ok_or_else(|| not_found(&self.line[start..self.i]))
            }
            // `!$`, `!^`, `!*`, `!:...`: words of the previous command.
            Some(b'$' | b'^' | b'*' | b':' | b'%') => {
                last().ok_or_else(|| not_found(&self.line[start..self.i]))
            }
            _ => {
                let s = self.i;
                while self
                    .peek()
                    .is_some_and(|c| !c.is_ascii_whitespace() && !b":;&|<>()\"'`".contains(&c))
                {
                    self.i += 1;
                }
                let q = &self.line[s..self.i];
                self.hist
                    .iter()
                    .rev()
                    .find(|e| e.starts_with(q))
                    .cloned()
                    .ok_or_else(|| not_found(&self.line[start..self.i]))
            }
        }
    }

    fn number(&mut self) -> Option<usize> {
        let s = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        std::str::from_utf8(&self.line[s..self.i])
            .ok()?
            .parse()
            .ok()
    }

    /// A word designator, if one follows. Returns the selected words
    /// joined by spaces.
    fn designator(&mut self, ev: &[u8]) -> Result<Option<Vec<u8>>, String> {
        let save = self.i;
        let colon = self.peek() == Some(b':');
        let c = if colon {
            self.line.get(self.i + 1).copied()
        } else {
            self.peek()
        };
        let Some(c) = c else { return Ok(None) };
        if !(c.is_ascii_digit() || b"^$*-%".contains(&c)) || (!colon && c.is_ascii_digit()) {
            return Ok(None);
        }
        if colon {
            self.i += 1;
        }
        let words = split_words(ev);
        let last = words.len().saturating_sub(1);
        let bad = |s: &Self| format!("{}: bad word specifier", lossy(&s.line[save..s.i]));
        let (from, to): (usize, Option<usize>) = match c {
            b'*' => {
                self.i += 1;
                if words.len() <= 1 {
                    return Ok(Some(Vec::new()));
                }
                (1, Some(last))
            }
            b'%' => {
                self.i += 1;
                let w = self.st.search.clone();
                return Ok(Some(
                    words
                        .into_iter()
                        .find(|x| contains(x, &w))
                        .unwrap_or_default(),
                ));
            }
            _ => {
                let from = match c {
                    b'^' => {
                        self.i += 1;
                        1
                    }
                    b'$' => {
                        self.i += 1;
                        last
                    }
                    b'-' => 0,
                    _ => self.number().unwrap_or(0),
                };
                if self.peek() == Some(b'*') {
                    self.i += 1;
                    if from > last {
                        return Ok(Some(Vec::new()));
                    }
                    (from, Some(last))
                } else if self.peek() == Some(b'-') {
                    self.i += 1;
                    let to = match self.peek() {
                        Some(b'$') => {
                            self.i += 1;
                            Some(last)
                        }
                        Some(d) if d.is_ascii_digit() => self.number(),
                        Some(b'^') => {
                            self.i += 1;
                            Some(1)
                        }
                        // `x-`: up to the word before the last.
                        _ => {
                            if last == 0 {
                                return Err(bad(self));
                            }
                            Some(last - 1)
                        }
                    };
                    (from, to)
                } else {
                    (from, Some(from))
                }
            }
        };
        let to = to.unwrap_or(last);
        if from > to || to >= words.len() {
            return Err(bad(self));
        }
        Ok(Some(words[from..=to].join(&b' ')))
    }

    /// Modifiers (`:h`, `:s/a/b/`...) applied to `text`.
    fn modifiers(&mut self, mut text: Vec<u8>) -> Result<Vec<u8>, String> {
        while self.peek() == Some(b':') {
            let start = self.i;
            let failed = |x: &Self| {
                let end = x.i.min(x.line.len());
                let t = x.line[start..end]
                    .strip_suffix(b"\n")
                    .unwrap_or(&x.line[start..end]);
                format!("{}: substitution failed", lossy(t))
            };
            let Some(&m) = self.line.get(self.i + 1) else {
                break;
            };
            let mut global = false;
            let mut m = m;
            let mut skip = 2;
            if m == b'g' || m == b'a' {
                global = true;
                m = match self.line.get(self.i + 2) {
                    Some(&x) => x,
                    None => break,
                };
                skip = 3;
            }
            match m {
                b'h' => {
                    if let Some(p) = text.iter().rposition(|&c| c == b'/') {
                        text.truncate(if p == 0 { 1 } else { p });
                    }
                }
                b't' => {
                    if let Some(p) = text.iter().rposition(|&c| c == b'/') {
                        text.drain(..=p);
                    }
                }
                b'r' => {
                    if let Some(p) = text.iter().rposition(|&c| c == b'.' || c == b'/')
                        && text[p] == b'.'
                    {
                        text.truncate(p);
                    }
                }
                b'e' => match text.iter().rposition(|&c| c == b'.' || c == b'/') {
                    Some(p) if text[p] == b'.' => {
                        text.drain(..p);
                    }
                    _ => text.clear(),
                },
                b'p' => self.print = true,
                b'q' => text = quote(&text),
                b'x' => {
                    text = split_words(&text)
                        .iter()
                        .map(|w| quote(w))
                        .collect::<Vec<_>>()
                        .join(&b' ')
                }
                b's' | b'&' => {
                    self.i += skip;
                    let (old, new) = if m == b's' {
                        let Some(d) = self.peek() else {
                            return Err(failed(self));
                        };
                        self.i += 1;
                        let mut old = self.delimited(d);
                        let new_raw = self.delimited(d);
                        if old.is_empty() {
                            old = match &self.st.subst {
                                Some((o, _)) => o.clone(),
                                None => self.st.search.clone(),
                            };
                        }
                        // `&` in the replacement is the old text.
                        let mut new = Vec::new();
                        let mut k = 0;
                        while k < new_raw.len() {
                            if new_raw[k] == b'\\' && new_raw.get(k + 1) == Some(&b'&') {
                                new.push(b'&');
                                k += 2;
                            } else if new_raw[k] == b'&' {
                                new.extend_from_slice(&old);
                                k += 1;
                            } else {
                                new.push(new_raw[k]);
                                k += 1;
                            }
                        }
                        (old, new)
                    } else {
                        match &self.st.subst {
                            Some(s) => s.clone(),
                            None => return Err(failed(self)),
                        }
                    };
                    self.st.subst = Some((old.clone(), new.clone()));
                    if old.is_empty() || !contains(&text, &old) {
                        return Err(failed(self));
                    }
                    text = replace(&text, &old, &new, global);
                    continue;
                }
                _ => break,
            }
            self.i += skip;
        }
        Ok(text)
    }

    /// Text up to the delimiter `d` (consumed) or the end of the line;
    /// `\d` is a literal `d`.
    fn delimited(&mut self, d: u8) -> Vec<u8> {
        let mut out = Vec::new();
        while let Some(c) = self.peek() {
            if c == b'\n' {
                break;
            }
            if c == b'\\' && self.line.get(self.i + 1) == Some(&d) {
                out.push(d);
                self.i += 2;
                continue;
            }
            self.i += 1;
            if c == d {
                break;
            }
            out.push(c);
        }
        out
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    needle.is_empty() || hay.windows(needle.len()).any(|w| w == needle)
}

fn replace(text: &[u8], old: &[u8], new: &[u8], global: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut done = false;
    while i < text.len() {
        if !done && text[i..].starts_with(old) {
            out.extend_from_slice(new);
            i += old.len();
            done = !global;
        } else {
            out.push(text[i]);
            i += 1;
        }
    }
    out
}

fn quote(s: &[u8]) -> Vec<u8> {
    let mut out = vec![b'\''];
    for &c in s {
        if c == b'\'' {
            out.extend_from_slice(b"'\\''");
        } else {
            out.push(c);
        }
    }
    out.push(b'\'');
    out
}

/// History expansion of `line` against `hist` (whose first entry is
/// number `base`), as bash does it with the default `histchars`.
pub fn expand(
    line: &[u8],
    hist: &[Vec<u8>],
    base: usize,
    st: &mut ExpandState,
) -> Result<Expanded, String> {
    let mut x = Exp {
        line,
        i: 0,
        hist,
        base,
        st,
        print: false,
    };
    let mut out = Vec::new();
    let mut changed = false;
    // `^old^new^`: `!!:s^old^new^`.
    if line.first() == Some(&b'^') {
        let prev = hist
            .last()
            .cloned()
            .ok_or_else(|| "!!: event not found".to_string())?;
        x.i = 1;
        let old = x.delimited(b'^');
        let new = x.delimited(b'^');
        let old = if old.is_empty() {
            x.st.subst.as_ref().map(|s| s.0.clone()).unwrap_or_default()
        } else {
            old
        };
        if old.is_empty() || !contains(&prev, &old) {
            let t = line[..x.i].strip_suffix(b"\n").unwrap_or(&line[..x.i]);
            return Err(format!(":s{}: substitution failed", lossy(t)));
        }
        x.st.subst = Some((old.clone(), new.clone()));
        let mut text = replace(&prev, &old, &new, false);
        text = x.modifiers(text)?;
        out.extend_from_slice(&text);
        changed = true;
    }
    let mut squote = false;
    let mut dquote = false;
    while x.i < line.len() {
        let c = line[x.i];
        if squote {
            out.push(c);
            x.i += 1;
            if c == b'\'' {
                squote = false;
            }
            continue;
        }
        match c {
            b'\\' => {
                out.push(c);
                if let Some(&n) = line.get(x.i + 1) {
                    out.push(n);
                }
                x.i += 2;
                continue;
            }
            b'\'' if !dquote => squote = true,
            b'"' => dquote = !dquote,
            b'!' => {
                let n = line.get(x.i + 1).copied();
                // `$!` and `${!name}` are parameters, as bash sees them.
                let after_dollar =
                    x.i > 0 && line[x.i - 1] == b'$' || x.i > 1 && &line[x.i - 2..x.i] == b"${";
                let literal = after_dollar
                    || match n {
                        None => true,
                        Some(b' ' | b'\t' | b'\n' | b'=' | b'(') => true,
                        Some(b'"') => dquote,
                        _ => false,
                    };
                if !literal {
                    x.i += 1;
                    let sofar = out.clone();
                    let ev = x.event(&sofar)?;
                    let text = match x.designator(&ev)? {
                        Some(w) => w,
                        None => ev,
                    };
                    let text = x.modifiers(text)?;
                    out.extend_from_slice(&text);
                    changed = true;
                    continue;
                }
            }
            _ => {}
        }
        out.push(c);
        x.i += 1;
    }
    if !changed {
        return Ok(Expanded::Unchanged);
    }
    Ok(if x.print {
        Expanded::Print(out)
    } else {
        Expanded::Changed(out)
    })
}

/// Joins the lines of a multi-line command into one history entry, as
/// bash's `cmdhist` does: `; ` between lines, except after a keyword or
/// operator that already separates them.
pub fn join_lines(text: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    // A quote left open, and here-documents waiting for their bodies:
    // as bash, the lines go on after a newline then.
    let mut quote: Option<u8> = None;
    let mut heredocs: std::collections::VecDeque<(Vec<u8>, bool)> = Default::default();
    let mut first = true;
    for line in text
        .strip_suffix(b"\n")
        .unwrap_or(text)
        .split(|&c| c == b'\n')
    {
        if first {
            first = false;
            out.extend_from_slice(line);
            scan_line(line, &mut quote, &mut heredocs);
            continue;
        }
        if let Some((delim, tabs)) = heredocs.front() {
            let l = if *tabs {
                let n = line.iter().take_while(|&&c| c == b'\t').count();
                &line[n..]
            } else {
                line
            };
            let end = l == delim.as_slice();
            if end {
                heredocs.pop_front();
            }
            out.push(b'\n');
            out.extend_from_slice(line);
            // (The body's last newline stays, as in bash.)
            if end && heredocs.is_empty() {
                out.push(b'\n');
            }
            continue;
        }
        if quote.is_some() {
            out.push(b'\n');
            out.extend_from_slice(line);
            scan_line(line, &mut quote, &mut heredocs);
            continue;
        }
        scan_line(line, &mut quote, &mut heredocs);
        let t = out.trim_ascii_end();
        let last_word = t.rsplit(|c| c.is_ascii_whitespace()).next().unwrap_or(t);
        let no_sep = t.is_empty()
            || t.ends_with(b";")
            || t.ends_with(b"&")
            || t.ends_with(b"|")
            || t.ends_with(b"(")
            || t.ends_with(b"{")
            || matches!(
                last_word,
                b"then" | b"do" | b"else" | b"elif" | b"in" | b"if" | b"while" | b"until" | b"!"
            )
            || line.trim_ascii_start().is_empty();
        if no_sep {
            out.push(b' ');
        } else {
            out.extend_from_slice(b"; ");
        }
        out.extend_from_slice(line.trim_ascii_start());
    }
    out
}

/// Follows the quotes of `line` (starting in `quote`), and notes the
/// here-documents it starts (`<<WORD`, `<<-WORD`).
fn scan_line(
    line: &[u8],
    quote: &mut Option<u8>,
    heredocs: &mut std::collections::VecDeque<(Vec<u8>, bool)>,
) {
    let mut i = 0;
    while i < line.len() {
        let c = line[i];
        match *quote {
            Some(b'\'') => {
                if c == b'\'' {
                    *quote = None;
                }
            }
            Some(q) => {
                if c == b'\\' {
                    i += 1;
                } else if c == q {
                    *quote = None;
                }
            }
            None => match c {
                b'\\' => i += 1,
                b'\'' | b'"' | b'`' => *quote = Some(c),
                b'#' if i == 0 || line[i - 1].is_ascii_whitespace() => return,
                b'<' if line.get(i + 1) == Some(&b'<') && line.get(i + 2) != Some(&b'<') => {
                    i += 2;
                    let tabs = line.get(i) == Some(&b'-');
                    if tabs {
                        i += 1;
                    }
                    while i < line.len() && line[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    let mut delim = Vec::new();
                    while i < line.len()
                        && !line[i].is_ascii_whitespace()
                        && !b";&|<>()".contains(&line[i])
                    {
                        if !b"'\"\\".contains(&line[i]) {
                            delim.push(line[i]);
                        }
                        i += 1;
                    }
                    if !delim.is_empty() {
                        heredocs.push_back((delim, tabs));
                    }
                    continue;
                }
                _ => {}
            },
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(lines: &[&str]) -> Vec<Vec<u8>> {
        lines.iter().map(|s| s.as_bytes().to_vec()).collect()
    }

    fn exp(line: &str, hist: &[&str]) -> Result<String, String> {
        let hist = h(hist);
        let mut st = ExpandState::default();
        match expand(line.as_bytes(), &hist, 1, &mut st)? {
            Expanded::Unchanged => Ok(line.to_string()),
            Expanded::Changed(s) => Ok(String::from_utf8(s).unwrap()),
            Expanded::Print(s) => Ok(format!("p:{}", String::from_utf8(s).unwrap())),
        }
    }

    const H: &[&str] = &[
        "ls -l /usr/lib/libc.so.6",
        "echo one two three",
        "cat a.txt",
    ];

    #[test]
    fn events() {
        assert_eq!(exp("!!", H).unwrap(), "cat a.txt");
        assert_eq!(exp("sudo !!", H).unwrap(), "sudo cat a.txt");
        assert_eq!(exp("!1", H).unwrap(), "ls -l /usr/lib/libc.so.6");
        assert_eq!(exp("!-2", H).unwrap(), "echo one two three");
        assert_eq!(exp("!ec", H).unwrap(), "echo one two three");
        assert_eq!(exp("!?two?", H).unwrap(), "echo one two three");
        assert_eq!(exp("!?libc", H).unwrap(), "ls -l /usr/lib/libc.so.6");
        assert_eq!(exp("!nope", H).unwrap_err(), "!nope: event not found");
        assert_eq!(exp("!9", H).unwrap_err(), "!9: event not found");
        assert_eq!(exp("a !#", H).unwrap(), "a a ");
    }

    #[test]
    fn literal_bangs() {
        assert_eq!(exp("echo hi!", H).unwrap(), "echo hi!");
        assert_eq!(exp("echo ! x", H).unwrap(), "echo ! x");
        assert_eq!(exp("echo '!!'", H).unwrap(), "echo '!!'");
        assert_eq!(exp("echo \\!!", H).unwrap(), "echo \\!!");
        assert_eq!(exp("x!=y", H).unwrap(), "x!=y");
        assert_eq!(exp("echo \"a!\"", H).unwrap(), "echo \"a!\"");
        assert_eq!(exp("echo \"!!\"", H).unwrap(), "echo \"cat a.txt\"");
        assert_eq!(exp("echo \"[$!]\"", H).unwrap(), "echo \"[$!]\"");
        assert_eq!(exp("echo \"$!;\" $!", H).unwrap(), "echo \"$!;\" $!");
        assert_eq!(exp("echo ${!PA*} ${!x}", H).unwrap(), "echo ${!PA*} ${!x}");
        assert_eq!(exp("echo !(x) a!", H).unwrap(), "echo !(x) a!");
    }

    #[test]
    fn words() {
        assert_eq!(exp("!!:0", H).unwrap(), "cat");
        assert_eq!(exp("!$", H).unwrap(), "a.txt");
        assert_eq!(exp("!^", H).unwrap(), "a.txt");
        assert_eq!(exp("!echo:2", H).unwrap(), "two");
        assert_eq!(exp("!echo:1-2", H).unwrap(), "one two");
        assert_eq!(exp("!echo:*", H).unwrap(), "one two three");
        assert_eq!(exp("!echo:2*", H).unwrap(), "two three");
        assert_eq!(exp("!echo:2-", H).unwrap(), "two");
        assert_eq!(exp("!echo:-2", H).unwrap(), "echo one two");
        assert_eq!(exp("!!:5", H).unwrap_err(), ":5: bad word specifier");
        assert_eq!(exp("vi !1:$", H).unwrap(), "vi /usr/lib/libc.so.6");
    }

    #[test]
    fn modifiers() {
        assert_eq!(exp("!1:$:h", H).unwrap(), "/usr/lib");
        assert_eq!(exp("!1:$:t", H).unwrap(), "libc.so.6");
        assert_eq!(exp("!1:$:r", H).unwrap(), "/usr/lib/libc.so");
        assert_eq!(exp("!1:$:e", H).unwrap(), ".6");
        assert_eq!(exp("!1:$:t:r:r", H).unwrap(), "libc");
        assert_eq!(exp("!!:p", H).unwrap(), "p:cat a.txt");
        assert_eq!(exp("!!:s/a/b/", H).unwrap(), "cbt a.txt");
        assert_eq!(exp("!!:gs/a/b/", H).unwrap(), "cbt b.txt");
        assert_eq!(exp("!!:s/a/[&]/", H).unwrap(), "c[a]t a.txt");
        assert_eq!(
            exp("!!:s/zz/y/", H).unwrap_err(),
            ":s/zz/y/: substitution failed"
        );
        assert_eq!(
            exp("!!:gs/zz/y/:p", H).unwrap_err(),
            ":gs/zz/y/: substitution failed"
        );
        assert_eq!(exp("!!:q", H).unwrap(), "'cat a.txt'");
        assert_eq!(exp("!!:x", H).unwrap(), "'cat' 'a.txt'");
        assert_eq!(exp("!!:s/a/b", H).unwrap(), "cbt a.txt");
    }

    #[test]
    fn quick_substitution() {
        assert_eq!(exp("^cat^less", H).unwrap(), "less a.txt");
        assert_eq!(exp("^a.txt^b.txt^", H).unwrap(), "cat b.txt");
        assert_eq!(
            exp("^nope^x", H).unwrap_err(),
            ":s^nope^x: substitution failed"
        );
        assert_eq!(exp("^cat^less\n", H).unwrap(), "less a.txt\n");
        assert_eq!(exp("!!:s/cat/less\n", H).unwrap(), "less a.txt\n");
    }

    #[test]
    fn split() {
        assert_eq!(
            split_words(b"echo 'a b' \"c d\" e\\ f>out|wc"),
            h(&["echo", "'a b'", "\"c d\"", "e\\ f", ">", "out", "|", "wc"])
        );
    }

    #[test]
    fn filters() {
        let f = Filter::new(Some(b"ignoreboth"), Some(b"ls:history*"), None);
        let mut hl = History::default();
        assert!(hl.add(b"echo a", &f));
        assert!(!hl.add(b"echo a", &f));
        assert!(!hl.add(b" secret", &f));
        assert!(!hl.add(b"ls", &f));
        assert!(hl.add(b"ls -l", &f));
        assert!(!hl.add(b"history 5", &f));
        assert_eq!(hl.entries, h(&["echo a", "ls -l"]));
        let f = Filter::new(Some(b"erasedups"), None, Some(b"3"));
        let mut hl = History::default();
        for l in ["a", "b", "a", "c", "d"] {
            hl.add(l.as_bytes(), &f);
        }
        assert_eq!(hl.entries, h(&["a", "c", "d"]));
        assert_eq!(hl.base, 2);
        let f = Filter::new(None, Some(b"&"), Some(b"-1"));
        let mut hl = History::default();
        hl.add(b"x", &f);
        assert!(!hl.add(b"x", &f));
    }

    #[test]
    fn file_format() {
        let mut hl = History::default();
        assert_eq!(hl.read(b"#1700000000\nls\necho hi\n\n", false), 2);
        assert_eq!(hl.entries, h(&["ls", "echo hi"]));
        assert_eq!(hl.times[0], 1_700_000_000);
        assert!(hl.time(1) > 1_700_000_000);
        assert_eq!(hl.saved, 2);
        assert_eq!(hl.serialize(1, false), b"echo hi\n");
        assert_eq!(hl.serialize(0, true), b"#1700000000\nls\necho hi\n");
        // `lithist`: the lines between two times are one entry.
        let mut hl = History::default();
        hl.read(b"#1\nfor i in 1\ndo :\ndone\n#2\nls\n", true);
        assert_eq!(hl.entries, h(&["for i in 1\ndo :\ndone", "ls"]));
        assert_eq!(hl.times, vec![1, 2]);
        assert_eq!(
            truncate_lines(b"#1\na\n#2\nb\n#3\nc\n", 2),
            b"#2\nb\n#3\nc\n"
        );
        let mut hl = History::default();
        hl.read(b"#1\nfor i in 1\ndo :\n", false);
        assert_eq!(hl.entries, h(&["for i in 1", "do :"]));
        assert_eq!(truncate_lines(b"a\nb\nc\n", 2), b"b\nc\n");
        assert_eq!(truncate_lines(b"a\nb\n", 5), b"a\nb\n");
    }

    #[test]
    fn multi_line_join() {
        assert_eq!(
            join_lines(b"for i in 1 2\ndo\necho $i\ndone\n"),
            b"for i in 1 2; do echo $i; done"
        );
        assert_eq!(
            join_lines(b"if true; then\necho x\nfi"),
            b"if true; then echo x; fi"
        );
        assert_eq!(join_lines(b"f() {\necho\n}"), b"f() { echo; }");
        // A newline in quotes, or in a here-document, stays.
        assert_eq!(join_lines(b"echo \"a\nb\"\n"), b"echo \"a\nb\"");
        assert_eq!(join_lines(b"echo 'a\nb' x\necho"), b"echo 'a\nb' x; echo");
        assert_eq!(join_lines(b"cat <<E\nx\nE\n"), b"cat <<E\nx\nE\n");
        assert_eq!(
            join_lines(b"cat <<-'E'\n\tx\n\tE\n"),
            b"cat <<-'E'\n\tx\n\tE\n"
        );
    }
}
