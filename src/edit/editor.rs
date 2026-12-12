//! The line editor's state machine: bytes from the terminal go in, edits
//! of the line and outcomes (accept, end of file, complete...) come out.
//!
//! It does no input or output, so every key binding is tested by feeding
//! it byte sequences.

use super::display::{char_at, next_boundary, prev_boundary};

/// A decoded key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    /// A printable character (one UTF-8 sequence, or one invalid byte).
    Char(Vec<u8>),
    /// A control character other than those named below, as its byte.
    Ctrl(u8),
    /// `ESC` then a byte (Alt+key).
    Meta(u8),
    /// Up arrow.
    Up,
    /// Down arrow.
    Down,
    /// Left arrow.
    Left,
    /// Right arrow.
    Right,
    /// Home.
    Home,
    /// End.
    End,
    /// Delete (forward).
    Delete,
    /// Ctrl+Left or Alt+Left.
    WordLeft,
    /// Ctrl+Right or Alt+Right.
    WordRight,
    /// An escape sequence with no binding.
    Unknown,
}

/// Turns terminal bytes into keys.
#[derive(Clone, Debug, Default)]
pub struct Decoder {
    pending: Vec<u8>,
}

impl Decoder {
    /// Takes one byte; returns a key once one is complete.
    pub fn feed(&mut self, b: u8) -> Option<Key> {
        if self.pending.is_empty() {
            return match b {
                0x1b => {
                    self.pending.push(b);
                    None
                }
                0xc2..=0xf4 => {
                    self.pending.push(b);
                    None
                }
                0..=0x1f | 0x7f => Some(Key::Ctrl(b)),
                _ => Some(Key::Char(vec![b])),
            };
        }
        self.pending.push(b);
        let p = &self.pending;
        if p[0] != 0x1b {
            // UTF-8 continuation.
            let need = match p[0] {
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                _ => 4,
            };
            if !(0x80..=0xbf).contains(&b) {
                // Broken sequence: give the lead byte alone, and this one.
                let lead = self.pending[0];
                self.pending.clear();
                let _ = self.feed(b);
                return Some(Key::Char(vec![lead]));
            }
            if p.len() == need {
                return Some(Key::Char(std::mem::take(&mut self.pending)));
            }
            return None;
        }
        if p.len() == 2 {
            return match b {
                b'[' | b'O' => None,
                _ => {
                    self.pending.clear();
                    Some(Key::Meta(b))
                }
            };
        }
        let done = if p[1] == b'O' {
            true
        } else {
            (0x40..=0x7e).contains(&b) || p.len() > 16
        };
        if !done {
            return None;
        }
        let seq = std::mem::take(&mut self.pending);
        Some(match &seq[1..] {
            b"[A" | b"OA" => Key::Up,
            b"[B" | b"OB" => Key::Down,
            b"[C" | b"OC" => Key::Right,
            b"[D" | b"OD" => Key::Left,
            b"[H" | b"OH" | b"[1~" | b"[7~" => Key::Home,
            b"[F" | b"OF" | b"[4~" | b"[8~" => Key::End,
            b"[3~" => Key::Delete,
            b"[1;5C" | b"[1;3C" | b"[5C" => Key::WordRight,
            b"[1;5D" | b"[1;3D" | b"[5D" => Key::WordLeft,
            _ => Key::Unknown,
        })
    }
}

/// What the caller should do after a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing visible changed (or a key is still being read).
    Nothing,
    /// The line changed: draw it again.
    Redraw,
    /// The line is done (Enter).
    Accept,
    /// End of file (Ctrl-D on an empty line).
    Eof,
    /// Ctrl-C: the line is dropped.
    Interrupt,
    /// Tab: complete the word before the cursor.
    Complete,
    /// Tab twice (or `M-?`): list the possible completions.
    List,
    /// Ctrl-L: clear the screen and draw again.
    ClearScreen,
    /// Ring the bell.
    Bell,
    /// `C-x C-e`: edit the line in `$VISUAL`/`$EDITOR`, then run it.
    EditExternal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Last {
    Other,
    Insert,
    /// A kill: further kills add to the same ring entry.
    Kill,
    /// A yank of ring entry `n` (0 = newest) over `start..end`.
    Yank(usize, usize, usize),
    /// `M-.`: the last word of history entry `back` (0 = newest) over
    /// `start..end`.
    YankArg(usize, usize, usize),
    Tab,
}

