//! The line editor's state machine: bytes from the terminal go in, edits
//! of the line and outcomes (accept, end of file, complete...) come out.
//!
//! Bytes are matched against the current keymap ([`super::keymap`]) as
//! readline does: a sequence that is bound and also starts longer ones
//! (`ESC` in vi insert mode) waits for `keyseq-timeout`; one that is not
//! bound runs its longest bound prefix and the rest is read again.
//! Functions are readline's, by name; vi command mode has a module of
//! its own.
//!
//! It does no input or output, so every key binding is tested by feeding
//! it byte sequences.

mod vi;

use super::display::{char_at, next_boundary, prev_boundary};
use super::keymap::{Binding, Keymaps, Lookup, Map, Vars};
use std::borrow::Cow;
use std::collections::VecDeque;

/// What the caller should do after a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing visible changed (or a key is still being read).
    Nothing,
    /// A key sequence is bound but longer ones start with it: if nothing
    /// more comes within `keyseq-timeout`, call [`Editor::timeout`].
    Pending,
    /// The line changed: draw it again.
    Redraw,
    /// The line is done (Enter).
    Accept,
    /// End of file (Ctrl-D on an empty line).
    Eof,
    /// Ctrl-C: the line is dropped.
    Interrupt,
    /// Tab: complete the word before the cursor (`comp_kind` says how).
    Complete,
    /// Tab twice (or `M-?`): list the possible completions.
    List,
    /// `M-*`: insert every completion.
    InsertCompletions,
    /// `menu-complete`: the next (or, `true`, previous) completion in
    /// turn.
    MenuComplete(bool),
    /// Ctrl-L: clear the screen and draw again.
    ClearScreen,
    /// Ring the bell.
    Bell,
    /// `C-x C-e`: edit the line in `$VISUAL`/`$EDITOR`, then run it.
    EditExternal,
    /// `bind -x`: run [`Editor::shell_command`] with `READLINE_LINE`.
    Shell,
    /// `M-^`: history expansion of the line (`magic-space` when `true`:
    /// then a space is inserted).
    HistoryExpand(bool),
    /// `alias-expand-line` (and history first when `true`).
    AliasExpand(bool),
    /// `M-C-e`: the line is expanded as the shell expands words.
    ShellExpand,
    /// `M-&`, vi `&`: tilde expansion of the word.
    TildeExpand,
    /// `dabbrev-expand`: the next word of the history that starts as
    /// the one before the cursor, in turn.
    Dabbrev,
    /// `C-x s`: the word at the cursor is spelled as a file name that
    /// exists.
    SpellCorrect,
    /// `C-x C-r`: read the inputrc file again.
    ReReadInit,
    /// `dump-functions` (`f`), `dump-variables` (`v`), `dump-macros`
    /// (`m`): print them, in inputrc form if `true`.
    Dump(u8, bool),
    /// `C-x C-v`: show the version.
    Version,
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
    Menu,
    HistSearch,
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

/// A search string being typed (non-incremental search, vi `/` `?`).
#[derive(Clone, Debug)]
struct MiniBuf {
    /// The prompt shown before it (`/`, `?`, `:`).
    prompt: u8,
    text: Vec<u8>,
    /// Search towards older entries.
    backward: bool,
    orig: (Vec<u8>, usize),
}

/// What the next byte is taken as, raw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wait {
    /// `C-v`: inserted as is.
    Quoted,
    /// `C-]` / `M-C-]`: a character to move to.
    CharSearch(bool, i64),
}

/// The line being edited.
#[derive(Clone, Debug)]
pub struct Editor {
    /// The text (UTF-8, but any bytes are kept).
    pub buf: Vec<u8>,
    /// Cursor: a byte offset on a character boundary.
    pub pos: usize,
    /// The keymaps (`bind` changes them).
    pub keys: Keymaps,
    /// Readline's variables (`set name value`).
    pub vars: Vars,
    /// The keymap keys are looked up in now.
    pub mode: Map,
    /// `editing-mode vi`: lines start in vi insert mode.
    pub vi_mode: bool,
    /// After `Outcome::Complete`/`List`: which completion (0 for the
    /// usual one, `c`ommand, `f`ile, `u`ser, `h`ost, `v`ariable).
    pub comp_kind: u8,
    /// The active region, shown highlighted (what was just pasted).
    pub region: Option<(usize, usize)>,
    /// The numeric argument of `edit-and-execute-command` (the history
    /// entry to edit).
    pub edit_arg: Option<i64>,
    /// The command of a `bind -x` binding that just ran.
    pub shell_command: Vec<u8>,
    /// After `C-o`: the history entry to start the next line with.
    pub operate_next: Option<usize>,
    /// The function that ran last, for tests and the caller.
    pub last_func: &'static str,
    pending: Vec<u8>,
    utf8: Vec<u8>,
    queue: VecDeque<u8>,
    from_queue: bool,
    skip_csi: bool,
    /// The numeric argument: its value, and whether one was given.
    arg: Option<i64>,
    arg_neg: bool,
    /// After `digit-argument` or `universal-argument`: plain digits (and
    /// a first `-`) add to the argument, and `(arg: N)` is shown.
    arg_loop: bool,
    /// Digits were typed in that argument.
    arg_digits: bool,
    kill_ring: Vec<Vec<u8>>,
    undo: Vec<(Vec<u8>, usize)>,
    /// Inside a vi insertion (or a vi command): changes are one undo.
    undo_group: bool,
    /// Index in the history list being shown; `len` is the new line.
    hist_pos: usize,
    saved: Option<(Vec<u8>, usize)>,
    search: Option<Search>,
    last_search: Vec<u8>,
    minibuf: Option<MiniBuf>,
    /// The last non-incremental search string, and its direction.
    last_nsearch: (Vec<u8>, bool),
    /// `history-search-backward`: the prefix searched for.
    hist_prefix: Vec<u8>,
    last: Option<Last>,
    wait: Option<Wait>,
    mark: Option<usize>,
    overwrite: bool,
    /// Bytes recorded for a keyboard macro (`C-x (`).
    kbd_macro: Option<Vec<u8>>,
    last_kbd_macro: Vec<u8>,
    /// `yank-last-arg` in a row: whether the first had an argument, its
    /// value, and the direction through the history (1: older).
    yank_arg: (bool, i64, i64),
    /// Bracketed paste: what has come since `ESC [ 200 ~`.
    paste: Option<Vec<u8>>,
    vi: vi::ViState,
}

impl Default for Editor {
    fn default() -> Self {
        Editor {
            buf: Vec::new(),
            pos: 0,
            keys: Keymaps::default(),
            vars: Vars::default(),
            mode: Map::Emacs,
            vi_mode: false,
            comp_kind: 0,
            region: None,
            edit_arg: None,
            shell_command: Vec::new(),
            operate_next: None,
            last_func: "",
            pending: Vec::new(),
            utf8: Vec::new(),
            queue: VecDeque::new(),
            from_queue: false,
            skip_csi: false,
            arg: None,
            arg_neg: false,
            arg_loop: false,
            arg_digits: false,
            kill_ring: Vec::new(),
            undo: Vec::new(),
            undo_group: false,
            hist_pos: 0,
            saved: None,
            search: None,
            last_search: Vec::new(),
            minibuf: None,
            last_nsearch: (Vec::new(), true),
            hist_prefix: Vec::new(),
            last: None,
            wait: None,
            mark: None,
            overwrite: false,
            kbd_macro: None,
            last_kbd_macro: Vec::new(),
            paste: None,
            yank_arg: (false, 1, 1),
            vi: vi::ViState::default(),
        }
    }
}

