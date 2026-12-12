//! vi command mode: counts, motions, the `d` `c` `y` operators, `r`,
//! `R`, `p`, `~`, `.`, marks, `/` and `?` searches, and the change
//! recording that `.` repeats.

#[cfg(test)]
use super::Wait;
use super::{Editor, Last, Outcome};
use crate::edit::display::{next_boundary, prev_boundary};
use crate::edit::keymap::Map;

/// An operator waiting for its motion.
#[derive(Clone, Copy, Debug)]
struct Op {
    /// `d`, `c` or `y`.
    key: u8,
    count: Option<i64>,
    /// A count typed after the operator (`d3w`).
    motion_count: Option<i64>,
}

/// A character vi waits for.
#[derive(Clone, Copy, Debug)]
enum ViWait {
    /// `f` `F` `t` `T`: the character to find, then move (or end the
    /// operator's motion).
    CharSearch { kind: u8, count: i64 },
    /// `r`: the replacement.
    ChangeChar(i64),
    /// `m`: the mark's name.
    SetMark,
    /// `` ` ``: the mark to go to.
    GotoMark,
}

/// vi mode's state.
#[derive(Clone, Debug, Default)]
pub(super) struct ViState {
    /// What `last` was before the key now running.
    pub(super) prev_last: Option<Last>,
    /// `\` or `*` completed in command mode: insert after.
    pub(super) insert_after_complete: bool,
    /// `R`: typed characters replace the line's.
    pub(super) replacing: bool,
    /// `R`: what each typed character replaced, for Backspace.
    pub(super) replaced: Vec<Option<Vec<u8>>>,
    op: Option<Op>,
    wait: Option<ViWait>,
    last_csearch: Option<(u8, u8)>,
    /// The keys of the command being typed.
    pub(super) rec: Vec<u8>,
    /// The command entered insert mode: its insertion is part of it.
    rec_insert: bool,
    /// The command now running changes the line.
    changed: bool,
    /// The last change: its count, and its keys (for `.`).
    last_change: (Option<i64>, Vec<u8>),
    marks: [Option<usize>; 26],
    /// Command mode was entered on this line.
    cmd_once: bool,
}

impl ViState {
    /// A new line: the last change, searches and marks stay.
    pub(super) fn reset(&mut self) {
        self.op = None;
        self.wait = None;
        self.rec.clear();
        self.rec_insert = false;
        self.changed = false;
        self.replacing = false;
        self.replaced.clear();
        self.insert_after_complete = false;
        self.marks = [None; 26];
        self.cmd_once = false;
    }
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80
}

fn blank(c: u8) -> bool {
    c == b' ' || c == b'\t'
}

/// A character class for vi words: 0 blank, 1 word, 2 punctuation (or
/// 1 for anything not blank with `big`).
fn class(c: u8, big: bool) -> u8 {
    if blank(c) {
        0
    } else if big || is_ident(c) {
        1
    } else {
        2
    }
}

impl Editor {
    /// The keys of a change were all fed: they become what `.` repeats.
    fn save_change(&mut self) {
        let rec = std::mem::take(&mut self.vi.rec);
        let digits = rec
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count()
            .min(usize::from(rec.first().is_some_and(|&c| c != b'0')) * rec.len());
        let count = std::str::from_utf8(&rec[..digits])
            .ok()
            .and_then(|s| s.parse().ok());
        self.vi.last_change = (count, rec[digits..].to_vec());
    }