/// Reverse (or forward) incremental search.
#[derive(Clone, Debug)]
struct Search {
    query: Vec<u8>,
    /// History index of the current match.
    idx: Option<usize>,
    failed: bool,
    forward: bool,
    orig: (Vec<u8>, usize, usize),
}

/// The line being edited.
#[derive(Clone, Debug, Default)]
pub struct Editor {
    /// The text (UTF-8, but any bytes are kept).
    pub buf: Vec<u8>,
    /// Cursor: a byte offset on a character boundary.
    pub pos: usize,
    decoder: Decoder,
    kill_ring: Vec<Vec<u8>>,
    undo: Vec<(Vec<u8>, usize)>,
    /// Index in the history list being shown; `len` is the new line.
    hist_pos: usize,
    saved: Option<(Vec<u8>, usize)>,
    search: Option<Search>,
    last_search: Vec<u8>,
    last: Option<Last>,
    quoted: bool,
    ctrl_x: bool,
    /// After `C-o`: the history entry to start the next line with.
    pub operate_next: Option<usize>,
}

const KILL_RING_MAX: usize = 32;

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c >= 0x80
}

impl Editor {
    /// Starts a new line with `hist_len` history entries; the kill ring
    /// and the last search are kept.
    pub fn reset(&mut self, hist: &[Vec<u8>]) {
        self.buf.clear();
        self.pos = 0;
        self.decoder = Decoder::default();
        self.undo.clear();
        self.hist_pos = hist.len();
        self.saved = None;
        self.search = None;
        self.last = None;
        self.quoted = false;
        self.ctrl_x = false;
        if let Some(i) = self.operate_next.take()
            && let Some(line) = hist.get(i)
        {
            self.hist_pos = i;
            self.saved = Some((Vec::new(), 0));
            self.buf = line.clone();
            self.pos = self.buf.len();
        }
    }