const KILL_RING_MAX: usize = 32;

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c >= 0x80
}

impl Editor {
    /// Starts a new line with the history list `hist`; the kill ring,
    /// the last search and the keymaps are kept.
    pub fn reset(&mut self, hist: &[Vec<u8>]) {
        self.buf.clear();
        self.pos = 0;
        self.pending.clear();
        self.utf8.clear();
        self.queue.clear();
        self.skip_csi = false;
        self.arg = None;
        self.arg_neg = false;
        self.arg_loop = false;
        self.arg_digits = false;
        self.undo.clear();
        self.hist_pos = hist.len();
        self.saved = None;
        self.search = None;
        self.minibuf = None;
        self.last = None;
        self.wait = None;
        self.mark = None;
        self.overwrite = false;
        self.paste = None;
        self.region = None;
        self.vi.reset();
        self.mode = if self.vi_mode {
            Map::ViInsert
        } else {
            Map::Emacs
        };
        // A vi line starts in insertion: one undo for all of it.
        self.undo_group = false;
        if self.vi_mode {
            self.push_undo();
            self.undo_group = true;
        }
        if let Some(i) = self.operate_next.take()
            && let Some(line) = hist.get(i)
        {
            self.hist_pos = i;
            self.saved = Some((Vec::new(), 0));
            self.buf = line.clone();
            self.pos = self.buf.len();
        }
    }

    /// Starts the line with `text` (`read -e -i`, `histreedit`).
    pub fn preload(&mut self, text: &[u8]) {
        self.buf = text.to_vec();
        self.pos = self.buf.len();
    }