    /// Bookkeeping after each byte in vi mode: the cursor stays on a
    /// character in command mode, and changes are recorded for `.`.
    pub(super) fn vi_after(&mut self) {
        if self.mode == Map::Emacs {
            return;
        }
        let idle = self.pending.is_empty()
            && self.vi.op.is_none()
            && self.vi.wait.is_none()
            && self.wait.is_none()
            && self.arg.is_none()
            && !self.arg_neg
            && self.utf8.is_empty()
            && self.minibuf.is_none();
        if !idle {
            return;
        }
        match self.mode {
            Map::ViCommand => {
                if self.pos >= self.buf.len() && !self.buf.is_empty() {
                    self.pos = prev_boundary(&self.buf, self.buf.len());
                }
                if self.vi.rec_insert || self.vi.changed {
                    self.save_change();
                }
                self.vi.rec_insert = false;
                self.vi.changed = false;
                self.vi.rec.clear();
            }
            _ => {
                if !self.vi.rec_insert && !self.vi.rec.is_empty() {
                    if self.vi.changed {
                        self.vi.rec_insert = true;
                    } else {
                        self.vi.rec.clear();
                    }
                    self.vi.changed = false;
                }
            }
        }
    }

    /// Whether `vi_after` records this byte.
    pub(super) fn vi_recording(&self) -> bool {
        self.mode == Map::ViCommand || self.vi.rec_insert
    }

    /// Snapshot for undo before a change in command mode.
    fn begin_change(&mut self) {
        self.vi.changed = true;
        self.push_undo();
    }

    /// Enters insert mode (the change goes on until `ESC`).
    fn start_insert(&mut self) {
        self.mode = Map::ViInsert;
        self.undo_group = true;
    }

    /// A byte in command mode that is not looked up in the keymap: the
    /// rest of a count, an operator's motion, or a character vi waits
    /// for. `None`: look it up.
    pub(super) fn vi_raw(&mut self, b: u8, hist: &[Vec<u8>]) -> Option<Outcome> {
        let _ = hist;
        if let Some(w) = self.vi.wait.take() {
            return Some(self.vi_waited(w, b));
        }
        if let Some(mut op) = self.vi.op {
            if b.is_ascii_digit() && (b != b'0' || op.motion_count.is_some()) {
                op.motion_count =
                    Some(op.motion_count.unwrap_or(0).saturating_mul(10) + i64::from(b - b'0'));
                self.vi.op = Some(op);
                return Some(Outcome::Nothing);
            }
            self.vi.op = None;
            let count = match (op.count, op.motion_count) {
                (None, None) => None,
                (a, m) => Some(a.unwrap_or(1).saturating_mul(m.unwrap_or(1))),
            };
            if b == op.key {
                // `dd`, `cc`, `yy`: the whole line.
                let len = self.buf.len();
                return Some(self.apply_op(op.key, 0, len, true));
            }
            match b {
                b'f' | b'F' | b't' | b'T' => {
                    self.vi.op = Some(Op {
                        count,
                        motion_count: None,
                        ..op
                    });
                    self.vi.wait = Some(ViWait::CharSearch {
                        kind: b,
                        count: count.unwrap_or(1),
                    });
                    return Some(Outcome::Nothing);
                }
                b'`' => {
                    self.vi.op = Some(op);
                    self.vi.wait = Some(ViWait::GotoMark);
                    return Some(Outcome::Nothing);
                }
                0x1b => return Some(Outcome::Nothing),
                _ => {}
            }
            // `cw` on a word changes to its end, as vi does.
            if op.key == b'c'
                && (b == b'w' || b == b'W')
                && self.pos < self.buf.len()
                && !blank(self.buf[self.pos])
            {
                let big = b == b'W';
                let k = class(self.buf[self.pos], big);
                let mut t = self.pos;
                while t + 1 < self.buf.len() && class(self.buf[t + 1], big) == k {
                    t += 1;
                }
                for _ in 1..count.unwrap_or(1).max(1) {
                    t = self.end_word(t, big);
                }
                return Some(self.op_to(op.key, t, true));
            }
            return Some(match self.motion(b, count, true) {
                Some((target, inclusive)) => self.op_to(op.key, target, inclusive),
                None => Outcome::Bell,
            });
        }
        if self.arg.is_some() && b == b'0' {
            self.arg = Some(self.arg.unwrap_or(0).saturating_mul(10));
            return Some(Outcome::Nothing);
        }
        None
    }