    /// The prompt, line and cursor to show: during a search, the search
    /// prompt and the matched line.
    pub fn view<'a>(&'a self, prompt: &'a [u8]) -> (std::borrow::Cow<'a, [u8]>, &'a [u8], usize) {
        match &self.search {
            None => (prompt.into(), &self.buf, self.pos),
            Some(s) => {
                let mut p = Vec::new();
                if s.failed {
                    p.extend_from_slice(b"(failed ");
                } else {
                    p.push(b'(');
                }
                p.extend_from_slice(if s.forward {
                    b"i-search)`"
                } else {
                    b"reverse-i-search)`"
                });
                p.extend_from_slice(&s.query);
                p.extend_from_slice(b"': ");
                (p.into(), &self.buf, self.pos)
            }
        }
    }

    /// Whether an incremental search is on.
    pub fn searching(&self) -> bool {
        self.search.is_some()
    }

    /// Replaces `start..end` of the line with `text` and puts the cursor
    /// after it (for completion). Undoable.
    pub fn replace(&mut self, start: usize, end: usize, text: &[u8]) {
        self.push_undo();
        self.buf.splice(start..end, text.iter().copied());
        self.pos = start + text.len();
    }

    /// Notes that the last key was a completion, so that the next Tab
    /// lists.
    pub fn completed(&mut self) {
        self.last = Some(Last::Tab);
    }

    fn push_undo(&mut self) {
        self.undo.push((self.buf.clone(), self.pos));
        if self.undo.len() > 256 {
            self.undo.remove(0);
        }
    }

    fn insert(&mut self, s: &[u8]) {
        self.buf.splice(self.pos..self.pos, s.iter().copied());
        self.pos += s.len();
    }

    fn kill(&mut self, start: usize, end: usize, backward: bool) {
        if start >= end {
            return;
        }
        self.push_undo();
        let text: Vec<u8> = self.buf.drain(start..end).collect();
        self.pos = start;
        if self.last == Some(Last::Kill)
            && let Some(top) = self.kill_ring.last_mut()
        {
            if backward {
                top.splice(0..0, text);
            } else {
                top.extend_from_slice(&text);
            }
        } else {
            self.kill_ring.push(text);
            if self.kill_ring.len() > KILL_RING_MAX {
                self.kill_ring.remove(0);
            }
        }
    }

    fn word_end(&self) -> usize {
        let b = &self.buf;
        let mut i = self.pos;
        while i < b.len() && !is_word(b[i]) {
            i += 1;
        }
        while i < b.len() && is_word(b[i]) {
            i += 1;
        }
        i
    }

    fn word_start(&self) -> usize {
        let b = &self.buf;
        let mut i = self.pos;
        while i > 0 && !is_word(b[i - 1]) {
            i -= 1;
        }
        while i > 0 && is_word(b[i - 1]) {
            i -= 1;
        }
        i
    }

    fn load_history(&mut self, hist: &[Vec<u8>], i: usize) {
        if self.hist_pos == hist.len() && self.saved.is_none() {
            self.saved = Some((self.buf.clone(), self.pos));
        }
        self.hist_pos = i;
        if i >= hist.len() {
            let (b, p) = self.saved.take().unwrap_or_default();
            self.buf = b;
            self.pos = p.min(self.buf.len());
        } else {
            self.buf = hist[i].clone();
            self.pos = self.buf.len();
        }
        self.undo.clear();
    }

    fn change_case(&mut self, how: u8) {
        let end = self.word_end();
        let mut i = self.pos;
        while i < end && !is_word(self.buf[i]) {
            i += 1;
        }
        self.push_undo();
        let s = String::from_utf8_lossy(&self.buf[i..end]).into_owned();
        let new: String = match how {
            b'u' => s.to_uppercase(),
            b'l' => s.to_lowercase(),
            _ => {
                let mut cs = s.chars();
                match cs.next() {
                    Some(f) => f
                        .to_uppercase()
                        .chain(cs.as_str().to_lowercase().chars())
                        .collect(),
                    None => String::new(),
                }
            }
        };
        let new = new.into_bytes();
        let n = new.len();
        self.buf.splice(i..end, new);
        self.pos = i + n;
    }

    fn search_step(&mut self, hist: &[Vec<u8>], skip_current: bool) {
        let Some(s) = self.search.as_mut() else {
            return;
        };
        if s.query.is_empty() {
            s.failed = false;
            return;
        }
        let q = s.query.clone();
        let len = hist.len();
        let candidates: Box<dyn Iterator<Item = usize>> = if s.forward {
            let from = match s.idx {
                Some(i) if skip_current => i + 1,
                Some(i) => i,
                None => len,
            };
            Box::new(from..len)
        } else {
            let from = match s.idx {
                Some(i) if skip_current => i,
                Some(i) => i + 1,
                None => len,
            };
            Box::new((0..from.min(len)).rev())
        };
        for i in candidates {
            if let Some(at) = find(&hist[i], &q) {
                s.idx = Some(i);
                s.failed = false;
                self.buf = hist[i].clone();
                self.pos = at;
                self.hist_pos = i;
                return;
            }
        }
        s.failed = true;
    }

    fn search_key(&mut self, key: &Key, hist: &[Vec<u8>]) -> Option<Outcome> {
        match key {
            Key::Char(c) => {
                if let Some(s) = self.search.as_mut() {
                    s.query.extend_from_slice(c);
                }
                self.search_step(hist, false);
                Some(Outcome::Redraw)
            }
            Key::Ctrl(0x12) | Key::Ctrl(0x13) => {
                let forward = *key == Key::Ctrl(0x13);
                let last = self.last_search.clone();
                if let Some(s) = self.search.as_mut() {
                    s.forward = forward;
                    if s.query.is_empty() {
                        s.query = last;
                    }
                }
                self.search_step(hist, true);
                Some(Outcome::Redraw)
            }
            Key::Ctrl(0x7f) | Key::Ctrl(8) => {
                if let Some(s) = self.search.as_mut() {
                    let n = prev_boundary(&s.query, s.query.len());
                    s.query.truncate(n);
                    s.idx = None;
                    s.failed = false;
                }
                self.search_step(hist, false);
                Some(Outcome::Redraw)
            }
            Key::Ctrl(7) => {
                // C-g: back to the line as it was.
                if let Some(s) = self.search.take() {
                    (self.buf, self.pos, self.hist_pos) = s.orig;
                }
                Some(Outcome::Redraw)
            }
            _ => {
                // Any other key ends the search, keeping the match, then
                // does what it does.
                if let Some(s) = self.search.take() {
                    self.last_search = s.query;
                }
                None
            }
        }
    }

    /// Feeds one byte from the terminal.
    pub fn feed(&mut self, b: u8, hist: &[Vec<u8>]) -> Outcome {
        if self.quoted {
            self.quoted = false;
            self.push_undo();
            self.insert(&[b]);
            self.last = Some(Last::Insert);
            return Outcome::Redraw;
        }
        let Some(key) = self.decoder.feed(b) else {
            return Outcome::Nothing;
        };
        self.key(key, hist)
    }

    /// Acts on one key.
    pub fn key(&mut self, key: Key, hist: &[Vec<u8>]) -> Outcome {
        if self.search.is_some() {
            if let Some(o) = self.search_key(&key, hist) {
                return o;
            }
            if matches!(key, Key::Ctrl(b'\r') | Key::Ctrl(b'\n')) {
                return Outcome::Accept;
            }
        }
        if self.ctrl_x {
            self.ctrl_x = false;
            return match key {
                Key::Ctrl(0x15) => self.key(Key::Ctrl(0x1f), hist),
                Key::Ctrl(0x05) => Outcome::EditExternal,
                _ => Outcome::Bell,
            };
        }
        let last = self.last.take();
        let mut now = Last::Other;
        let len = self.buf.len();
        let out = match key {
            Key::Char(c) => {
                if last != Some(Last::Insert) {
                    self.push_undo();
                }
                self.insert(&c);
                now = Last::Insert;
                Outcome::Redraw
            }
            Key::Ctrl(b'\r') | Key::Ctrl(b'\n') => Outcome::Accept,
            Key::Ctrl(0x01) | Key::Home => {
                self.pos = 0;
                Outcome::Redraw
            }
            Key::Ctrl(0x05) | Key::End => {
                self.pos = len;
                Outcome::Redraw
            }
            Key::Ctrl(0x02) | Key::Left => {
                if self.pos == 0 {
                    Outcome::Bell
                } else {
                    self.pos = prev_boundary(&self.buf, self.pos);
                    Outcome::Redraw
                }
            }
            Key::Ctrl(0x06) | Key::Right => {
                if self.pos >= len {
                    Outcome::Bell
                } else {
                    self.pos = next_boundary(&self.buf, self.pos);
                    Outcome::Redraw
                }
            }
            Key::Ctrl(0x04) if len == 0 => Outcome::Eof,
            Key::Ctrl(0x04) | Key::Delete => {
                if self.pos >= len {
                    Outcome::Bell
                } else {
                    self.push_undo();
                    let e = next_boundary(&self.buf, self.pos);
                    self.buf.drain(self.pos..e);
                    Outcome::Redraw
                }
            }
            Key::Ctrl(0x08) | Key::Ctrl(0x7f) => {
                if self.pos == 0 {
                    Outcome::Bell
                } else {
                    if last != Some(Last::Insert) {
                        self.push_undo();
                    }
                    let s = prev_boundary(&self.buf, self.pos);
                    self.buf.drain(s..self.pos);
                    self.pos = s;
                    now = Last::Insert;
                    Outcome::Redraw
                }
            }
            Key::Ctrl(0x0b) => {
                self.last = last;
                self.kill(self.pos, len, false);
                now = Last::Kill;
                Outcome::Redraw
            }
            Key::Ctrl(0x15) => {
                self.last = last;
                self.kill(0, self.pos, true);
                now = Last::Kill;
                Outcome::Redraw
            }
            Key::Ctrl(0x17) => {
                // unix-word-rubout: back to whitespace.
                let mut i = self.pos;
                while i > 0 && self.buf[i - 1].is_ascii_whitespace() {
                    i -= 1;
                }
                while i > 0 && !self.buf[i - 1].is_ascii_whitespace() {
                    i -= 1;
                }
                self.last = last;
                self.kill(i, self.pos, true);
                now = Last::Kill;
                Outcome::Redraw
            }
            Key::Meta(b'd') | Key::Meta(b'D') => {
                let e = self.word_end();
                self.last = last;
                self.kill(self.pos, e, false);
                now = Last::Kill;
                Outcome::Redraw
            }
            Key::Meta(0x7f) | Key::Meta(0x08) => {
                let s = self.word_start();
                self.last = last;
                self.kill(s, self.pos, true);
                now = Last::Kill;
                Outcome::Redraw
            }
            Key::Meta(b'b') | Key::Meta(b'B') | Key::WordLeft => {
                self.pos = self.word_start();
                Outcome::Redraw
            }
            Key::Meta(b'f') | Key::Meta(b'F') | Key::WordRight => {
                self.pos = self.word_end();
                Outcome::Redraw
            }
            Key::Meta(c @ (b'u' | b'l' | b'c' | b'U' | b'L' | b'C')) => {
                self.change_case(c.to_ascii_lowercase());
                Outcome::Redraw
            }
            Key::Ctrl(0x19) => match self.kill_ring.last().cloned() {
                Some(t) => {
                    let start = self.pos;
                    self.push_undo();
                    self.buf.splice(start..start, t.iter().copied());
                    self.pos = start + t.len();
                    now = Last::Yank(start, self.pos, 0);
                    Outcome::Redraw
                }
                None => Outcome::Bell,
            },
            Key::Meta(b'y') | Key::Meta(b'Y') => match last {
                Some(Last::Yank(s, e, n)) if !self.kill_ring.is_empty() => {
                    let n = (n + 1) % self.kill_ring.len();
                    let t = self.kill_ring[self.kill_ring.len() - 1 - n].clone();
                    self.buf.splice(s..e, t.iter().copied());
                    self.pos = s + t.len();
                    now = Last::Yank(s, self.pos, n);
                    Outcome::Redraw
                }
                _ => Outcome::Bell,
            },
            Key::Meta(b'.') | Key::Meta(b'_') => {
                let (start, end, back) = match last {
                    Some(Last::YankArg(s, e, n)) => (s, e, n + 1),
                    _ => (self.pos, self.pos, 0),
                };
                match hist
                    .len()
                    .checked_sub(1 + back)
                    .and_then(|i| super::history::split_words(&hist[i]).pop())
                {
                    Some(w) => {
                        if back == 0 {
                            self.push_undo();
                        }
                        self.buf.splice(start..end, w.iter().copied());
                        self.pos = start + w.len();
                        now = Last::YankArg(start, self.pos, back);
                        Outcome::Redraw
                    }
                    None => Outcome::Bell,
                }
            }
            Key::Ctrl(0x14) => {
                // transpose-chars
                if self.pos == 0 || len < 2 {
                    Outcome::Bell
                } else {
                    self.push_undo();
                    if self.pos == len {
                        self.pos = prev_boundary(&self.buf, self.pos);
                    }
                    let a = prev_boundary(&self.buf, self.pos);
                    let e = next_boundary(&self.buf, self.pos);
                    let first = self.buf[a..self.pos].to_vec();
                    let second = self.buf[self.pos..e].to_vec();
                    let mut sw = second;
                    sw.extend_from_slice(&first);
                    self.buf.splice(a..e, sw);
                    self.pos = e;
                    Outcome::Redraw
                }
            }
            Key::Ctrl(0x1f) => match self.undo.pop() {
                Some((b, p)) => {
                    self.buf = b;
                    self.pos = p;
                    Outcome::Redraw
                }
                None => Outcome::Bell,
            },
            Key::Ctrl(0x10) | Key::Up => {
                if self.hist_pos == 0 || hist.is_empty() {
                    Outcome::Bell
                } else {
                    let i = self.hist_pos.min(hist.len()) - 1;
                    self.load_history(hist, i);
                    Outcome::Redraw
                }
            }
            Key::Ctrl(0x0e) | Key::Down => {
                if self.hist_pos >= hist.len() {
                    Outcome::Bell
                } else {
                    self.load_history(hist, self.hist_pos + 1);
                    Outcome::Redraw
                }
            }
            Key::Meta(b'<') => {
                if hist.is_empty() {
                    Outcome::Bell
                } else {
                    self.load_history(hist, 0);
                    Outcome::Redraw
                }
            }
            Key::Meta(b'>') => {
                self.load_history(hist, hist.len());
                Outcome::Redraw
            }
            Key::Ctrl(0x12) | Key::Ctrl(0x13) => {
                self.search = Some(Search {
                    query: Vec::new(),
                    idx: None,
                    failed: false,
                    forward: key == Key::Ctrl(0x13),
                    orig: (self.buf.clone(), self.pos, self.hist_pos),
                });
                if self.hist_pos < hist.len()
                    && let Some(s) = self.search.as_mut()
                {
                    s.idx = Some(self.hist_pos);
                }
                Outcome::Redraw
            }
            Key::Ctrl(0x0f) => {
                // operate-and-get-next
                if self.hist_pos < hist.len() {
                    self.operate_next = Some(self.hist_pos + 1);
                }
                Outcome::Accept
            }
            Key::Ctrl(b'\t') => {
                now = Last::Tab;
                if last == Some(Last::Tab) {
                    Outcome::List
                } else {
                    Outcome::Complete
                }
            }
            Key::Meta(b'?') | Key::Meta(b'=') => {
                now = Last::Tab;
                Outcome::List
            }
            Key::Meta(b'#') => {
                self.push_undo();
                self.buf.insert(0, b'#');
                Outcome::Accept
            }
            Key::Ctrl(0x03) => Outcome::Interrupt,
            Key::Ctrl(0x0c) => Outcome::ClearScreen,
            Key::Ctrl(0x16) => {
                self.quoted = true;
                Outcome::Nothing
            }
            Key::Ctrl(0x18) => {
                self.ctrl_x = true;
                Outcome::Nothing
            }
            Key::Ctrl(0x07) => Outcome::Bell,
            _ => Outcome::Bell,
        };
        self.last = Some(now);
        out
    }

    /// The character under the cursor, for tests.
    pub fn at_cursor(&self) -> Option<char> {
        (self.pos < self.buf.len())
            .then(|| char_at(&self.buf, self.pos))
            .flatten()
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.len() > hay.len() {
        return None;
    }
    (0..=hay.len() - needle.len())
        .rev()
        .find(|&i| &hay[i..i + needle.len()] == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(keys: &[u8], hist: &[&str]) -> (Editor, Outcome) {
        let hist: Vec<Vec<u8>> = hist.iter().map(|s| s.as_bytes().to_vec()).collect();
        let mut e = Editor::default();
        e.reset(&hist);
        let mut last = Outcome::Nothing;
        for &b in keys {
            last = e.feed(b, &hist);
        }
        (e, last)
    }

    fn line(keys: &[u8]) -> String {
        let (e, _) = run(keys, &[]);
        String::from_utf8(e.buf).unwrap()
    }

    #[test]
    fn insert_and_move() {
        assert_eq!(line(b"helo\x02l"), "hello");
        assert_eq!(line(b"world\x01hello \x05!"), "hello world!");
        assert_eq!(line(b"abc\x1b[D\x1b[DX\x1b[CY"), "aXbYc");
        assert_eq!(line(b"abc\x1b[H1\x1b[F2"), "1abc2");
        assert_eq!(line(b"abc\x01\x1b[3~"), "bc");
        assert_eq!(line(b"abc\x01\x04"), "bc");
    }

    #[test]
    fn utf8_motion() {
        assert_eq!(
            line(
                "日本"
                    .as_bytes()
                    .iter()
                    .chain(b"\x02x")
                    .copied()
                    .collect::<Vec<_>>()
                    .as_slice()
            ),
            "日x本"
        );
        assert_eq!(line("éa\x7f\x7f".as_bytes()), "");
        assert_eq!(line("aé\x02\x02\x06\x7fb".as_bytes()), "bé");
        assert_eq!(line("aé\x02\x7fb".as_bytes()), "bé");
    }

    #[test]
    fn deletion_and_kill() {
        assert_eq!(line(b"abc\x7f"), "ab");
        assert_eq!(line(b"abc\x08"), "ab");
        assert_eq!(line(b"hello world\x02\x02\x0b"), "hello wor");
        assert_eq!(line(b"hello world\x02\x02\x15"), "ld");
        assert_eq!(line(b"ls -l /tmp\x17"), "ls -l ");
        assert_eq!(line(b"ls -l /tmp\x17\x17\x19"), "ls -l /tmp");
        assert_eq!(line(b"foo bar\x1bb\x1bd"), "foo ");
        assert_eq!(line(b"foo-bar\x1b\x7f"), "foo-");
        assert_eq!(line(b"one two\x17\x01\x19 "), "two one ");
    }

    #[test]
    fn yank_pop() {
        // Kill "a", then "b" (separate kills), yank gives b, M-y gives a.
        assert_eq!(line(b"a\x15b\x15\x19\x1by"), "a");
    }

    #[test]
    fn words_and_case() {
        assert_eq!(line(b"foo bar\x1bbX"), "foo Xbar");
        assert_eq!(line(b"foo bar\x01\x1bfX"), "fooX bar");
        assert_eq!(line(b"foo bar\x01\x1bu"), "FOO bar");
        assert_eq!(line(b"foo bar\x01\x1bf\x1bc"), "foo Bar");
        assert_eq!(line(b"a b\x1b[1;5DX"), "a Xb");
    }

    #[test]
    fn transpose_and_undo() {
        assert_eq!(line(b"ab\x14"), "ba");
        assert_eq!(line(b"abc\x02\x14"), "acb");
        assert_eq!(line(b"abc\x15\x1f"), "abc");
        assert_eq!(line(b"abc def\x1f"), "");
    }

    #[test]
    fn outcomes() {
        assert_eq!(run(b"\x04", &[]).1, Outcome::Eof);
        assert_eq!(run(b"x\x04", &[]).1, Outcome::Bell);
        assert_eq!(run(b"x\r", &[]).1, Outcome::Accept);
        assert_eq!(run(b"x\x03", &[]).1, Outcome::Interrupt);
        assert_eq!(run(b"x\t", &[]).1, Outcome::Complete);
        assert_eq!(run(b"x\t\t", &[]).1, Outcome::List);
        assert_eq!(run(b"\x0c", &[]).1, Outcome::ClearScreen);
        assert_eq!(run(b"\x18\x05", &[]).1, Outcome::EditExternal);
        let (e, o) = run(b"echo\x1b#", &[]);
        assert_eq!((e.buf.as_slice(), o), (&b"#echo"[..], Outcome::Accept));
        assert_eq!(line(b"\x16\x01"), "\x01");
    }

    #[test]
    fn history_navigation() {
        let h = ["one", "two"];
        assert_eq!(String::from_utf8(run(b"\x1b[A", &h).0.buf).unwrap(), "two");
        assert_eq!(
            String::from_utf8(run(b"\x10\x10", &h).0.buf).unwrap(),
            "one"
        );
        assert_eq!(run(b"\x10\x10\x10", &h).1, Outcome::Bell);
        // The line being typed comes back.
        assert_eq!(
            String::from_utf8(run(b"new\x10\x0e", &h).0.buf).unwrap(),
            "new"
        );
        assert_eq!(
            String::from_utf8(run(b"\x10\x10\x1b>", &h).0.buf).unwrap(),
            ""
        );
        assert_eq!(String::from_utf8(run(b"\x1b<", &h).0.buf).unwrap(), "one");
        // M-. inserts the last word of the previous command.
        let h = ["ls /tmp", "cat foo.txt"];
        assert_eq!(
            String::from_utf8(run(b"vi \x1b.", &h).0.buf).unwrap(),
            "vi foo.txt"
        );
        assert_eq!(
            String::from_utf8(run(b"vi \x1b.\x1b.", &h).0.buf).unwrap(),
            "vi /tmp"
        );
    }

    #[test]
    fn reverse_search() {
        let h = ["make test", "ls", "make install", "cd /"];
        let (e, _) = run(b"\x12mak", &h);
        assert_eq!(e.buf, b"make install");
        assert!(e.searching());
        assert_eq!(e.view(b"$ ").0.as_ref(), b"(reverse-i-search)`mak': ");
        let (e, _) = run(b"\x12mak\x12", &h);
        assert_eq!(e.buf, b"make test");
        let (e, _) = run(b"\x12mak\x12\x12", &h);
        assert!(e.view(b"").0.starts_with(b"(failed "));
        let (e, o) = run(b"\x12inst\r", &h);
        assert_eq!(
            (e.buf.as_slice(), o),
            (&b"make install"[..], Outcome::Accept)
        );
        // Another key ends the search and acts.
        let (e, _) = run(b"\x12ls\x05X", &h);
        assert_eq!(e.buf, b"lsX");
        assert!(!e.searching());
        // C-g gives back the line.
        let (e, _) = run(b"abc\x12mak\x07", &h);
        assert_eq!(e.buf, b"abc");
        // Backspace shortens the query.
        let (e, _) = run(b"\x12cdx\x7f", &h);
        assert_eq!(e.buf, b"cd /");
    }

    #[test]
    fn decoder_keys() {
        let mut d = Decoder::default();
        let keys: Vec<Key> = b"\x1b[A\x1bOH\x1b[3~\x1bf\x1b[1;5C\x1b[99X"
            .iter()
            .filter_map(|&b| d.feed(b))
            .collect();
        assert_eq!(
            keys,
            vec![
                Key::Up,
                Key::Home,
                Key::Delete,
                Key::Meta(b'f'),
                Key::WordRight,
                Key::Unknown
            ]
        );
    }
}