    /// The prompt, line and cursor to show: during a search, the search
    /// prompt and the matched line.
    pub fn view<'a>(&'a self, prompt: &'a [u8]) -> (Cow<'a, [u8]>, Cow<'a, [u8]>, usize) {
        if let Some(m) = &self.minibuf {
            let mut line = vec![m.prompt];
            line.extend_from_slice(&m.text);
            let n = line.len();
            return (prompt.into(), line.into(), n);
        }
        if let Some(n) = self.typed_arg() {
            let p = format!("(arg: {n}) ").into_bytes();
            return (p.into(), self.buf.as_slice().into(), self.pos);
        }
        match &self.search {
            None if self.vars.on("show-mode-in-prompt") => {
                // The mode's string starts the prompt's last line.
                let var = match self.mode {
                    Map::Emacs => "emacs-mode-string",
                    Map::ViInsert => "vi-ins-mode-string",
                    Map::ViCommand => "vi-cmd-mode-string",
                };
                let mode = super::keymap::parse_keyseq(self.vars.string(var).as_bytes());
                let at = prompt
                    .iter()
                    .rposition(|&c| c == b'\n')
                    .map_or(0, |i| i + 1);
                let mut p = prompt[..at].to_vec();
                p.extend_from_slice(&mode);
                p.extend_from_slice(&prompt[at..]);
                (p.into(), self.buf.as_slice().into(), self.pos)
            }
            None => (prompt.into(), self.buf.as_slice().into(), self.pos),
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
                (p.into(), self.buf.as_slice().into(), self.pos)
            }
        }
    }

    /// Whether an incremental search is on.
    pub fn searching(&self) -> bool {
        self.search.is_some()
    }

    /// Whether a key sequence waits for more bytes before it is decided
    /// (see [`Outcome::Pending`]).
    pub fn is_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// How long to wait for the rest of an ambiguous key sequence, in
    /// milliseconds (`keyseq-timeout`; `None`: for ever).
    pub fn keyseq_timeout(&self) -> Option<u64> {
        let t = self.vars.number("keyseq-timeout", 500);
        (t > 0).then_some(t as u64)
    }

    /// Whether no byte waits in the queue of [`Editor::queued`].
    pub fn queue_is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// The next byte a macro or `.` put back, to be fed before any from
    /// the terminal.
    pub fn queued(&mut self) -> Option<u8> {
        let b = self.queue.pop_front();
        self.from_queue = b.is_some();
        b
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

    /// Notes that a completion changed the line: the next Tab completes
    /// again rather than list.
    pub fn completion_changed(&mut self) {
        self.last = Some(Last::Other);
    }

    /// Notes that the last key was a menu completion, so that the next
    /// one goes on in the same list.
    pub fn menu_completed(&mut self) {
        self.last = Some(Last::Menu);
    }

    /// Whether the key before this one was a menu completion.
    pub fn after_menu(&self) -> bool {
        self.vi.prev_last == Some(Last::Menu)
    }

    /// Enters vi insert mode after a vi completion (`\`, `*`).
    pub fn after_vi_complete(&mut self) {
        if self.mode == Map::ViCommand && self.vi.insert_after_complete {
            self.vi.insert_after_complete = false;
            self.mode = Map::ViInsert;
        }
    }

    fn push_undo(&mut self) {
        if self.undo_group {
            return;
        }
        self.undo.push((self.buf.clone(), self.pos));
        if self.undo.len() > 256 {
            self.undo.remove(0);
        }
    }

    fn insert(&mut self, s: &[u8]) {
        self.buf.splice(self.pos..self.pos, s.iter().copied());
        self.pos += s.len();
    }

    fn add_kill(&mut self, text: Vec<u8>, backward: bool, append: bool) {
        if append && let Some(top) = self.kill_ring.last_mut() {
            if backward {
                top.splice(0..0, text);
            } else {
                top.extend_from_slice(&text);
            }
            return;
        }
        self.kill_ring.push(text);
        if self.kill_ring.len() > KILL_RING_MAX {
            self.kill_ring.remove(0);
        }
    }

    /// Kills `start..end` (to the kill ring); consecutive kills add to
    /// the same entry.
    fn kill(&mut self, start: usize, end: usize, backward: bool, last: Option<Last>) {
        if start >= end {
            return;
        }
        self.push_undo();
        let text: Vec<u8> = self.buf.drain(start..end).collect();
        self.pos = start;
        self.add_kill(text, backward, last == Some(Last::Kill));
    }

    fn word_end_from(&self, from: usize) -> usize {
        let b = &self.buf;
        let mut i = from;
        while i < b.len() && !is_word(b[i]) {
            i += 1;
        }
        while i < b.len() && is_word(b[i]) {
            i += 1;
        }
        i
    }

    fn word_start_from(&self, from: usize) -> usize {
        let b = &self.buf;
        let mut i = from;
        while i > 0 && !is_word(b[i - 1]) {
            i -= 1;
        }
        while i > 0 && is_word(b[i - 1]) {
            i -= 1;
        }
        i
    }

    /// The shell words of the line: spans separated by unquoted blanks
    /// and metacharacters, quotes and backslashes kept inside.
    fn shell_words(&self) -> Vec<(usize, usize)> {
        let b = &self.buf;
        let sep = |c: u8| c.is_ascii_whitespace() || b";&|<>()".contains(&c);
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            if sep(b[i]) {
                i += 1;
                continue;
            }
            let s = i;
            let mut q: Option<u8> = None;
            while i < b.len() {
                let c = b[i];
                match q {
                    Some(x) if c == x => q = None,
                    Some(b'"') if c == b'\\' => i += 1,
                    Some(_) => {}
                    None if c == b'\\' => i += 1,
                    None if c == b'\'' || c == b'"' => q = Some(c),
                    None if sep(c) => break,
                    None => {}
                }
                i += 1;
            }
            i = i.min(b.len());
            out.push((s, i));
        }
        out
    }

    /// The end of the shell word at or after `from`.
    fn shell_word_end(&self, from: usize) -> usize {
        self.shell_words()
            .into_iter()
            .find(|&(_, e)| e > from)
            .map_or(self.buf.len(), |(_, e)| e)
    }

    /// The start of the shell word before `from` (or with it inside).
    fn shell_word_start(&self, from: usize) -> usize {
        self.shell_words()
            .into_iter()
            .rev()
            .find(|&(s, _)| s < from)
            .map_or(0, |(s, _)| s)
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
        if self.mode == Map::ViCommand {
            self.pos = 0;
        }
        let group = self.undo_group;
        self.undo_group = false;
        self.undo.clear();
        if group {
            self.push_undo();
            self.undo_group = true;
        }
    }

    fn change_case(&mut self, how: u8) {
        let end = self.word_end_from(self.pos);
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
        let ignore_case = self.vars.on("search-ignore-case");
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
            if let Some(at) = find(&hist[i], &q, ignore_case) {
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

    /// A key during an incremental search. `None`: the search ended and
    /// the key is to act as usual.
    fn search_key(&mut self, f: &'static str, text: &[u8], hist: &[Vec<u8>]) -> Option<Outcome> {
        match f {
            "self-insert" => {
                if let Some(s) = self.search.as_mut() {
                    s.query.extend_from_slice(text);
                }
                self.search_step(hist, false);
                Some(Outcome::Redraw)
            }
            "reverse-search-history" | "forward-search-history" => {
                let forward = f == "forward-search-history";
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
            "backward-delete-char" => {
                if let Some(s) = self.search.as_mut() {
                    let n = prev_boundary(&s.query, s.query.len());
                    s.query.truncate(n);
                    s.idx = None;
                    s.failed = false;
                }
                self.search_step(hist, false);
                Some(Outcome::Redraw)
            }
            "abort" => {
                // C-g: back to the line as it was.
                if let Some(s) = self.search.take() {
                    (self.buf, self.pos, self.hist_pos) = s.orig;
                }
                Some(Outcome::Redraw)
            }
            _ => {
                // Any other key ends the search, keeping the match, then
                // does what it does.
                self.end_search();
                None
            }
        }
    }

    fn end_search(&mut self) {
        if let Some(s) = self.search.take() {
            self.last_search = s.query;
        }
    }

    /// Feeds one byte from the terminal (or from [`Editor::queued`]).
    pub fn feed(&mut self, b: u8, hist: &[Vec<u8>]) -> Outcome {
        if self.vi_recording() {
            self.vi.rec.push(b);
        }
        let o = self.feed_inner(b, hist);
        self.vi_after();
        o
    }

    fn feed_inner(&mut self, b: u8, hist: &[Vec<u8>]) -> Outcome {
        let from_queue = std::mem::take(&mut self.from_queue);

        if let Some(m) = self.kbd_macro.as_mut()
            && !from_queue
        {
            m.push(b);
        }
        if let Some(p) = self.paste.as_mut() {
            p.push(b);
            if p.ends_with(b"\x1b[201~") {
                let mut raw = self.paste.take().unwrap_or_default();
                raw.truncate(raw.len() - 6);
                // As readline: the text goes in as it is, but for its
                // carriage returns, which become newlines.
                let mut text = Vec::with_capacity(raw.len());
                let mut k = 0;
                while k < raw.len() {
                    if raw[k] == b'\r' {
                        text.push(b'\n');
                        if raw.get(k + 1) == Some(&b'\n') {
                            k += 1;
                        }
                    } else {
                        text.push(raw[k]);
                    }
                    k += 1;
                }
                self.push_undo();
                let start = self.pos;
                self.insert(&text);
                if self.vars.on("enable-active-region") {
                    self.region = Some((start, self.pos));
                }
                self.last = Some(Last::Other);
                return Outcome::Redraw;
            }
            return Outcome::Nothing;
        }
        if b == 0x03 && self.wait != Some(Wait::Quoted) {
            // Ctrl-C (the terminal's interrupt key, which raw mode turns
            // into a byte): the line is dropped.
            self.pending.clear();
            self.utf8.clear();
            self.wait = None;
            self.minibuf = None;
            self.search = None;
            self.arg = None;
            self.vi.reset();
            return Outcome::Interrupt;
        }
        if self.skip_csi {
            if (0x40..=0x7e).contains(&b) {
                self.skip_csi = false;
            }
            return Outcome::Nothing;
        }
        if !self.utf8.is_empty() {
            return self.utf8_byte(b, hist);
        }
        if let Some(w) = self.wait.take() {
            return self.waited(w, b, hist);
        }
        if self.minibuf.is_some() {
            return self.minibuf_key(b, hist);
        }
        if self.mode == Map::ViCommand
            && let Some(o) = self.vi_raw(b, hist)
        {
            return o;
        }
        self.pending.push(b);
        let map = self.keys.get(self.mode);
        match map.lookup(&self.pending) {
            Lookup::Prefix => {
                if self.search.is_some() && self.pending == b"\x1b" {
                    // ESC ends a search, unless it starts a key sequence.
                    return Outcome::Pending;
                }
                Outcome::Nothing
            }
            Lookup::Both(_) => {
                if from_queue && self.queue.is_empty() {
                    return self.timeout_inner(hist);
                }
                Outcome::Pending
            }
            Lookup::Exact(bind) => {
                let seq = std::mem::take(&mut self.pending);
                self.run(bind, &seq, hist)
            }
            Lookup::None => {
                let seq = std::mem::take(&mut self.pending);
                self.unbound(seq, hist)
            }
        }
    }

    /// No more bytes came for an ambiguous sequence: it is taken as it
    /// is.
    pub fn timeout(&mut self, hist: &[Vec<u8>]) -> Outcome {
        let o = self.timeout_inner(hist);
        self.vi_after();
        o
    }

    fn timeout_inner(&mut self, hist: &[Vec<u8>]) -> Outcome {
        let seq = std::mem::take(&mut self.pending);
        if seq.is_empty() {
            return Outcome::Nothing;
        }
        if self.search.is_some() && seq == b"\x1b" {
            self.end_search();
            return Outcome::Redraw;
        }
        match self.keys.get(self.mode).lookup(&seq) {
            Lookup::Both(b) | Lookup::Exact(b) => self.run(b, &seq, hist),
            _ => self.unbound(seq, hist),
        }
    }

    /// `seq` is bound to nothing: its longest bound start runs and the
    /// rest is read again.
    fn unbound(&mut self, seq: Vec<u8>, hist: &[Vec<u8>]) -> Outcome {
        let map = self.keys.get(self.mode);
        for n in (1..seq.len()).rev() {
            if let Lookup::Exact(b) | Lookup::Both(b) = map.lookup(&seq[..n]) {
                for &c in seq[n..].iter().rev() {
                    self.queue.push_front(c);
                }
                // What is read again is recorded (for vi's `.`) again.
                if self.vi.rec.ends_with(&seq[n..]) {
                    let k = self.vi.rec.len() - (seq.len() - n);
                    self.vi.rec.truncate(k);
                }
                return self.run(b, &seq[..n], hist);
            }
        }
        if self.search.is_some() {
            self.end_search();
        }
        if seq.len() >= 2 && seq[0] == 0x1b && (seq[1] == b'[' || seq[1] == b'O') {
            // An unknown escape sequence (a function key): skip it whole.
            let last = *seq.last().unwrap_or(&0);
            if seq.len() > 2 && (0x40..=0x7e).contains(&last) || seq[1] == b'O' && seq.len() > 2 {
                return Outcome::Bell;
            }
            self.skip_csi = true;
            return Outcome::Bell;
        }
        for &c in seq[1..].iter().rev() {
            self.queue.push_front(c);
        }
        self.arg = None;
        Outcome::Bell
    }

    fn utf8_byte(&mut self, b: u8, hist: &[Vec<u8>]) -> Outcome {
        let need = match self.utf8[0] {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            _ => 4,
        };
        if !(0x80..=0xbf).contains(&b) {
            // A broken sequence: the lead byte alone, then this one.
            let lead = std::mem::take(&mut self.utf8);
            let o = self.self_insert(&lead, hist);
            self.queue.push_front(b);
            return o;
        }
        self.utf8.push(b);
        if self.utf8.len() < need {
            return Outcome::Nothing;
        }
        let ch = std::mem::take(&mut self.utf8);
        self.self_insert(&ch, hist)
    }

    /// Runs what a sequence is bound to.
    fn run(&mut self, bind: Binding, seq: &[u8], hist: &[Vec<u8>]) -> Outcome {
        // The active region (a paste) lasts until the next command.
        self.region = None;
        match bind {
            Binding::Macro(text) => {
                for &c in text.iter().rev() {
                    self.queue.push_front(c);
                }
                Outcome::Nothing
            }
            Binding::Shell(cmd) => {
                self.shell_command = cmd;
                self.last_func = "";
                Outcome::Shell
            }
            Binding::Func(f) => {
                let key = seq.last().copied().unwrap_or(0);
                if f == "self-insert" && (0xc2..=0xf4).contains(&key) && seq.len() == 1 {
                    self.utf8.push(key);
                    return Outcome::Nothing;
                }
                self.call(f, key, seq, hist)
            }
        }
    }

    /// A digit of the numeric argument: after `universal-argument`
    /// alone, it starts the number again.
    fn arg_digit(&mut self, key: u8) {
        let d = i64::from(key - b'0');
        self.arg = Some(match self.arg {
            Some(n) if self.arg_digits || !self.arg_loop => n.saturating_mul(10).saturating_add(d),
            _ => d,
        });
        self.arg_digits = true;
    }

    /// The numeric argument being typed, as `(arg: N)` shows it.
    pub fn typed_arg(&self) -> Option<i64> {
        if !self.arg_loop {
            return None;
        }
        let n = self.arg.unwrap_or(1);
        Some(if self.arg_neg { -n } else { n })
    }

    fn take_arg(&mut self) -> (i64, bool) {
        self.arg_loop = false;
        self.arg_digits = false;
        let explicit = self.arg.is_some();
        let mut n = self.arg.take().unwrap_or(1);
        if self.arg_neg {
            n = -n;
            if !explicit {
                n = -1;
            }
        }
        self.arg_neg = false;
        (n, explicit || n != 1)
    }

    fn self_insert(&mut self, text: &[u8], hist: &[Vec<u8>]) -> Outcome {
        if self.search.is_some()
            && let Some(o) = self.search_key("self-insert", text, hist)
        {
            return o;
        }
        let (n, _) = self.take_arg();
        let last = self.last.take();
        if last != Some(Last::Insert) {
            self.push_undo();
        }
        for _ in 0..n.max(1) {
            if (self.overwrite || self.vi.replacing) && self.pos < self.buf.len() {
                let e = next_boundary(&self.buf, self.pos);
                let old = self.buf[self.pos..e].to_vec();
                if self.vi.replacing {
                    self.vi.replaced.push(Some(old));
                }
                self.buf.drain(self.pos..e);
            } else if self.vi.replacing {
                self.vi.replaced.push(None);
            }
            self.insert(text);
        }
        self.last = Some(Last::Insert);
        self.last_func = "self-insert";
        Outcome::Redraw
    }

    fn waited(&mut self, w: Wait, b: u8, hist: &[Vec<u8>]) -> Outcome {
        match w {
            Wait::Quoted => {
                self.push_undo();
                self.insert(&[b]);
                self.last = Some(Last::Insert);
                Outcome::Redraw
            }
            Wait::CharSearch(backward, count) => {
                let _ = hist;
                let mut target = self.pos;
                let mut found = 0;
                let backward = backward != (count < 0);
                let count = count.unsigned_abs().max(1);
                if backward {
                    let mut i = self.pos;
                    while i > 0 {
                        i -= 1;
                        if self.buf[i] == b {
                            found += 1;
                            if found == count {
                                target = i;
                                break;
                            }
                        }
                    }
                } else {
                    let mut i = self.pos + 1;
                    while i < self.buf.len() {
                        if self.buf[i] == b {
                            found += 1;
                            if found == count {
                                target = i;
                                break;
                            }
                        }
                        i += 1;
                    }
                }
                if found == count {
                    self.pos = target;
                    Outcome::Redraw
                } else {
                    Outcome::Bell
                }
            }
        }
    }

    /// A byte while a search string is typed.
    fn minibuf_key(&mut self, b: u8, hist: &[Vec<u8>]) -> Outcome {
        let Some(m) = self.minibuf.as_mut() else {
            return Outcome::Nothing;
        };
        match b {
            b'\r' | b'\n' => {
                let m = self.minibuf.take().unwrap_or_else(unreachable_mini);
                let query = if m.text.is_empty() {
                    self.last_nsearch.0.clone()
                } else {
                    m.text.clone()
                };
                (self.buf, self.pos) = m.orig;
                if query.is_empty() {
                    return Outcome::Bell;
                }
                self.last_nsearch = (query.clone(), m.backward);
                if self.nsearch(&query, m.backward, hist) {
                    Outcome::Redraw
                } else {
                    Outcome::Bell
                }
            }
            0x7f | 0x08 => {
                if m.text.is_empty() {
                    let m = self.minibuf.take().unwrap_or_else(unreachable_mini);
                    (self.buf, self.pos) = m.orig;
                } else {
                    let n = prev_boundary(&m.text, m.text.len());
                    m.text.truncate(n);
                }
                Outcome::Redraw
            }
            0x07 | 0x03 | 0x1b => {
                let m = self.minibuf.take().unwrap_or_else(unreachable_mini);
                (self.buf, self.pos) = m.orig;
                if b == 0x03 {
                    return Outcome::Interrupt;
                }
                Outcome::Redraw
            }
            0x15 => {
                m.text.clear();
                Outcome::Redraw
            }
            0x16 => {
                self.wait = None;
                Outcome::Nothing
            }
            _ => {
                m.text.push(b);
                Outcome::Redraw
            }
        }
    }

    /// Non-incremental search for `q` from the entry shown; `^` anchors
    /// it. Returns whether a line was found (and loaded).
    fn nsearch(&mut self, q: &[u8], backward: bool, hist: &[Vec<u8>]) -> bool {
        let (anchored, q) = match q.strip_prefix(b"^") {
            Some(r) => (true, r),
            None => (false, q),
        };
        let matches = |e: &[u8]| {
            if anchored {
                e.starts_with(q)
            } else {
                find(e, q, false).is_some()
            }
        };
        let cur = self.hist_pos.min(hist.len());
        let found = if backward {
            (0..cur).rev().find(|&i| matches(&hist[i]))
        } else {
            (cur + 1..hist.len()).find(|&i| matches(&hist[i]))
        };
        match found {
            Some(i) => {
                self.load_history(hist, i);
                if self.mode != Map::ViCommand {
                    self.pos = self.buf.len();
                }
                true
            }
            None => false,
        }
    }

    fn start_minibuf(&mut self, prompt: u8, backward: bool) {
        self.minibuf = Some(MiniBuf {
            prompt,
            text: Vec::new(),
            backward,
            orig: (self.buf.clone(), self.pos),
        });
    }

    /// Word `n` (the last for `None`; from the end, as readline's
    /// `history_arg_extract`, for `n` < 0) of the history entry `back`
    /// entries before `from`.
    fn hist_word_at(hist: &[Vec<u8>], from: usize, back: usize, n: Option<i64>) -> Option<Vec<u8>> {
        let i = from.min(hist.len()).checked_sub(1 + back)?;
        let mut words = super::history::split_words(&hist[i]);
        let len = words.len() as i64;
        let k = match n {
            None => len - 1,
            Some(n) if n < 0 => len + n - 1,
            Some(n) => n,
        };
        (0..len).contains(&k).then(|| words.swap_remove(k as usize))
    }

    /// The `n`th word (or the last, `n` < 0) of history entry `back`
    /// lines ago.
    fn hist_word(hist: &[Vec<u8>], back: usize, n: i64) -> Option<Vec<u8>> {
        Self::hist_word_at(hist, hist.len(), back, if n < 0 { None } else { Some(n) })
    }

    /// Calls readline function `f`, bound to a sequence ending in `key`.
    fn call(&mut self, f: &'static str, key: u8, seq: &[u8], hist: &[Vec<u8>]) -> Outcome {
        if self.search.is_some()
            && let Some(o) = self.search_key(f, &[key], hist)
        {
            return o;
        }
        if self.arg_loop {
            // readline's digit loop: plain digits go on with the
            // argument, a key bound to `universal-argument` after digits
            // ends it.
            let plain = seq.len() == 1;
            if plain && key.is_ascii_digit() {
                self.arg_digit(key);
                return Outcome::Redraw;
            }
            if plain && key == b'-' && !self.arg_digits {
                self.arg_neg = true;
                return Outcome::Redraw;
            }
            if f == "universal-argument" && self.arg_digits {
                self.arg_loop = false;
                return Outcome::Redraw;
            }
            if f != "universal-argument" && f != "digit-argument" {
                self.arg_loop = false;
            }
        }
        if (self.mode == Map::ViCommand || f.starts_with("vi-") || f == "bash-vi-complete")
            && let Some(o) = self.vi_call(f, key, hist)
        {
            self.last_func = f;
            return o;
        }
        let last = self.last.take();
        self.vi.prev_last = last;
        let mut now = Last::Other;
        let len = self.buf.len();
        self.comp_kind = 0;
        // The numeric argument is taken by everything but the functions
        // that build it.
        let (count, explicit) =
            if matches!(f, "digit-argument" | "universal-argument" | "vi-arg-digit") {
                (1, false)
            } else {
                self.take_arg()
            };
        let out = match f {
            "self-insert" => {
                self.last = last;
                self.arg = (count != 1).then_some(count);
                return self.self_insert(&[key], hist);
            }
            "accept-line" => Outcome::Accept,
            "beginning-of-line" => {
                self.pos = 0;
                Outcome::Redraw
            }
            "end-of-line" => {
                self.pos = len;
                Outcome::Redraw
            }
            "backward-char" | "forward-char" | "backward-byte" | "forward-byte" => {
                let back = f.starts_with("backward") != (count < 0);
                let mut moved = false;
                for _ in 0..count.unsigned_abs() {
                    if back && self.pos > 0 {
                        self.pos = if f.ends_with("byte") {
                            self.pos - 1
                        } else {
                            prev_boundary(&self.buf, self.pos)
                        };
                        moved = true;
                    } else if !back && self.pos < len {
                        self.pos = if f.ends_with("byte") {
                            self.pos + 1
                        } else {
                            next_boundary(&self.buf, self.pos)
                        };
                        moved = true;
                    }
                }
                if moved {
                    Outcome::Redraw
                } else {
                    Outcome::Bell
                }
            }
            "backward-word" | "forward-word" | "shell-backward-word" | "shell-forward-word" => {
                let back = f.contains("backward") != (count < 0);
                let shell = f.starts_with("shell");
                for _ in 0..count.unsigned_abs() {
                    self.pos = match (back, shell) {
                        (true, false) => self.word_start_from(self.pos),
                        (false, false) => self.word_end_from(self.pos),
                        (true, true) => self.shell_word_start(self.pos),
                        (false, true) => self.shell_word_end(self.pos),
                    };
                }
                Outcome::Redraw
            }
            "delete-char" if len == 0 && key == 4 && !explicit => Outcome::Eof,
            "delete-char" | "forward-backward-delete-char" | "delete-char-or-list" => {
                if f == "delete-char-or-list" && self.pos >= len && len > 0 {
                    now = Last::Tab;
                    Outcome::List
                } else if self.pos >= len && f != "forward-backward-delete-char" {
                    if len == 0 && key == 4 {
                        Outcome::Eof
                    } else {
                        Outcome::Bell
                    }
                } else if self.pos >= len {
                    self.backward_delete(1, last, &mut now)
                } else {
                    self.push_undo();
                    let mut e = self.pos;
                    for _ in 0..count.max(1) {
                        e = next_boundary(&self.buf, e);
                    }
                    if explicit {
                        let t: Vec<u8> = self.buf.drain(self.pos..e).collect();
                        self.add_kill(t, false, false);
                    } else {
                        self.buf.drain(self.pos..e);
                    }
                    Outcome::Redraw
                }
            }
            "backward-delete-char" => {
                if count < 0 {
                    self.arg = Some(-count);
                    return self.call("delete-char", key, seq, hist);
                }
                self.backward_delete(count, last, &mut now)
            }
            "kill-line" => {
                if count < 0 {
                    self.kill(0, self.pos, true, last);
                } else {
                    self.kill(self.pos, len, false, last);
                }
                now = Last::Kill;
                Outcome::Redraw
            }
            "backward-kill-line" | "unix-line-discard" => {
                self.kill(0, self.pos, true, last);
                now = Last::Kill;
                Outcome::Redraw
            }
            "kill-whole-line" => {
                self.kill(0, len, false, last);
                now = Last::Kill;
                Outcome::Redraw
            }
            "unix-word-rubout" | "vi-unix-word-rubout" | "unix-filename-rubout" => {
                let mut i = self.pos;
                let sep =
                    |c: u8| c.is_ascii_whitespace() || (f == "unix-filename-rubout" && c == b'/');
                for _ in 0..count.max(1) {
                    while i > 0 && sep(self.buf[i - 1]) {
                        i -= 1;
                    }
                    while i > 0 && !sep(self.buf[i - 1]) {
                        i -= 1;
                    }
                }
                self.kill(i, self.pos, true, last);
                now = Last::Kill;
                Outcome::Redraw
            }
            "kill-word" | "shell-kill-word" => {
                let mut e = self.pos;
                for _ in 0..count.max(1) {
                    e = if f == "kill-word" {
                        self.word_end_from(e)
                    } else {
                        self.shell_word_end(e)
                    };
                }
                self.kill(self.pos, e, false, last);
                now = Last::Kill;
                Outcome::Redraw
            }
            "backward-kill-word" | "shell-backward-kill-word" => {
                let mut s = self.pos;
                for _ in 0..count.max(1) {
                    s = if f == "backward-kill-word" {
                        self.word_start_from(s)
                    } else {
                        self.shell_word_start(s)
                    };
                }
                self.kill(s, self.pos, true, last);
                now = Last::Kill;
                Outcome::Redraw
            }
            "kill-region" | "copy-region-as-kill" => match self.mark {
                Some(m) => {
                    let (a, b) = (m.min(self.pos).min(len), m.max(self.pos).min(len));
                    if f == "kill-region" {
                        self.kill(a, b, false, last);
                    } else {
                        let t = self.buf[a..b].to_vec();
                        self.add_kill(t, false, last == Some(Last::Kill));
                    }
                    now = Last::Kill;
                    Outcome::Redraw
                }
                None => Outcome::Bell,
            },
            "copy-backward-word" | "copy-forward-word" => {
                let (a, b) = if f == "copy-backward-word" {
                    (self.word_start_from(self.pos), self.pos)
                } else {
                    (self.pos, self.word_end_from(self.pos))
                };
                let t = self.buf[a..b].to_vec();
                self.add_kill(t, f == "copy-backward-word", last == Some(Last::Kill));
                now = Last::Kill;
                Outcome::Nothing
            }
            "delete-horizontal-space" => {
                let mut a = self.pos;
                while a > 0 && matches!(self.buf[a - 1], b' ' | b'\t') {
                    a -= 1;
                }
                let mut b = self.pos;
                while b < len && matches!(self.buf[b], b' ' | b'\t') {
                    b += 1;
                }
                self.push_undo();
                self.buf.drain(a..b);
                self.pos = a;
                Outcome::Redraw
            }
            "upcase-word" | "downcase-word" | "capitalize-word" => {
                for _ in 0..count.max(1) {
                    self.change_case(match f {
                        "upcase-word" => b'u',
                        "downcase-word" => b'l',
                        _ => b'c',
                    });
                }
                Outcome::Redraw
            }
            "yank" => match self.kill_ring.last().cloned() {
                Some(t) => {
                    let start = self.pos;
                    self.push_undo();
                    self.insert(&t);
                    now = Last::Yank(start, self.pos, 0);
                    Outcome::Redraw
                }
                None => Outcome::Bell,
            },
            "yank-pop" | "vi-yank-pop" => match last {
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
            "yank-last-arg" | "insert-last-argument" => {
                // As readline: the same key again takes the place of
                // what it inserted with the word of the entry before
                // (after, once a negative argument turned it round),
                // with the argument of the first.
                let (start, skip) = match last {
                    Some(Last::YankArg(s, e, skip)) => {
                        self.buf.drain(s..e.min(len));
                        self.pos = s;
                        if count < 0 {
                            self.yank_arg.2 = -self.yank_arg.2;
                        }
                        let skip = (skip as i64 + self.yank_arg.2).max(0) as usize;
                        (s, skip)
                    }
                    _ => {
                        self.yank_arg = (explicit, count, 1);
                        self.push_undo();
                        (self.pos, 0)
                    }
                };
                let which = self.yank_arg.0.then_some(self.yank_arg.1);
                match Self::hist_word_at(hist, self.hist_pos, skip, which) {
                    Some(w) => {
                        self.insert(&w);
                        now = Last::YankArg(start, self.pos, skip);
                        Outcome::Redraw
                    }
                    None => {
                        now = Last::YankArg(start, start, skip);
                        Outcome::Bell
                    }
                }
            }
            "yank-nth-arg" => {
                let n = if explicit { count } else { 1 };
                match Self::hist_word_at(hist, self.hist_pos, 0, Some(n)) {
                    Some(w) => {
                        self.push_undo();
                        self.insert(&w);
                        Outcome::Redraw
                    }
                    None => Outcome::Bell,
                }
            }
            "transpose-chars" => {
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
                    let mut sw = self.buf[self.pos..e].to_vec();
                    sw.extend_from_slice(&first);
                    self.buf.splice(a..e, sw);
                    self.pos = e;
                    Outcome::Redraw
                }
            }
            "transpose-words" | "shell-transpose-words" => {
                let shell = f.starts_with("shell");
                // The word after point (or at it), and the one before.
                let e2 = if shell {
                    self.shell_word_end(self.pos)
                } else {
                    self.word_end_from(self.pos)
                };
                let s2 = if shell {
                    self.shell_word_start(e2)
                } else {
                    self.word_start_from(e2)
                };
                let s1 = if shell {
                    self.shell_word_start(s2)
                } else {
                    self.word_start_from(s2)
                };
                let e1 = if shell {
                    self.shell_word_end(s1)
                } else {
                    self.word_end_from(s1)
                };
                if s1 >= s2 || e1 > s2 || e2 <= s2 {
                    Outcome::Bell
                } else {
                    self.push_undo();
                    let w1 = self.buf[s1..e1].to_vec();
                    let mid = self.buf[e1..s2].to_vec();
                    let w2 = self.buf[s2..e2].to_vec();
                    let mut n = w2;
                    n.extend_from_slice(&mid);
                    n.extend_from_slice(&w1);
                    self.buf.splice(s1..e2, n);
                    self.pos = e2;
                    Outcome::Redraw
                }
            }
            "undo" | "vi-undo" => match self.undo.pop() {
                Some((b, p)) => {
                    self.buf = b;
                    self.pos = p.min(self.buf.len());
                    Outcome::Redraw
                }
                None => Outcome::Bell,
            },
            "revert-line" => {
                if self.undo.is_empty() {
                    Outcome::Bell
                } else {
                    let (b, p) = self.undo[0].clone();
                    self.undo.clear();
                    self.buf = b;
                    self.pos = p.min(self.buf.len());
                    if self.mode == Map::ViCommand {
                        self.pos = 0;
                    }
                    Outcome::Redraw
                }
            }
            "previous-history" | "next-history" => {
                let back = (f == "previous-history") != (count < 0);
                let mut moved = false;
                for _ in 0..count.unsigned_abs() {
                    if back {
                        if self.hist_pos == 0 || hist.is_empty() {
                            break;
                        }
                        let i = self.hist_pos.min(hist.len()) - 1;
                        self.load_history(hist, i);
                    } else {
                        if self.hist_pos >= hist.len() {
                            break;
                        }
                        self.load_history(hist, self.hist_pos + 1);
                    }
                    moved = true;
                }
                if moved {
                    Outcome::Redraw
                } else {
                    Outcome::Bell
                }
            }
            "beginning-of-history" => {
                if hist.is_empty() {
                    Outcome::Bell
                } else {
                    self.load_history(hist, 0);
                    Outcome::Redraw
                }
            }
            "end-of-history" => {
                self.load_history(hist, hist.len());
                Outcome::Redraw
            }
            "fetch-history" => {
                // With an argument: that history line; without, the
                // newest.
                let i = if explicit {
                    (count.max(1) as usize).saturating_sub(1)
                } else {
                    hist.len().saturating_sub(1)
                };
                if i < hist.len() {
                    self.load_history(hist, i);
                    Outcome::Redraw
                } else {
                    Outcome::Bell
                }
            }
            "history-search-backward"
            | "history-search-forward"
            | "history-substring-search-backward"
            | "history-substring-search-forward" => {
                if !matches!(last, Some(Last::HistSearch)) {
                    self.hist_prefix = self.buf[..self.pos].to_vec();
                }
                now = Last::HistSearch;
                let back = f.ends_with("backward");
                let sub = f.contains("substring");
                let q = self.hist_prefix.clone();
                let ok = |e: &[u8]| {
                    if sub {
                        find(e, &q, false).is_some()
                    } else {
                        e.starts_with(&q) && e != &q[..]
                    }
                };
                let cur = self.hist_pos.min(hist.len());
                let found = if back {
                    (0..cur).rev().find(|&i| ok(&hist[i]))
                } else {
                    (cur + 1..hist.len()).find(|&i| ok(&hist[i]))
                };
                match found {
                    Some(i) => {
                        self.load_history(hist, i);
                        if !sub {
                            self.pos = q.len().min(self.buf.len());
                        }
                        Outcome::Redraw
                    }
                    None if !back && cur < hist.len() => {
                        self.load_history(hist, hist.len());
                        self.buf = q.clone();
                        self.pos = q.len();
                        Outcome::Redraw
                    }
                    None => Outcome::Bell,
                }
            }
            "reverse-search-history" | "forward-search-history" => {
                self.search = Some(Search {
                    query: Vec::new(),
                    idx: None,
                    failed: false,
                    forward: f == "forward-search-history",
                    orig: (self.buf.clone(), self.pos, self.hist_pos),
                });
                if self.hist_pos < hist.len()
                    && let Some(s) = self.search.as_mut()
                {
                    s.idx = Some(self.hist_pos);
                }
                Outcome::Redraw
            }
            "non-incremental-reverse-search-history" | "non-incremental-forward-search-history" => {
                self.start_minibuf(b':', f.contains("reverse"));
                Outcome::Redraw
            }
            "non-incremental-reverse-search-history-again"
            | "non-incremental-forward-search-history-again" => {
                let q = self.last_nsearch.0.clone();
                if !q.is_empty() && self.nsearch(&q, f.contains("reverse"), hist) {
                    Outcome::Redraw
                } else {
                    Outcome::Bell
                }
            }
            "operate-and-get-next" => {
                if self.hist_pos < hist.len() {
                    self.operate_next = Some(self.hist_pos + 1);
                }
                Outcome::Accept
            }
            "complete" | "vi-complete" => {
                now = Last::Tab;
                if last == Some(Last::Tab) && self.mode != Map::ViCommand {
                    Outcome::List
                } else {
                    Outcome::Complete
                }
            }
            "complete-command" | "complete-filename" | "complete-hostname"
            | "complete-username" | "complete-variable" => {
                self.comp_kind = f.as_bytes()[9];
                now = Last::Tab;
                Outcome::Complete
            }
            "possible-completions" => {
                now = Last::Tab;
                Outcome::List
            }
            "possible-command-completions"
            | "possible-filename-completions"
            | "possible-hostname-completions"
            | "possible-username-completions"
            | "possible-variable-completions" => {
                self.comp_kind = f.as_bytes()[9];
                now = Last::Tab;
                Outcome::List
            }
            "insert-completions" => Outcome::InsertCompletions,
            "glob-complete-word" => {
                self.comp_kind = b'g';
                now = Last::Tab;
                if last == Some(Last::Tab) && self.last_func == f {
                    Outcome::List
                } else {
                    Outcome::Complete
                }
            }
            "dynamic-complete-history" => {
                // The second in a row lists, changed line or not.
                self.comp_kind = b'H';
                now = Last::Tab;
                if self.last_func == f {
                    Outcome::List
                } else {
                    Outcome::Complete
                }
            }
            "dabbrev-expand" => {
                now = Last::Menu;
                Outcome::Dabbrev
            }
            "glob-expand-word" => {
                self.comp_kind = b'x';
                Outcome::InsertCompletions
            }
            "glob-list-expansions" => {
                self.comp_kind = b'x';
                Outcome::List
            }
            "menu-complete" | "old-menu-complete" | "menu-complete-backward" => {
                now = Last::Menu;
                Outcome::MenuComplete((f == "menu-complete-backward") != (count < 0))
            }
            "insert-comment" => {
                let begin = self.vars.string("comment-begin").as_bytes().to_vec();
                self.push_undo();
                if explicit && self.buf.starts_with(&begin) {
                    self.buf.drain(..begin.len());
                } else {
                    self.buf.splice(0..0, begin.iter().copied());
                }
                self.pos = 0;
                Outcome::Accept
            }
            "abort" => {
                self.arg = None;
                self.mark = None;
                Outcome::Bell
            }
            "clear-screen" | "clear-display" => Outcome::ClearScreen,
            "redraw-current-line" => Outcome::Redraw,
            "quoted-insert" => {
                self.wait = Some(Wait::Quoted);
                Outcome::Nothing
            }
            "tab-insert" => {
                self.push_undo();
                for _ in 0..count.max(1) {
                    self.insert(b"\t");
                }
                Outcome::Redraw
            }
            "character-search" | "character-search-backward" => {
                self.wait = Some(Wait::CharSearch(f.ends_with("backward"), count));
                Outcome::Nothing
            }
            "set-mark" => {
                self.mark = Some(if explicit {
                    (count.max(0) as usize).min(len)
                } else {
                    self.pos
                });
                Outcome::Nothing
            }
            "exchange-point-and-mark" => match self.mark {
                Some(m) => {
                    self.mark = Some(self.pos);
                    self.pos = m.min(len);
                    Outcome::Redraw
                }
                None => Outcome::Bell,
            },
            "overwrite-mode" => {
                self.overwrite = if explicit { count > 0 } else { !self.overwrite };
                Outcome::Nothing
            }
            "digit-argument" if key == b'-' && self.arg_digits => {
                // `-` after digits is a `-` to insert, as many times.
                self.arg_loop = false;
                self.last = last;
                return self.self_insert(b"-", hist);
            }
            "digit-argument" | "vi-arg-digit" => {
                if key == b'-' {
                    if self.arg.is_none() {
                        self.arg_neg = !self.arg_neg;
                    }
                } else if key.is_ascii_digit() {
                    self.arg_digit(key);
                }
                self.last = last;
                if self.mode == Map::Emacs {
                    self.arg_loop = true;
                    return Outcome::Redraw;
                }
                return Outcome::Nothing;
            }
            "universal-argument" => {
                if !self.arg_loop {
                    self.arg_digits = false;
                }
                self.arg = Some(self.arg.unwrap_or(1).saturating_mul(4));
                self.last = last;
                self.arg_loop = true;
                return Outcome::Redraw;
            }
            "do-lowercase-version" => {
                let mut s = seq.to_vec();
                if let Some(l) = s.last_mut() {
                    *l = l.to_ascii_lowercase();
                }
                if explicit {
                    self.arg = Some(count);
                }
                match self.keys.get(self.mode).lookup(&s) {
                    Lookup::Exact(b) | Lookup::Both(b) if b != Binding::Func(f) => {
                        return self.run(b, &s, hist);
                    }
                    _ => Outcome::Bell,
                }
            }
            "start-kbd-macro" => {
                self.kbd_macro = Some(Vec::new());
                Outcome::Nothing
            }
            "end-kbd-macro" => match self.kbd_macro.take() {
                Some(mut m) => {
                    // Without the keys that ended it.
                    m.truncate(m.len().saturating_sub(seq.len()));
                    self.last_kbd_macro = m;
                    Outcome::Nothing
                }
                None => Outcome::Bell,
            },
            "call-last-kbd-macro" => {
                let m = self.last_kbd_macro.clone();
                for _ in 0..count.max(1) {
                    for &c in m.iter().rev() {
                        self.queue.push_front(c);
                    }
                }
                Outcome::Nothing
            }
            "print-last-kbd-macro" => Outcome::Dump(b'k', false),
            "bracketed-paste-begin" => {
                self.paste = Some(Vec::new());
                Outcome::Nothing
            }
            "skip-csi-sequence" => {
                self.skip_csi = true;
                Outcome::Nothing
            }
            "edit-and-execute-command" => {
                self.edit_arg = explicit.then_some(count);
                Outcome::EditExternal
            }
            "history-expand-line" => Outcome::HistoryExpand(false),
            "magic-space" => Outcome::HistoryExpand(true),
            "alias-expand-line" => Outcome::AliasExpand(false),
            "history-and-alias-expand-line" => Outcome::AliasExpand(true),
            "shell-expand-line" => Outcome::ShellExpand,
            "tilde-expand" => Outcome::TildeExpand,
            "spell-correct-word" => Outcome::SpellCorrect,
            "re-read-init-file" => Outcome::ReReadInit,
            "dump-functions" => Outcome::Dump(b'f', explicit),
            "dump-variables" => Outcome::Dump(b'v', explicit),
            "dump-macros" => Outcome::Dump(b'm', explicit),
            "display-shell-version" => Outcome::Version,
            "emacs-editing-mode" => {
                self.vi_mode = false;
                self.mode = Map::Emacs;
                self.undo_group = false;
                Outcome::Redraw
            }
            "vi-editing-mode" => {
                self.vi_mode = true;
                self.mode = Map::ViInsert;
                Outcome::Redraw
            }
            _ => Outcome::Bell,
        };
        self.last = Some(now);
        self.last_func = f;
        out
    }

    fn backward_delete(&mut self, count: i64, last: Option<Last>, now: &mut Last) -> Outcome {
        if self.pos == 0 {
            return Outcome::Bell;
        }
        if self.vi.replacing {
            // `R`: give back what was typed over.
            let s = prev_boundary(&self.buf, self.pos);
            match self.vi.replaced.pop() {
                Some(Some(old)) => {
                    self.buf.splice(s..self.pos, old);
                }
                Some(None) => {
                    self.buf.drain(s..self.pos);
                }
                None => {}
            }
            self.pos = s;
            return Outcome::Redraw;
        }
        if last != Some(Last::Insert) {
            self.push_undo();
        }
        let mut s = self.pos;
        for _ in 0..count.max(1) {
            s = prev_boundary(&self.buf, s);
        }
        if count > 1 {
            let t: Vec<u8> = self.buf.drain(s..self.pos).collect();
            self.add_kill(t, true, false);
        } else if self.overwrite {
            // Overwrite mode: the character becomes a space.
            let e = self.pos;
            self.buf.splice(s..e, *b" ");
        } else {
            self.buf.drain(s..self.pos);
        }
        self.pos = s;
        *now = Last::Insert;
        Outcome::Redraw
    }

    /// The character under the cursor, for tests.
    pub fn at_cursor(&self) -> Option<char> {
        (self.pos < self.buf.len())
            .then(|| char_at(&self.buf, self.pos))
            .flatten()
    }

    /// Puts the cursor where bash does after a line is expanded
    /// (`shell-expand-line`): at the end if it was there, else where it
    /// was, and then past the word it is on.
    pub fn place_after_expansion(&mut self, old: usize, at_end: bool) {
        if at_end {
            self.pos = self.buf.len();
        } else if old < self.buf.len() {
            self.pos = old;
            if !self.buf[old].is_ascii_whitespace() {
                self.pos = self.word_end_from(old);
            }
        }
    }

    /// The mark (`set-mark`), if set.
    pub fn mark(&self) -> Option<usize> {
        self.mark
    }

    /// Sets the mark.
    pub fn set_mark(&mut self, at: usize) {
        self.mark = Some(at);
    }

    /// The kill ring's newest entry.
    pub fn last_kill(&self) -> Option<&[u8]> {
        self.kill_ring.last().map(Vec::as_slice)
    }

    /// The last keyboard macro.
    pub fn kbd_macro(&self) -> &[u8] {
        &self.last_kbd_macro
    }
}

fn unreachable_mini() -> MiniBuf {
    MiniBuf {
        prompt: b'/',
        text: Vec::new(),
        backward: true,
        orig: (Vec::new(), 0),
    }
}

/// Where `needle` last occurs in `hay`.
fn find(hay: &[u8], needle: &[u8], ignore_case: bool) -> Option<usize> {
    if needle.len() > hay.len() {
        return None;
    }
    (0..=hay.len() - needle.len()).rev().find(|&i| {
        let w = &hay[i..i + needle.len()];
        if ignore_case {
            w.eq_ignore_ascii_case(needle)
        } else {
            w == needle
        }
    })
}

#[cfg(test)]
mod tests;