    /// Applies operator `key` from the cursor to `target`.
    fn op_to(&mut self, key: u8, target: usize, inclusive: bool) -> Outcome {
        let (a, b) = if target < self.pos {
            (target, self.pos)
        } else if inclusive {
            (self.pos, next_boundary(&self.buf, target))
        } else {
            (self.pos, target)
        };
        self.apply_op(key, a, b, false)
    }

    fn apply_op(&mut self, key: u8, a: usize, b: usize, whole: bool) -> Outcome {
        let b = b.min(self.buf.len());
        let a = a.min(b);
        match key {
            b'y' => {
                let t = self.buf[a..b].to_vec();
                self.add_kill(t, false, false);
                if !whole {
                    self.pos = a;
                }
                Outcome::Redraw
            }
            _ => {
                self.begin_change();
                let t: Vec<u8> = self.buf.drain(a..b).collect();
                if !t.is_empty() {
                    self.add_kill(t, false, false);
                }
                self.pos = a;
                if key == b'c' {
                    self.start_insert();
                }
                Outcome::Redraw
            }
        }
    }

    fn vi_waited(&mut self, w: ViWait, c: u8) -> Outcome {
        if c == 0x1b || c == 0x03 {
            self.vi.op = None;
            return Outcome::Nothing;
        }
        match w {
            ViWait::CharSearch { kind, count } => {
                self.vi.last_csearch = Some((kind, c));
                let target = self.char_search(kind, c, count, false);
                match (self.vi.op.take(), target) {
                    (Some(op), Some((t, inc))) => self.op_to(op.key, t, inc),
                    (None, Some((t, _))) => {
                        self.pos = t;
                        Outcome::Redraw
                    }
                    _ => Outcome::Bell,
                }
            }
            ViWait::ChangeChar(count) => {
                let mut e = self.pos;
                for _ in 0..count.max(1) {
                    if e >= self.buf.len() {
                        return Outcome::Bell;
                    }
                    e = next_boundary(&self.buf, e);
                }
                self.begin_change();
                let mut new = Vec::new();
                for _ in 0..count.max(1) {
                    new.push(c);
                }
                let start = self.pos;
                self.buf.splice(start..e, new);
                self.pos = start + count.max(1) as usize - 1;
                Outcome::Redraw
            }
            ViWait::SetMark => {
                if c.is_ascii_lowercase() {
                    self.vi.marks[usize::from(c - b'a')] = Some(self.pos);
                    Outcome::Nothing
                } else {
                    Outcome::Bell
                }
            }
            ViWait::GotoMark => {
                let m = if c.is_ascii_lowercase() {
                    self.vi.marks[usize::from(c - b'a')]
                } else {
                    None
                };
                match (m, self.vi.op.take()) {
                    (Some(t), Some(op)) => self.op_to(op.key, t.min(self.buf.len()), false),
                    (Some(t), None) => {
                        self.pos = t.min(self.buf.len());
                        Outcome::Redraw
                    }
                    _ => Outcome::Bell,
                }
            }
        }
    }

    /// Where `f`/`F`/`t`/`T` `c` lands, and whether an operator includes
    /// it. `again`: a `;` repeat (a `t` next to its character moves on).
    fn char_search(&self, kind: u8, c: u8, count: i64, again: bool) -> Option<(usize, bool)> {
        let b = &self.buf;
        let forward = kind == b'f' || kind == b't';
        let mut found = None;
        let mut n = 0;
        if forward {
            let mut i = next_boundary(b, self.pos);
            if again && kind == b't' && i < b.len() && b[i] == c {
                i = next_boundary(b, i);
            }
            while i < b.len() {
                if b[i] == c {
                    n += 1;
                    if n == count.max(1) {
                        found = Some(i);
                        break;
                    }
                }
                i = next_boundary(b, i);
            }
        } else {
            let mut i = self.pos;
            if again && kind == b'T' && i > 0 && b[prev_boundary(b, i)] == c {
                i = prev_boundary(b, i);
            }
            while i > 0 {
                i = prev_boundary(b, i);
                if b[i] == c {
                    n += 1;
                    if n == count.max(1) {
                        found = Some(i);
                        break;
                    }
                }
            }
        }
        let i = found?;
        Some(match kind {
            b'f' => (i, true),
            b't' => (prev_boundary(b, i), true),
            b'F' => (i, false),
            _ => (next_boundary(b, i), false),
        })
    }

    fn next_word(&self, from: usize, big: bool) -> usize {
        let b = &self.buf;
        let mut i = from;
        if i >= b.len() {
            return b.len();
        }
        let k = class(b[i], big);
        if k != 0 {
            while i < b.len() && class(b[i], big) == k {
                i += 1;
            }
        }
        while i < b.len() && blank(b[i]) {
            i += 1;
        }
        i
    }

    fn prev_word(&self, from: usize, big: bool) -> usize {
        let b = &self.buf;
        let mut i = from;
        while i > 0 && blank(b[i - 1]) {
            i -= 1;
        }
        if i == 0 {
            return 0;
        }
        let k = class(b[i - 1], big);
        while i > 0 && class(b[i - 1], big) == k {
            i -= 1;
        }
        i
    }

    fn end_word(&self, from: usize, big: bool) -> usize {
        let b = &self.buf;
        if b.is_empty() {
            return 0;
        }
        let mut i = from + 1;
        while i < b.len() && blank(b[i]) {
            i += 1;
        }
        if i >= b.len() {
            return b.len() - 1;
        }
        let k = class(b[i], big);
        while i + 1 < b.len() && class(b[i + 1], big) == k {
            i += 1;
        }
        i
    }

    /// Where motion `m` (repeated `count` times) goes from the cursor,
    /// and whether an operator includes the character there. `None`:
    /// not a motion, or it cannot move.
    fn motion(&self, m: u8, count: Option<i64>, op: bool) -> Option<(usize, bool)> {
        let n = count.unwrap_or(1).max(1);
        let b = &self.buf;
        let len = b.len();
        let p = self.pos;
        Some(match m {
            b'h' | 0x7f | 0x08 => {
                if p == 0 {
                    return None;
                }
                let mut i = p;
                for _ in 0..n {
                    i = prev_boundary(b, i);
                }
                (i, false)
            }
            b'l' | b' ' => {
                if p >= len {
                    return None;
                }
                let mut i = p;
                for _ in 0..n {
                    if i < len {
                        i = next_boundary(b, i);
                    }
                }
                if !op && i >= len {
                    i = prev_boundary(b, len);
                }
                (i, false)
            }
            b'w' | b'W' => {
                let mut i = p;
                for _ in 0..n {
                    i = self.next_word(i, m == b'W');
                }
                (i, false)
            }
            b'b' | b'B' => {
                let mut i = p;
                for _ in 0..n {
                    i = self.prev_word(i, m == b'B');
                }
                (i, false)
            }
            b'e' | b'E' => {
                let mut i = p;
                for _ in 0..n {
                    i = self.end_word(i, m == b'E');
                }
                (i, true)
            }
            b'0' => (0, false),
            b'^' => (b.iter().position(|&c| !blank(c)).unwrap_or(len), false),
            b'$' => (len, false),
            b'|' => {
                let mut i = 0;
                for _ in 1..n {
                    if i < len {
                        i = next_boundary(b, i);
                    }
                }
                (i, false)
            }
            b'%' => (self.matching()?, true),
            b';' | b',' => {
                let (kind, c) = self.vi.last_csearch?;
                let kind = if m == b',' {
                    match kind {
                        b'f' => b'F',
                        b'F' => b'f',
                        b't' => b'T',
                        _ => b't',
                    }
                } else {
                    kind
                };
                self.char_search(kind, c, n, true)?
            }
            _ => return None,
        })
    }

    /// `%`: the bracket matching the one under (or after) the cursor.
    fn matching(&self) -> Option<usize> {
        let b = &self.buf;
        let start = (self.pos..b.len()).find(|&i| b"()[]{}".contains(&b[i]))?;
        let c = b[start];
        let (open, close, fwd) = match c {
            b'(' => (b'(', b')', true),
            b')' => (b'(', b')', false),
            b'[' => (b'[', b']', true),
            b']' => (b'[', b']', false),
            b'{' => (b'{', b'}', true),
            _ => (b'{', b'}', false),
        };
        let mut depth = 0i32;
        if fwd {
            for (i, &x) in b.iter().enumerate().skip(start) {
                if x == open {
                    depth += 1;
                } else if x == close {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
            }
        } else {
            for i in (0..=start).rev() {
                if b[i] == close {
                    depth += 1;
                } else if b[i] == open {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
            }
        }
        None
    }

    /// The vi functions (and `None` for the others).
    pub(super) fn vi_call(
        &mut self,
        f: &'static str,
        key: u8,
        hist: &[Vec<u8>],
    ) -> Option<Outcome> {
        // Readline's aliases.
        let f = match f {
            "vi-fword" | "vi-forward-word" => "w",
            "vi-fWord" | "vi-forward-bigword" => "W",
            "vi-bword" | "vi-backward-word" => "b",
            "vi-bWord" | "vi-backward-bigword" => "B",
            "vi-eword" => "e",
            "vi-eWord" | "vi-end-bigword" => "E",
            "vi-back-to-indent" => "vi-first-print",
            "vi-complete" => return None,
            other => other,
        };
        let motion = |e: &mut Editor, m: u8| -> Outcome {
            let (count, _) = e.take_arg();
            match e.motion(m, Some(count), false) {
                Some((t, _)) => {
                    e.pos = t;
                    Outcome::Redraw
                }
                None => Outcome::Bell,
            }
        };
        let explicit = self.arg.is_some();
        let out = match f {
            "w" | "W" | "b" | "B" | "e" | "E" => motion(self, f.as_bytes()[0]),
            "vi-next-word" | "vi-prev-word" | "vi-end-word" => motion(self, key),
            "vi-first-print" => motion(self, b'^'),
            "vi-column" => motion(self, b'|'),
            "vi-match" => match self.matching() {
                Some(t) => {
                    self.arg = None;
                    self.pos = t;
                    Outcome::Redraw
                }
                None => Outcome::Bell,
            },
            "vi-char-search" => {
                let (count, _) = self.take_arg();
                if key == b';' || key == b',' {
                    match self.motion(key, Some(count), false) {
                        Some((t, _)) => {
                            self.pos = t;
                            Outcome::Redraw
                        }
                        None => Outcome::Bell,
                    }
                } else {
                    self.vi.wait = Some(ViWait::CharSearch { kind: key, count });
                    Outcome::Nothing
                }
            }
            "vi-delete-to" | "vi-change-to" | "vi-yank-to" => {
                let op = match f {
                    "vi-delete-to" => b'd',
                    "vi-change-to" => b'c',
                    _ => b'y',
                };
                let count = self.arg.take();
                self.arg_neg = false;
                if key.is_ascii_uppercase() {
                    // `D`, `C`, `Y`: to the end of the line.
                    let len = self.buf.len();
                    self.op_to(op, len, false)
                } else {
                    self.vi.op = Some(Op {
                        key: op,
                        count,
                        motion_count: None,
                    });
                    Outcome::Nothing
                }
            }
            "vi-delete" | "vi-rubout" => {
                let (count, _) = self.take_arg();
                let len = self.buf.len();
                if len == 0 || (f == "vi-rubout" && self.pos == 0) {
                    Outcome::Bell
                } else {
                    let mut e = self.pos;
                    let (a, b) = if f == "vi-delete" {
                        for _ in 0..count.max(1) {
                            e = next_boundary(&self.buf, e);
                        }
                        (self.pos, e)
                    } else {
                        for _ in 0..count.max(1) {
                            e = prev_boundary(&self.buf, e);
                        }
                        (e, self.pos)
                    };
                    self.apply_op(b'd', a, b, false)
                }
            }
            "vi-change-char" => {
                let (count, _) = self.take_arg();
                self.vi.wait = Some(ViWait::ChangeChar(count));
                Outcome::Nothing
            }
            "vi-set-mark" => {
                self.arg = None;
                self.vi.wait = Some(ViWait::SetMark);
                Outcome::Nothing
            }
            "vi-goto-mark" => {
                self.arg = None;
                self.vi.wait = Some(ViWait::GotoMark);
                Outcome::Nothing
            }
            "vi-change-case" => {
                let (count, _) = self.take_arg();
                if self.buf.is_empty() {
                    Outcome::Bell
                } else {
                    self.begin_change();
                    for _ in 0..count.max(1) {
                        if self.pos >= self.buf.len() {
                            break;
                        }
                        let e = next_boundary(&self.buf, self.pos);
                        let s = String::from_utf8_lossy(&self.buf[self.pos..e]).into_owned();
                        let t: String = s
                            .chars()
                            .map(|c| {
                                if c.is_uppercase() {
                                    c.to_lowercase().collect::<String>()
                                } else {
                                    c.to_uppercase().collect::<String>()
                                }
                            })
                            .collect();
                        let n = t.len();
                        self.buf.splice(self.pos..e, t.into_bytes());
                        self.pos += n;
                    }
                    Outcome::Redraw
                }
            }
            "vi-put" => {
                let (count, _) = self.take_arg();
                match self.kill_ring.last().cloned() {
                    Some(t) if !t.is_empty() => {
                        self.begin_change();
                        if key == b'p' && !self.buf.is_empty() {
                            self.pos = next_boundary(&self.buf, self.pos);
                        }
                        for _ in 0..count.max(1) {
                            self.insert(&t);
                        }
                        self.pos = prev_boundary(&self.buf, self.pos);
                        Outcome::Redraw
                    }
                    _ => Outcome::Bell,
                }
            }
            "vi-subst" => {
                let (count, _) = self.take_arg();
                if key == b'S' {
                    let len = self.buf.len();
                    self.apply_op(b'c', 0, len, true)
                } else {
                    let mut e = self.pos;
                    for _ in 0..count.max(1) {
                        e = next_boundary(&self.buf, e);
                    }
                    let p = self.pos;
                    self.apply_op(b'c', p, e, false)
                }
            }
            "vi-insertion-mode" | "vi-append-mode" | "vi-append-eol" | "vi-insert-beg" => {
                self.arg = None;
                self.arg_neg = false;
                if self.mode == Map::ViCommand {
                    self.begin_change();
                }
                match f {
                    "vi-append-mode" if !self.buf.is_empty() => {
                        self.pos = next_boundary(&self.buf, self.pos);
                    }
                    "vi-append-eol" => self.pos = self.buf.len(),
                    "vi-insert-beg" => self.pos = 0,
                    _ => {}
                }
                self.start_insert();
                Outcome::Redraw
            }
            "vi-replace" => {
                self.arg = None;
                self.begin_change();
                self.start_insert();
                self.vi.replacing = true;
                self.vi.replaced.clear();
                Outcome::Redraw
            }
            // What `R` does with the keys typed: each replaces the
            // character under the cursor; Backspace gives it back.
            "vi-overstrike" => {
                let was = self.vi.replacing;
                self.vi.replacing = true;
                let o = self.self_insert(&[key], hist);
                self.vi.replacing = was;
                o
            }
            "vi-overstrike-delete" => {
                if self.vi.replaced.is_empty() {
                    return Some(Outcome::Bell);
                }
                let was = self.vi.replacing;
                self.vi.replacing = true;
                let mut now = Last::Other;
                let o = self.backward_delete(1, None, &mut now);
                self.vi.replacing = was;
                o
            }
            "vi-movement-mode" => {
                self.arg = None;
                self.arg_neg = false;
                if self.mode == Map::ViCommand {
                    Outcome::Nothing
                } else {
                    self.mode = Map::ViCommand;
                    self.undo_group = false;
                    // As readline (POSIX's `U`): what was done before
                    // command mode was first entered is not undone.
                    if !self.vi.cmd_once {
                        self.vi.cmd_once = true;
                        self.undo.clear();
                    }
                    self.vi.replacing = false;
                    self.vi.replaced.clear();
                    if self.pos > 0 {
                        self.pos = prev_boundary(&self.buf, self.pos);
                    }
                    Outcome::Redraw
                }
            }
            "vi-eof-maybe" => {
                if self.buf.is_empty() {
                    Outcome::Eof
                } else {
                    Outcome::Accept
                }
            }
            "vi-edit-and-execute-command" => {
                self.edit_arg = self.arg.take();
                self.arg_neg = false;
                Outcome::EditExternal
            }
            "vi-search" => {
                self.arg = None;
                self.start_minibuf(key, key == b'/');
                Outcome::Redraw
            }
            "vi-search-again" => {
                self.arg = None;
                let (q, back) = self.last_nsearch.clone();
                let back = if key == b'N' { !back } else { back };
                if !q.is_empty() && self.nsearch(&q, back, hist) {
                    Outcome::Redraw
                } else {
                    Outcome::Bell
                }
            }
            "vi-fetch-history" => {
                let (count, _) = self.take_arg();
                if hist.is_empty() {
                    Outcome::Bell
                } else {
                    // A count is a history line; without one, the oldest.
                    let i = if explicit {
                        (count.max(1) as usize - 1).min(hist.len() - 1)
                    } else {
                        0
                    };
                    self.load_history(hist, i);
                    Outcome::Redraw
                }
            }
            "vi-redo" => {
                let (count, explicit) = self.take_arg();
                let (old, keys) = self.vi.last_change.clone();
                if keys.is_empty() {
                    Outcome::Bell
                } else {
                    let n = if explicit { Some(count) } else { old };
                    let mut q = n.map(|n| n.to_string().into_bytes()).unwrap_or_default();
                    q.extend_from_slice(&keys);
                    for &c in q.iter().rev() {
                        self.queue.push_front(c);
                    }
                    Outcome::Nothing
                }
            }
            "vi-yank-arg" => {
                let (count, explicit) = self.take_arg();
                let which = if explicit { count } else { -1 };
                match Self::hist_word(hist, 0, which) {
                    Some(w) => {
                        self.begin_change();
                        if !self.buf.is_empty() {
                            self.pos = next_boundary(&self.buf, self.pos);
                        }
                        self.insert(b" ");
                        self.insert(&w);
                        self.start_insert();
                        Outcome::Redraw
                    }
                    None => Outcome::Bell,
                }
            }
            "vi-tilde-expand" => {
                self.arg = None;
                self.begin_change();
                self.start_insert();
                Outcome::TildeExpand
            }
            "bash-vi-complete" => {
                self.arg = None;
                if key != b'=' {
                    let b = &self.buf;
                    if self.pos < b.len() && !blank(b[self.pos]) {
                        let mut i = self.pos;
                        while i < b.len() && !blank(b[i]) {
                            i += 1;
                        }
                        self.pos = i;
                    }
                    self.vi.insert_after_complete = true;
                    self.begin_change();
                }
                match key {
                    b'=' => Outcome::List,
                    b'*' => Outcome::InsertCompletions,
                    _ => Outcome::Complete,
                }
            }
            _ => return None,
        };
        Some(out)
    }
}

/// Which waits a raw byte (used by the editor's tests).
#[cfg(test)]
pub(super) fn waiting(e: &Editor) -> bool {
    e.vi.wait.is_some() || e.vi.op.is_some() || matches!(e.wait, Some(Wait::Quoted))
}
