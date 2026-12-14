//! Interactive input: the line editor, history, completion, prompts, and
//! the startup files of interactive and login shells.
//!
//! - [`editor`]: the key bindings, as a state machine over input bytes
//! - [`keymap`]: readline's keymaps, functions and variables
//! - [`inputrc`]: the inputrc file (and `bind`'s lines)
//! - [`display`]: how the line is drawn (widths, wrapping)
//! - [`terminal`]: raw mode and the terminal's size
//! - [`history`]: the history list, its file, and `!` expansion
//! - [`complete`]: Tab completion and `complete`/`compgen` specs
//! - [`prompt`]: `PS1` escapes and expansion
//!
//! The line editor runs when the shell is interactive and its input is a
//! terminal; otherwise lines are read as they come.

pub mod complete;
pub mod display;
pub mod editor;
pub mod history;
pub mod inputrc;
pub mod keymap;
pub mod listing;
pub mod prompt;
pub mod terminal;

use crate::shell::{Flow, Shell, lossy};
use crate::sys;
use editor::{Editor, Outcome};
use history::{ExpandState, Expanded, Filter, History};

/// What the shell keeps for interactive use.
#[derive(Debug)]
pub struct EditState {
    /// The history list.
    pub history: History,
    /// What `!` expansion remembers.
    pub hist_exp: ExpandState,
    /// The line editor (kept between lines for its kill ring).
    pub editor: Editor,
    /// Completion specs and caches.
    pub comp: complete::CompState,
    /// Lines are recorded in the history (`set -o history`).
    pub history_on: bool,
    /// History explicitly enabled by a command in the current shell.
    /// A `-c` string ignores the invocation's history option until then.
    pub(crate) history_enabled_by_command: bool,
    /// `!` history expansion (`set -H`; on in interactive shells).
    pub hist_expand: bool,
    /// The line editor is used when input is a terminal (`set -o
    /// emacs`).
    pub editing: bool,
    /// Commands read so far, for `\#`.
    pub command_number: usize,
    /// End-of-file keys in a row, for `IGNOREEOF`.
    eof_count: usize,
    /// The inputrc file was read.
    pub inputrc_done: bool,
    /// A `menu-complete` in progress.
    pub menu: Option<Menu>,
    /// Text the next line starts with (`histverify`, `histreedit`).
    pub reedit: Vec<u8>,
    /// The last line was dropped by Ctrl-C.
    interrupted: bool,
    /// A login shell (`~/.azsh_logout` when it exits).
    pub login: bool,
    /// The `exit` builtin ran (in this process).
    pub exit_called: bool,
    /// Lines of an edited line (a paste) after its first: read next,
    /// one at a time, without a prompt.
    pending_lines: Vec<u8>,
}

impl Default for EditState {
    fn default() -> Self {
        EditState {
            history: History::default(),
            hist_exp: ExpandState::default(),
            editor: Editor::default(),
            comp: complete::CompState::default(),
            history_on: false,
            history_enabled_by_command: false,
            hist_expand: false,
            editing: false,
            command_number: 1,
            eof_count: 0,
            inputrc_done: false,
            menu: None,
            reedit: Vec::new(),
            interrupted: false,
            login: false,
            exit_called: false,
            pending_lines: Vec::new(),
        }
    }
}

/// What reading a line gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Read {
    /// A line was added to the buffer.
    Line,
    /// End of input.
    Eof,
    /// The command being typed is dropped (Ctrl-C, a failed history
    /// expansion, `:p`).
    Discard,
    /// A trap run at the prompt (Ctrl-C) ran `exit` with this status.
    Exit(i32),
}

/// `$HISTFILE`, or `None` when it is unset or empty.
pub fn hist_file(sh: &Shell) -> Option<Vec<u8>> {
    sh.vars
        .get(b"HISTFILE")
        .filter(|f| !f.is_empty())
        .map(<[u8]>::to_vec)
}

pub(crate) fn hist_filter(sh: &Shell) -> Filter {
    Filter::new(
        sh.vars.get(b"HISTCONTROL"),
        sh.vars.get(b"HISTIGNORE"),
        sh.vars.get(b"HISTSIZE"),
    )
}

fn os(p: &[u8]) -> &std::ffi::OsStr {
    <std::ffi::OsStr as crate::shell::FromBytesCompat>::from_bytes_compat(p)
}

/// The defaults of an interactive shell, set before the command line's
/// options and the startup files can change them: line editing,
/// history and `!` expansion on, `HISTFILE` and `HISTSIZE`.
pub fn defaults(sh: &mut Shell) {
    // `set -o emacs`: on in interactive shells.
    sh.edit.editing = true;
    sh.edit.history_on = true;
    sh.edit.hist_expand = true;
    if sh.vars.var(b"HISTFILE").is_none()
        && let Some(home) = sh.vars.get(b"HOME").map(<[u8]>::to_vec)
    {
        let mut f = home;
        f.extend_from_slice(b"/.azsh_history");
        let _ = sh.vars.set(b"HISTFILE", f);
    }
    if sh.vars.get(b"HISTSIZE").is_none() {
        let _ = sh.vars.set(b"HISTSIZE", b"500".to_vec());
    }
}

/// After the startup files: the inputrc file is read, `HISTFILESIZE`
/// defaults to `HISTSIZE`, and the history file is read (if
/// `read_history`).
pub fn start(sh: &mut Shell, read_history: bool) {
    if sh.vars.get(b"HISTFILESIZE").is_none() {
        let v = sh.vars.get(b"HISTSIZE").unwrap_or(b"500").to_vec();
        let _ = sh.vars.set(b"HISTFILESIZE", v);
    }
    if sh.edit.editing {
        load_inputrc(sh, false);
    }
    if !sh.edit.history_on || !read_history {
        return;
    }
    load_history(sh);
}

/// Enabling history during a script reads an explicit HISTFILE if the
/// shell has no entries yet. Noninteractive shells have no default path.
pub(crate) fn set_history(sh: &mut Shell, on: bool) {
    sh.edit.history_on = on;
    sh.edit.history_enabled_by_command = on && sh.command_count != 0;
    if !on {
        sh.edit.history.last_added = false;
        return;
    }
    if sh.vars.get(b"HISTSIZE").is_none() {
        let _ = sh.vars.set(b"HISTSIZE", b"500".to_vec());
    }
    if sh.vars.get(b"HISTFILESIZE").is_none() {
        let size = sh.vars.get(b"HISTSIZE").unwrap_or(b"500").to_vec();
        let _ = sh.vars.set(b"HISTFILESIZE", size);
    }
    if sh.edit.history_enabled_by_command && sh.edit.history.entries.is_empty() {
        load_history(sh);
    }
}

fn load_history(sh: &mut Shell) {
    if let Some(f) = hist_file(sh)
        && let Ok(data) = std::fs::read(os(&f))
    {
        let multi = sh.shopt.lithist;
        let n = sh.edit.history.read(&data, multi);
        sh.edit.history.file_lines = n;
        if let Some(n) = hist_filter(sh).size {
            sh.edit.history.trim(n);
        }
        sh.edit.history.saved = sh.edit.history.entries.len();
    }
}

/// Whether history files get `#<time>` lines (`HISTTIMEFORMAT` is set).
pub fn stamps(sh: &Shell) -> bool {
    sh.vars.get(b"HISTTIMEFORMAT").is_some()
}

/// New history files are private even under a permissive umask. A full
/// rewrite also narrows an existing regular file's permissions, without
/// changing permissions on devices such as /dev/null.
fn write_history_bytes(file: &[u8], data: &[u8], append: bool) -> std::io::Result<()> {
    use oscall::fs::{self, unix::MetadataExt};
    let io_error = |e: sys::Error| std::io::Error::from_raw_os_error(e.raw_os_error());
    let opts = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .append(append)
        .truncate(!append)
        .mode(0o600);
    let handle = fs::open(file, &opts).map_err(io_error)?;
    if !append {
        let meta = fs::handle_metadata(&handle).map_err(io_error)?;
        if meta.is_file() && meta.raw_mode() & 0o177 != 0 {
            fs::set_handle_permissions(
                &handle,
                fs::Permissions::from_mode(meta.raw_mode() & 0o600),
            )
            .map_err(io_error)?;
        }
    }
    let fd = sys::into_raw(handle);
    sys::write_all(fd, data)
        .and(sys::close_checked(fd))
        .map_err(io_error)
}

/// Appends the lines entered since the last save to `file`, then cuts
/// the file to `HISTFILESIZE` lines.
pub fn append_history(sh: &mut Shell, file: &[u8]) -> std::io::Result<()> {
    let h = &sh.edit.history;
    let new = h.serialize(h.saved, stamps(sh));
    let added = h.entries.len().saturating_sub(h.saved);
    if !new.is_empty() {
        write_history_bytes(file, &new, true)?;
    }
    sh.edit.history.saved = sh.edit.history.entries.len();
    sh.edit.history.file_lines += added;
    truncate_file(sh, file)
}

/// Writes the whole list to `file`, then cuts it to `HISTFILESIZE`.
pub fn write_history(sh: &mut Shell, file: &[u8]) -> std::io::Result<()> {
    let data = sh.edit.history.serialize(0, stamps(sh));
    write_history_bytes(file, &data, false)?;
    sh.edit.history.saved = sh.edit.history.entries.len();
    sh.edit.history.stifled = false;
    sh.edit.history.file_lines = sh.edit.history.entries.len();
    truncate_file(sh, file)
}

/// Cuts the history file to `HISTFILESIZE` lines.
pub fn truncate_file(sh: &mut Shell, file: &[u8]) -> std::io::Result<()> {
    let max = history::parse_size(sh.vars.get(b"HISTFILESIZE"), 500);
    if let Some(max) = max {
        let data = std::fs::read(os(file))?;
        let kept = history::truncate_lines(&data, max);
        if kept.len() != data.len() {
            write_history_bytes(file, kept, false)?;
        }
        let h = &mut sh.edit.history;
        h.file_lines = h.file_lines.min(max);
    }
    Ok(())
}

/// Saves the history when the shell ends, as bash does: the lines of
/// this session are appended to the file, unless some of them were
/// dropped from the list (`HISTSIZE`) and `histappend` is off: then the
/// list is written over the file.
pub fn save(sh: &mut Shell) {
    if !sh.edit.history_on {
        return;
    }
    let h = &sh.edit.history;
    if h.saved >= h.entries.len() && !h.stifled {
        return;
    }
    if let Some(f) = hist_file(sh) {
        let _ = if sh.shopt.histappend || !sh.edit.history.stifled {
            append_history(sh, &f)
        } else {
            write_history(sh, &f)
        };
    }
}

/// Adds a complete command to the history (lines joined as `cmdhist`
/// does).
pub fn record(sh: &mut Shell, text: &[u8]) {
    if !sh.edit.history_on {
        return;
    }
    // `lithist`: the lines stay lines.
    let line = if sh.shopt.lithist {
        text.strip_suffix(b"\n").unwrap_or(text).to_vec()
    } else {
        history::join_lines(text)
    };
    let f = hist_filter(sh);
    sh.edit.history.last_added = sh.edit.history.add(&line, &f);
}

/// Read a script command one physical line at a time. Each line has
/// access to the previous complete history entry. Here-document bodies
/// bypass history expansion entirely, even in nested substitutions.
pub(crate) fn script_input(
    sh: &mut Shell,
    first_line: usize,
    mut read: impl FnMut(&mut Vec<u8>),
) -> (usize, Vec<u8>) {
    let mut text = Vec::new();
    let mut consumed = 0;
    let mut lineno = first_line;
    let mut literal = false;
    let mut quote = None;
    loop {
        let mut raw = Vec::new();
        read(&mut raw);
        if raw.is_empty() {
            break;
        }
        consumed += raw.len();
        let newline = raw.ends_with(b"\n");
        let line = if literal || !sh.edit.hist_expand {
            raw
        } else {
            // A single quote opened on an earlier physical line still
            // protects text up to its closing quote.
            let prefix = if quote == Some(b'\'') {
                raw.iter()
                    .position(|&b| b == b'\'')
                    .map_or(raw.len(), |i| i + 1)
            } else {
                0
            };
            let saved = std::mem::replace(&mut sh.specials.lineno, lineno);
            let expanded = expand_after(sh, &raw, false, prefix);
            sh.specials.lineno = saved;
            let Some(line) = expanded else {
                if text.is_empty() {
                    return (consumed, text);
                }
                continue;
            };
            history::scan_line(&line, &mut quote, &mut Default::default());
            line
        };
        if !sh.shopt.cmdhist {
            record(sh, &line);
        }
        text.extend_from_slice(&line);
        lineno += 1;
        if !newline {
            break;
        }
        let mut reader = crate::parser::Reader::new(&text).starting_at_line(first_line);
        reader.set_input_complete(false);
        reader.set_posix(sh.opts.posix);
        reader.encoding = sh.encoding();
        let result = reader.next_command_with_extglob(sh.alias_table(), sh.shopt.extglob);
        literal = reader.waiting_for_heredoc;
        let continued = line
            .strip_suffix(b"\n")
            .is_some_and(|s| s.iter().rev().take_while(|&&b| b == b'\\').count() % 2 == 1);
        if !continued && !result.is_err_and(|e| e.incomplete) {
            break;
        }
    }
    if sh.shopt.cmdhist && !text.is_empty() {
        record(sh, &text);
    }
    (consumed, text)
}

/// Whether `buf` holds a command that goes on past its end.
pub fn incomplete(buf: &[u8]) -> bool {
    let mut p = crate::parser::Parser::new(buf);
    loop {
        match p.next_command() {
            Ok(Some(_)) => {}
            Ok(None) => return false,
            Err(e) => return e.incomplete,
        }
    }
}

/// History expansion of one input line. `None`: the line is dropped
/// (an error, or `:p`, which prints it). With `edited` (the line editor
/// read it), `histverify` gives an expanded line back for editing, and
/// `histreedit` a line whose expansion failed.
pub fn expand_line(sh: &mut Shell, line: &[u8], edited: bool) -> Option<Vec<u8>> {
    expand_after(sh, line, edited, 0)
}

fn expand_after(sh: &mut Shell, line: &[u8], edited: bool, prefix: usize) -> Option<Vec<u8>> {
    if !sh.edit.hist_expand {
        return Some(line.to_vec());
    }
    let entries = std::mem::take(&mut sh.edit.history.entries);
    let r = history::expand_with_options(
        &line[prefix..],
        &entries,
        sh.edit.history.base,
        &mut sh.edit.hist_exp,
        sh.opts.posix,
        sh.vars.get(b"histchars"),
    );
    sh.edit.history.entries = entries;
    let strip = |l: &[u8]| l.strip_suffix(b"\n").unwrap_or(l).to_vec();
    match r {
        Ok(Expanded::Unchanged) => Some(line.to_vec()),
        Ok(Expanded::Changed(mut l)) => {
            if prefix != 0 {
                l.splice(..0, line[..prefix].iter().copied());
            }
            if edited && sh.shopt.histverify {
                sh.edit.reedit = strip(&l);
                return None;
            }
            // bash shows what will run, on standard error.
            let _ = sys::write_all(2, &l);
            if !l.ends_with(b"\n") {
                let _ = sys::write_all(2, b"\n");
            }
            Some(l)
        }
        Ok(Expanded::Print(mut l)) => {
            if prefix != 0 {
                l.splice(..0, line[..prefix].iter().copied());
            }
            let _ = sys::write_all(2, &l);
            if !l.ends_with(b"\n") {
                let _ = sys::write_all(2, b"\n");
            }
            record(sh, &l);
            None
        }
        Err(e) => {
            sh.error(e);
            if edited && sh.shopt.histreedit {
                sh.edit.reedit = strip(line);
            }
            None
        }
    }
}

/// Reads one line of an interactive shell into `buf` (which holds the
/// lines of the command so far): shows the prompt, edits the line when
/// input is a terminal, expands history, and records complete commands.
pub fn read_input(sh: &mut Shell, fd: i32, buf: &mut Vec<u8>) -> Read {
    let mut line = Vec::new();
    let mut edited = false;
    let r = if !sh.edit.pending_lines.is_empty() {
        // The next line of a pasted text: as bash, each line is read
        // (and goes to the history) on its own.
        let p = &mut sh.edit.pending_lines;
        let n = p
            .iter()
            .position(|&c| c == b'\n')
            .map_or(p.len(), |i| i + 1);
        line = p.drain(..n).collect();
        edited = true;
        Read::Line
    } else if sh.edit.editing && sys::isatty(fd) {
        let which: &[u8] = if buf.is_empty() { b"PS1" } else { b"PS2" };
        let prompt = sh.prompt(which);
        match terminal::RawMode::enter(fd) {
            Ok(raw) => {
                edited = true;
                let initial = std::mem::take(&mut sh.edit.reedit);
                edit_line(sh, fd, &prompt, &mut line, Some(raw), &initial)
            }
            Err(_) => plain(fd, &prompt, &mut line),
        }
    } else {
        let which: &[u8] = if buf.is_empty() { b"PS1" } else { b"PS2" };
        let prompt = sh.prompt(which);
        plain(fd, &prompt, &mut line)
    };
    if let Some(i) = line.iter().position(|&c| c == b'\n')
        && i + 1 < line.len()
    {
        let rest = line.split_off(i + 1);
        sh.edit.pending_lines.splice(0..0, rest);
    }
    match r {
        Read::Eof if line.is_empty() => {
            if buf.is_empty() && ignore_eof(sh) {
                return Read::Discard;
            }
            return Read::Eof;
        }
        Read::Discard => {
            if std::mem::take(&mut sh.edit.interrupted) {
                return interrupted(sh);
            }
            return Read::Discard;
        }
        Read::Exit(n) => return Read::Exit(n),
        _ => {}
    }
    sh.edit.eof_count = 0;
    let Some(line) = expand_line(sh, &line, edited) else {
        return Read::Discard;
    };
    let eof = r == Read::Eof;
    buf.extend_from_slice(&line);
    if !sh.shopt.cmdhist {
        // Each line is an entry of its own.
        record(sh, &line);
        if !incomplete(buf) {
            sh.edit.command_number += 1;
        }
    } else if !incomplete(buf) {
        let text = buf.clone();
        record(sh, &text);
        sh.edit.command_number += 1;
    }
    if eof { Read::Eof } else { Read::Line }
}

/// After Ctrl-C at the prompt: a `SIGINT` trap runs.
fn interrupted(sh: &mut Shell) -> Read {
    match sigint_trap(sh) {
        Err(Flow::Exit(n)) => Read::Exit(n),
        _ => Read::Discard,
    }
}

/// Whether `SIGINT` has a trap that runs a command.
fn sigint_trapped(sh: &Shell) -> bool {
    sh.traps
        .command(sys::sig::SIGINT)
        .is_some_and(|c| !c.is_empty())
}

/// Ctrl-C ended a line being edited (at the prompt or for `read -e`):
/// the `SIGINT` trap runs, if there is one. Returns whether there was;
/// `Err` when it ran `exit`.
pub fn sigint_trap(sh: &mut Shell) -> Result<bool, Flow> {
    let Some(cmd) = sh
        .traps
        .command(sys::sig::SIGINT)
        .filter(|c| !c.is_empty())
        .map(<[u8]>::to_vec)
    else {
        return Ok(false);
    };
    sh.run_numbered_trap(&cmd, crate::trap::TrapKind::Signal, sys::sig::SIGINT)?;
    let _ = sys::write_all(2, b"\n");
    Ok(true)
}

/// `IGNOREEOF`: whether this end of file is ignored.
fn ignore_eof(sh: &mut Shell) -> bool {
    let Some(v) = sh.vars.get(b"IGNOREEOF") else {
        return false;
    };
    let max: usize = std::str::from_utf8(v)
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(10);
    sh.edit.eof_count += 1;
    if sh.edit.eof_count > max {
        return false;
    }
    let _ = sys::write_all(2, b"Use \"exit\" to leave the shell.\n");
    true
}

fn plain(fd: i32, prompt: &[u8], line: &mut Vec<u8>) -> Read {
    let _ = sys::write_all(2, &display::strip_markers(prompt));
    let mut b = [0u8; 1];
    loop {
        match sys::read(fd, &mut b) {
            Ok(1) => {
                line.push(b[0]);
                if b[0] == b'\n' {
                    return Read::Line;
                }
            }
            _ => return Read::Eof,
        }
    }
}

/// Whether more input is waiting on `fd` (a paste): drawing can wait.
fn input_pending(fd: i32) -> bool {
    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }
    let mut p = PollFd {
        fd,
        events: 1,
        revents: 0,
    };
    let ts = [0usize; 2];
    // SAFETY: ppoll reads one pollfd and a zero timeout, and writes
    // `revents`.
    let r = unsafe {
        oscall::raw::linux::syscall!(PPOLL, &raw mut p, 1usize, ts.as_ptr(), 0usize, 0usize)
    };
    matches!(r, Ok(n) if n > 0)
}

struct Screen {
    fd_out: i32,
    width: usize,
    row: usize,
    /// Last row of the line as last drawn (from its first).
    end: usize,
}

/// `SIGWINCH` came while a line was read.
static WINCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `SIGWINCH`.
const SIGWINCH: i32 = 28;

extern "C" fn on_winch(_: i32) {
    WINCH.store(true, std::sync::atomic::Ordering::SeqCst);
}

impl Screen {
    fn draw(&mut self, ed: &Editor, prompt: &[u8]) {
        let (p, b, pos) = ed.view(prompt);
        let colors = ed.region.filter(|_| !ed.searching()).map(|r| {
            (
                r,
                keymap::parse_keyseq(ed.vars.string("active-region-start-color").as_bytes()),
                keymap::parse_keyseq(ed.vars.string("active-region-end-color").as_bytes()),
            )
        });
        let hl = colors.as_ref().map(|(r, a, b)| display::Highlight {
            range: *r,
            start: a,
            end: b,
        });
        let d = display::draw_highlighted(&p, &b, pos, self.width, self.row, hl);
        let _ = sys::write_all(self.fd_out, &d.out);
        self.row = d.cursor_row;
        self.end = d.end_row;
    }

    /// The terminal changed size: as readline, the line's last row is
    /// cleared and the line drawn again from there, `width` wide.
    fn resized(&mut self, ed: &Editor, prompt: &[u8], width: usize) {
        let mut out = Vec::new();
        if self.end > self.row {
            out.extend_from_slice(format!("\x1b[{}B", self.end - self.row).as_bytes());
        }
        out.extend_from_slice(b"\r\x1b[K");
        let _ = sys::write_all(self.fd_out, &out);
        self.row = 0;
        self.width = width;
        self.draw(ed, prompt);
    }

    /// Draws the line with the cursor at its end, and moves below it.
    fn leave(&mut self, ed: &Editor, prompt: &[u8], extra: &[u8]) {
        let mut end = extra.to_vec();
        end.extend_from_slice(b"\r\n");
        self.leave_with(ed, prompt, &end);
    }

    /// Erases the prompt and line, leaving the cursor where the prompt
    /// started.
    fn erase(&mut self) {
        let mut out = b"\r".to_vec();
        if self.row > 0 {
            out.extend_from_slice(format!("\x1b[{}A", self.row).as_bytes());
        }
        out.extend_from_slice(b"\x1b[J");
        let _ = sys::write_all(self.fd_out, &out);
        self.row = 0;
    }

    /// Draws the line with the cursor at its end, then `end`.
    fn leave_with(&mut self, ed: &Editor, prompt: &[u8], end: &[u8]) {
        let p = if ed.searching() {
            prompt.into()
        } else {
            ed.view(prompt).0
        };
        let d = display::draw(&p, &ed.buf, ed.buf.len(), self.width, self.row);
        let mut out = d.out;
        // A full last row already put the cursor on the next one.
        let end = match end.strip_prefix(b"\r\n") {
            Some(rest) if d.wrapped => rest,
            _ => end,
        };
        out.extend_from_slice(end);
        let _ = sys::write_all(self.fd_out, &out);
        self.row = 0;
    }
}

fn read_byte(fd: i32) -> Option<u8> {
    let mut b = [0u8; 1];
    match sys::read(fd, &mut b) {
        Ok(1) => Some(b[0]),
        _ => None,
    }
}

/// Waits up to `ms` milliseconds (`None`: for ever) for input on `fd`.
fn wait_input(fd: i32, ms: Option<u64>) -> bool {
    let Some(ms) = ms else {
        return true;
    };
    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }
    let mut p = PollFd {
        fd,
        events: 1,
        revents: 0,
    };
    let ts = [(ms / 1000) as usize, ((ms % 1000) * 1_000_000) as usize];
    // SAFETY: ppoll reads one pollfd and a timeout, and writes `revents`.
    let r = unsafe {
        oscall::raw::linux::syscall!(PPOLL, &raw mut p, 1usize, ts.as_ptr(), 0usize, 0usize)
    };
    !matches!(r, Ok(0))
}

fn bell(sh: &Shell) {
    if sh.edit.editor.vars.string("bell-style") == "audible" {
        let _ = sys::write_all(2, b"\x07");
    }
}

/// Edits one line on terminal `fd` (in raw mode while `raw` lives),
/// starting with `initial`.
fn edit_line(
    sh: &mut Shell,
    fd: i32,
    prompt: &[u8],
    line: &mut Vec<u8>,
    mut raw: Option<terminal::RawMode>,
    initial: &[u8],
) -> Read {
    load_inputrc(sh, false);
    sh.edit.editor.vi_mode = sh.opts.vi;
    {
        let hist = &sh.edit.history.entries;
        let ed = &mut sh.edit.editor;
        ed.reset(hist);
        if !initial.is_empty() {
            ed.preload(initial);
        }
    }
    let mut scr = Screen {
        fd_out: 2,
        width: terminal::columns(sh.vars.get(b"COLUMNS")),
        row: 0,
        end: 0,
    };
    // A change of the terminal's size redraws the line (unless a trap
    // takes the signal).
    let own_winch = sh.traps.command(SIGWINCH).is_none() && !sys::signal_ignored(SIGWINCH);
    if own_winch {
        WINCH.store(false, std::sync::atomic::Ordering::SeqCst);
        let _ = sys::catch_signal(SIGWINCH, on_winch);
    }
    // Bracketed paste, as readline: on while the line is read, when the
    // terminal is known.
    let paste = sh.edit.editor.vars.on("enable-bracketed-paste")
        && !matches!(sh.vars.get(b"TERM"), None | Some(b"" | b"dumb"));
    if paste {
        let _ = sys::write_all(2, b"\x1b[?2004h");
    }
    let paste_off = |eof: bool| {
        if paste {
            let _ = sys::write_all(
                2,
                if eof {
                    b"\x1b[?2004l\r\n"
                } else {
                    b"\x1b[?2004l\r"
                },
            );
        }
    };
    scr.draw(&sh.edit.editor, prompt);
    // A drawing put off while keys were coming (a paste) is done before
    // waiting for more.
    let mut stale = false;
    let result = loop {
        if stale && sh.edit.editor.queue_is_empty() && !input_pending(fd) {
            stale = false;
            scr.draw(&sh.edit.editor, prompt);
        }
        if sh.edit.editor.queue_is_empty() && !sh.edit.editor.is_pending() {
            // Wait for a key; meanwhile, `set -b` job reports and traps.
            match sh.wait_for_input(fd) {
                crate::jobs::InputWait::Ready => {}
                crate::jobs::InputWait::JobsChanged => {
                    scr.leave(&sh.edit.editor, prompt, b"");
                    drop(raw.take());
                    sh.notify_jobs();
                    raw = terminal::RawMode::enter(fd).ok();
                    scr.draw(&sh.edit.editor, prompt);
                    continue;
                }
                crate::jobs::InputWait::Interrupted => {
                    let width = terminal::columns(sh.vars.get(b"COLUMNS"));
                    if WINCH.swap(false, std::sync::atomic::Ordering::SeqCst) {
                        scr.resized(&sh.edit.editor, prompt, width);
                        continue;
                    }
                    scr.width = width;
                    if crate::trap::any_pending() {
                        scr.leave(&sh.edit.editor, prompt, b"");
                        drop(raw.take());
                        let r = sh.run_pending_traps();
                        raw = terminal::RawMode::enter(fd).ok();
                        match r {
                            Ok(()) => {}
                            Err(Flow::Exit(n)) => break Read::Exit(n),
                            Err(_) => break Read::Discard,
                        }
                    }
                    scr.draw(&sh.edit.editor, prompt);
                    continue;
                }
            }
        }
        let hist = std::mem::take(&mut sh.edit.history.entries);
        let ed = &mut sh.edit.editor;
        let out = if let Some(b) = ed.queued() {
            Some(ed.feed(b, &hist))
        } else if ed.is_pending() && !wait_input(fd, ed.keyseq_timeout()) {
            Some(ed.timeout(&hist))
        } else {
            read_byte(fd).map(|b| ed.feed(b, &hist))
        };
        sh.edit.history.entries = hist;
        let Some(out) = out else {
            let ed = &sh.edit.editor;
            scr.leave(ed, prompt, b"");
            line.extend_from_slice(&ed.buf);
            break Read::Eof;
        };
        match out {
            Outcome::Nothing | Outcome::Pending => {}
            Outcome::Redraw => {
                if input_pending(fd) {
                    stale = true;
                } else {
                    scr.draw(&sh.edit.editor, prompt);
                }
            }
            Outcome::Bell => {
                bell(sh);
                scr.draw(&sh.edit.editor, prompt);
            }
            Outcome::Accept => {
                let ed = &sh.edit.editor;
                scr.leave(ed, prompt, b"");
                line.extend_from_slice(&ed.buf);
                line.push(b'\n');
                break Read::Line;
            }
            Outcome::Eof => {
                break Read::Eof;
            }
            Outcome::Interrupt => {
                // A trap's output goes over the line, as in bash.
                let end: &[u8] = if sigint_trapped(sh) {
                    b"^C\r"
                } else {
                    b"^C\r\n"
                };
                scr.leave_with(&sh.edit.editor, prompt, end);
                sh.status = 130;
                sh.edit.interrupted = true;
                break Read::Discard;
            }
            Outcome::ClearScreen => {
                let _ = sys::write_all(2, b"\x1b[H\x1b[2J");
                scr.row = 0;
                scr.draw(&sh.edit.editor, prompt);
            }
            Outcome::Complete => {
                let (buf, pos, kind) = {
                    let ed = &sh.edit.editor;
                    (ed.buf.clone(), ed.pos, ed.comp_kind)
                };
                let found = complete::complete_kind(sh, &buf, pos, b'\t', kind);
                let vars = sh.edit.editor.vars.clone();
                let show_all = vars.on("show-all-if-ambiguous");
                let show_unmodified = vars.on("show-all-if-unmodified");
                let vi = sh.edit.editor.mode != keymap::Map::Emacs;
                // As readline: the common prefix goes in; with several
                // matches the bell rings (not in vi mode), and the next
                // Tab lists them only if this one changed nothing.
                let mut changed = false;
                if let Some(text) = complete::insertion(&found)
                    && text[..] != buf[found.start..pos]
                {
                    if vars.on("skip-completed-text") && pos < buf.len() {
                        // What follows the cursor and matches the
                        // completion is not typed again; the space and
                        // closing quote after a single match are left
                        // out.
                        let mut core = text.clone();
                        if found.matches.len() == 1 {
                            if core.ends_with(b" ") {
                                core.pop();
                            }
                            if let Some(q) = found.quote
                                && core.len() > 1
                                && core.ends_with(&[q])
                            {
                                core.pop();
                            }
                        }
                        let mut s = found.start;
                        let mut r = &core[..];
                        while s < buf.len() && !r.is_empty() && buf[s] == r[0] {
                            s += 1;
                            r = &r[1..];
                        }
                        let ed = &mut sh.edit.editor;
                        if s < pos || !r.is_empty() {
                            ed.replace(s, pos.max(s), r);
                        }
                        ed.pos = s + r.len();
                    } else {
                        sh.edit.editor.replace(found.start, pos, &text);
                    }
                    changed = true;
                }
                if found.matches.is_empty() {
                    bell(sh);
                } else if found.matches.len() > 1 {
                    if show_all || (show_unmodified && !changed) {
                        scr.leave(&sh.edit.editor, prompt, b"");
                        list(sh, fd, &found, scr.width);
                    } else if !vi {
                        bell(sh);
                    }
                }
                let ed = &mut sh.edit.editor;
                if changed {
                    ed.completion_changed();
                } else {
                    ed.completed();
                }
                if !found.matches.is_empty() {
                    ed.after_vi_complete();
                }
                scr.draw(&sh.edit.editor, prompt);
            }
            Outcome::List => {
                let (buf, pos, kind) = {
                    let ed = &sh.edit.editor;
                    (ed.buf.clone(), ed.pos, ed.comp_kind)
                };
                let found = complete::complete_kind(sh, &buf, pos, b'?', kind);
                if found.matches.is_empty() {
                    bell(sh);
                } else {
                    scr.leave(&sh.edit.editor, prompt, b"");
                    list(sh, fd, &found, scr.width);
                }
                scr.draw(&sh.edit.editor, prompt);
            }
            Outcome::InsertCompletions => {
                let (buf, pos, kind) = {
                    let ed = &sh.edit.editor;
                    (ed.buf.clone(), ed.pos, ed.comp_kind)
                };
                let found = complete::complete_kind(sh, &buf, pos, b'*', kind);
                match complete::insert_all(&found) {
                    Some(text) => {
                        let ed = &mut sh.edit.editor;
                        ed.replace(found.start, pos, &text);
                        ed.after_vi_complete();
                    }
                    None => bell(sh),
                }
                scr.draw(&sh.edit.editor, prompt);
            }
            Outcome::MenuComplete(back) => {
                if !menu_complete(sh, back) {
                    bell(sh);
                }
                scr.draw(&sh.edit.editor, prompt);
            }
            Outcome::Shell => {
                scr.erase();
                drop(raw.take());
                run_bound_command(sh);
                raw = terminal::RawMode::enter(fd).ok();
                scr.draw(&sh.edit.editor, prompt);
            }
            Outcome::HistoryExpand(space) => {
                let (old, len) = (sh.edit.editor.pos, sh.edit.editor.buf.len());
                let r = history_expanded(sh);
                match r {
                    Ok(Some(l)) if space => {
                        let ed = &mut sh.edit.editor;
                        let len = ed.buf.len();
                        ed.replace(0, len, &l);
                    }
                    Ok(Some(l)) => {
                        set_line(sh, &l, old, len);
                    }
                    Ok(None) => {}
                    Err(()) if !space => bell(sh),
                    Err(()) => {}
                }
                let ed = &mut sh.edit.editor;
                if space {
                    let p = ed.pos;
                    ed.replace(p, p, b" ");
                }
                scr.draw(&sh.edit.editor, prompt);
            }
            Outcome::AliasExpand(with_history) => {
                let (old, len) = (sh.edit.editor.pos, sh.edit.editor.buf.len());
                let mut line = sh.edit.editor.buf.clone();
                if with_history && let Ok(Some(l)) = history_expanded(sh) {
                    line = l;
                }
                let line = alias_expanded(sh, &line);
                set_line(sh, &line, old, len);
                scr.draw(&sh.edit.editor, prompt);
            }
            Outcome::ShellExpand => {
                shell_expand_line(sh);
                scr.draw(&sh.edit.editor, prompt);
            }
            Outcome::Dabbrev => {
                if !dabbrev(sh) {
                    bell(sh);
                }
                scr.draw(&sh.edit.editor, prompt);
            }
            Outcome::SpellCorrect => {
                spell_correct_word(sh);
                scr.draw(&sh.edit.editor, prompt);
            }
            Outcome::TildeExpand => {
                tilde_expand_word(sh);
                scr.draw(&sh.edit.editor, prompt);
            }
            Outcome::ReReadInit => {
                load_inputrc(sh, true);
                scr.draw(&sh.edit.editor, prompt);
            }
            Outcome::Dump(kind, rc) => {
                scr.leave(&sh.edit.editor, prompt, b"");
                let text = crate::builtins_interactive::dump(sh, kind, rc);
                let _ = sys::write_all(2, &text.replace('\n', "\r\n").into_bytes());
                scr.draw(&sh.edit.editor, prompt);
            }
            Outcome::Version => {
                scr.leave(&sh.edit.editor, prompt, b"");
                let _ = sys::write_all(
                    2,
                    format!("azsh, version {}\r\n", crate::VERSION).as_bytes(),
                );
                scr.draw(&sh.edit.editor, prompt);
            }
            Outcome::EditExternal => {
                scr.leave(&sh.edit.editor, prompt, b"");
                paste_off(false);
                drop(raw.take());
                match edit_and_execute(sh) {
                    Some(n) => break Read::Exit(n),
                    None => break Read::Discard,
                }
            }
        }
    };
    if own_winch {
        let _ = oscall::process::unix::default_signal(SIGWINCH);
    }
    paste_off(result == Read::Eof && sh.edit.editor.buf.is_empty());
    sh.opts.vi = sh.edit.editor.vi_mode;
    drop(raw);
    result
}

/// Characters of `buf` before byte `pos` (`READLINE_POINT` and
/// `READLINE_MARK` count characters, as in bash).
fn char_index(buf: &[u8], pos: usize) -> usize {
    let mut n = 0;
    let mut i = 0;
    while i < pos.min(buf.len()) {
        i = display::next_boundary(buf, i);
        n += 1;
    }
    n
}

/// The byte offset of character `n` of `buf` (its end, past the last).
fn byte_index(buf: &[u8], n: usize) -> usize {
    let mut i = 0;
    for _ in 0..n {
        if i >= buf.len() {
            break;
        }
        i = display::next_boundary(buf, i);
    }
    i
}

/// Runs the command of a `bind -x` binding, with the line in
/// `READLINE_LINE`, the cursor in `READLINE_POINT` and the mark in
/// `READLINE_MARK`, and takes back what it left there.
fn run_bound_command(sh: &mut Shell) {
    let cmd = sh.edit.editor.shell_command.clone();
    let (buf, pos) = (sh.edit.editor.buf.clone(), sh.edit.editor.pos);
    let mark = sh.edit.editor.mark().unwrap_or(0);
    let num = |n: usize| n.to_string().into_bytes();
    let _ = sh.vars.set(b"READLINE_LINE", buf.clone());
    let _ = sh.vars.set(b"READLINE_POINT", num(char_index(&buf, pos)));
    let _ = sh.vars.set(b"READLINE_MARK", num(char_index(&buf, mark)));
    let saved = sh.status;
    let _ = sh.run_source(&cmd);
    sh.status = saved;
    let line = sh.vars.get(b"READLINE_LINE").unwrap_or_default().to_vec();
    let get = |sh: &Shell, v: &[u8]| {
        sh.vars
            .get(v)
            .and_then(|p| std::str::from_utf8(p).ok()?.trim().parse::<i64>().ok())
    };
    let point = get(sh, b"READLINE_POINT");
    let new_mark = get(sh, b"READLINE_MARK");
    let _ = sh.vars.unset(b"READLINE_LINE");
    let _ = sh.vars.unset(b"READLINE_POINT");
    let _ = sh.vars.unset(b"READLINE_MARK");
    let ed = &mut sh.edit.editor;
    if line != ed.buf {
        let len = ed.buf.len();
        ed.replace(0, len, &line);
    }
    let at = |n: Option<i64>, default: usize| match n {
        Some(n) => byte_index(&line, n.max(0) as usize),
        None => default,
    };
    ed.pos = at(point, line.len()).min(ed.buf.len());
    if new_mark != Some(char_index(&buf, mark) as i64) || line != buf {
        ed.set_mark(at(new_mark, 0).min(ed.buf.len()));
    }
}

/// The line, history expanded: `Ok(None)` when nothing changed.
fn history_expanded(sh: &mut Shell) -> Result<Option<Vec<u8>>, ()> {
    let buf = sh.edit.editor.buf.clone();
    let entries = std::mem::take(&mut sh.edit.history.entries);
    let mut st = sh.edit.hist_exp.clone();
    let r = history::expand_with_options(
        &buf,
        &entries,
        sh.edit.history.base,
        &mut st,
        sh.opts.posix,
        sh.vars.get(b"histchars"),
    );
    sh.edit.history.entries = entries;
    match r {
        Ok(Expanded::Changed(l) | Expanded::Print(l)) => {
            Ok(Some(l.strip_suffix(b"\n").unwrap_or(&l).to_vec()))
        }
        Ok(Expanded::Unchanged) => Ok(None),
        Err(_) => Err(()),
    }
}

/// Puts `line` in place of the edited line (which was `old_len` long
/// with the cursor at `old`), the cursor moved as bash moves it after
/// `history-expand-line` and `alias-expand-line`: by as much as the
/// line grew, from the start of the line past the first word, or to the
/// end if it was there.
fn set_line(sh: &mut Shell, line: &[u8], old: usize, old_len: usize) {
    let ed = &mut sh.edit.editor;
    if line == ed.buf.as_slice() {
        return;
    }
    let len = ed.buf.len();
    ed.replace(0, len, line);
    if old == old_len {
        ed.pos = ed.buf.len();
    } else if old == 0 {
        ed.place_after_expansion(0, false);
    } else {
        let p = old as i64 + line.len() as i64 - old_len as i64;
        ed.pos = p.clamp(0, ed.buf.len() as i64) as usize;
        while ed.pos > 0 && ed.pos < ed.buf.len() && (ed.buf[ed.pos] & 0xc0) == 0x80 {
            ed.pos -= 1;
        }
    }
}

/// `line` with the command words that are aliases replaced by their
/// values (`alias-expand-line`).
fn alias_expanded(sh: &Shell, buf: &[u8]) -> Vec<u8> {
    // The first word of the line (and after a separator).
    let mut out = Vec::new();
    let mut i = 0;
    let mut at_cmd = true;
    while i < buf.len() {
        let c = buf[i];
        if c.is_ascii_whitespace() {
            out.push(c);
            i += 1;
            continue;
        }
        if b";&|(".contains(&c) {
            out.push(c);
            at_cmd = true;
            i += 1;
            continue;
        }
        if c == b')' {
            out.push(c);
            i += 1;
            continue;
        }
        let s = i;
        while i < buf.len() && !buf[i].is_ascii_whitespace() && !b";&|()".contains(&buf[i]) {
            i += 1;
        }
        let word = &buf[s..i];
        match sh.misc.aliases.get(word) {
            Some(v) if at_cmd => out.extend_from_slice(v),
            _ => out.extend_from_slice(word),
        }
        at_cmd = false;
    }
    out
}

/// The line with its unquoted blanks and operators (outside quotes and
/// expansions) quoted, so that it reads as one shell word.
fn as_one_word(line: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(line.len() * 2);
    // Open `$(`, `${`, `` ` `` and quotes inside them.
    let mut stack: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < line.len() {
        let c = line[i];
        let top = stack.last().copied();
        match top {
            Some(b'\'') => {
                if c == b'\'' {
                    stack.pop();
                }
            }
            Some(b'"') => match c {
                b'\\' => {
                    out.push(c);
                    i += 1;
                    if i < line.len() {
                        out.push(line[i]);
                    }
                    i += 1;
                    continue;
                }
                b'"' => {
                    stack.pop();
                }
                b'$' if matches!(line.get(i + 1), Some(b'(' | b'{')) => {
                    stack.push(if line[i + 1] == b'(' { b')' } else { b'}' });
                    out.extend_from_slice(&line[i..i + 2]);
                    i += 2;
                    continue;
                }
                b'`' => stack.push(b'`'),
                _ => {}
            },
            _ => match c {
                b'\\' => {
                    out.push(c);
                    i += 1;
                    if i < line.len() {
                        out.push(line[i]);
                    }
                    i += 1;
                    continue;
                }
                b'\'' | b'"' => stack.push(c),
                b'`' if top == Some(b'`') => {
                    stack.pop();
                }
                b'`' => stack.push(b'`'),
                b'$' if matches!(line.get(i + 1), Some(b'(' | b'{')) => {
                    stack.push(if line[i + 1] == b'(' { b')' } else { b'}' });
                    out.extend_from_slice(&line[i..i + 2]);
                    i += 2;
                    continue;
                }
                b'(' if top == Some(b')') => stack.push(b')'),
                b'{' if top == Some(b'}') => stack.push(b'}'),
                b')' | b'}' if top == Some(c) => {
                    stack.pop();
                }
                // (`{` too: no brace expansion; and the pattern
                // characters: no file names.)
                _ if top.is_none() && (c.is_ascii_whitespace() || b";&|<>(){*?[".contains(&c)) => {
                    out.push(b'\\');
                }
                _ => {}
            },
        }
        out.push(c);
        i += 1;
    }
    out
}

/// `shell-expand-line`: history and alias expansion, then the line is
/// expanded as one word (parameters, arithmetic, command substitution,
/// splitting of what they gave, quote removal; no tildes but at the
/// start, no braces, no file names), the words joined by spaces.
fn shell_expand_line(sh: &mut Shell) {
    let (old, at_end) = (
        sh.edit.editor.pos,
        sh.edit.editor.pos == sh.edit.editor.buf.len(),
    );
    let mut line = sh.edit.editor.buf.clone();
    if sh.edit.hist_expand
        && let Ok(Some(l)) = history_expanded(sh)
    {
        line = l;
    }
    let line = alias_expanded(sh, &line);
    {
        let ed = &mut sh.edit.editor;
        if line != ed.buf {
            let len = ed.buf.len();
            ed.replace(0, len, &line);
        }
        ed.place_after_expansion(old, at_end);
    }
    let (old, at_end) = (
        sh.edit.editor.pos,
        sh.edit.editor.pos == sh.edit.editor.buf.len(),
    );
    let mut src = b": ".to_vec();
    src.extend_from_slice(&as_one_word(&line));
    let words = match crate::parser::Parser::parse_all(&src) {
        Ok(prog) => match prog.first().map(|i| &i.and_or.first.commands[0]) {
            Some(crate::ast::Command::Simple(cmd)) => cmd.words[1..].to_vec(),
            _ => return bell(sh),
        },
        Err(_) => return bell(sh),
    };
    let Ok(fields) = sh.expand_words(&words) else {
        return bell(sh);
    };
    let new = fields.join(&b' ');
    let ed = &mut sh.edit.editor;
    if new != ed.buf {
        let len = ed.buf.len();
        ed.replace(0, len, &new);
    }
    ed.place_after_expansion(old, at_end);
}

/// `spell-correct-word`: the word at the cursor (or the next one, on a
/// blank) is replaced by the closest file name (bash's `dirspell`).
fn spell_correct_word(sh: &mut Shell) {
    let (buf, pos) = (sh.edit.editor.buf.clone(), sh.edit.editor.pos);
    let sep = |c: u8| c.is_ascii_whitespace() || b";&|<>()".contains(&c);
    let mut s = pos.min(buf.len());
    if s < buf.len() && sep(buf[s]) {
        while s < buf.len() && sep(buf[s]) {
            s += 1;
        }
    } else {
        while s > 0 && !sep(buf[s - 1]) {
            s -= 1;
        }
    }
    let mut e = s;
    while e < buf.len() && !sep(buf[e]) {
        e += 1;
    }
    if s == e {
        return;
    }
    let ed = &mut sh.edit.editor;
    match complete::dirspell(&buf[s..e]) {
        Some(new) => {
            ed.replace(s, e, &new);
            ed.set_mark(s);
        }
        // The cursor is left after the word.
        None => ed.pos = e,
    }
}

/// `tilde-expand`: a `~` or `~user` word at the cursor is expanded.
fn tilde_expand_word(sh: &mut Shell) {
    let (buf, pos) = (sh.edit.editor.buf.clone(), sh.edit.editor.pos);
    let mut s = pos.min(buf.len());
    while s > 0 && !buf[s - 1].is_ascii_whitespace() {
        s -= 1;
    }
    let mut e = s;
    while e < buf.len() && !buf[e].is_ascii_whitespace() {
        e += 1;
    }
    let word = &buf[s..e];
    if !word.starts_with(b"~") {
        return;
    }
    let x = complete::expand_path(sh, word);
    if x != word {
        let ed = &mut sh.edit.editor;
        ed.replace(s, e, &x);
    }
}

/// `menu-complete`: replaces the word with the next candidate in turn.
/// Returns `false` when there is none.
fn menu_complete(sh: &mut Shell, back: bool) -> bool {
    let continuing = sh.edit.editor.after_menu() && sh.edit.menu.is_some();
    if !continuing {
        let (buf, pos) = (sh.edit.editor.buf.clone(), sh.edit.editor.pos);
        let found = complete::complete(sh, &buf, pos, b'%');
        if found.matches.is_empty() {
            sh.edit.menu = None;
            return false;
        }
        let items: Vec<Vec<u8>> = found
            .matches
            .iter()
            .map(|m| {
                let one = complete::Found {
                    matches: vec![m.clone()],
                    ..found.clone()
                };
                complete::insertion(&one).unwrap_or_default()
            })
            .collect();
        // `menu-complete-display-prefix`: the common prefix comes
        // first.
        let prefix = (sh.edit.editor.vars.on("menu-complete-display-prefix") && items.len() > 1)
            .then(|| complete::insertion(&found).unwrap_or_else(|| buf[found.start..pos].to_vec()));
        sh.edit.menu = Some(Menu {
            start: found.start,
            end: pos,
            items,
            idx: None,
            orig: buf[found.start..pos].to_vec(),
        });
        if let Some(p) = prefix {
            let ed = &mut sh.edit.editor;
            ed.replace(found.start, pos, &p);
            if let Some(m) = sh.edit.menu.as_mut() {
                m.end = found.start + p.len();
            }
            sh.edit.editor.menu_completed();
            return true;
        }
    }
    let Some(m) = sh.edit.menu.as_mut() else {
        return false;
    };
    let n = m.items.len();
    // After the last candidate, the word as typed; then around again.
    let next = match (m.idx, back) {
        (None, false) => Some(0),
        (None, true) => Some(n - 1),
        (Some(i), false) if i + 1 < n => Some(i + 1),
        (Some(i), true) if i > 0 => Some(i - 1),
        _ => None,
    };
    m.idx = next;
    let text = match next {
        Some(i) => m.items[i].clone(),
        None => m.orig.clone(),
    };
    let (start, end) = (m.start, m.end);
    m.end = start + text.len();
    let ed = &mut sh.edit.editor;
    ed.replace(start, end, &text);
    ed.menu_completed();
    true
}

/// `dabbrev-expand`, as readline's `old-menu-complete` over the words
/// of the history: their common prefix first (with the bell), then each
/// word in turn. Returns `false` to ring the bell.
fn dabbrev(sh: &mut Shell) -> bool {
    let continuing = sh.edit.editor.after_menu() && sh.edit.menu.is_some();
    if !continuing {
        let (buf, pos) = (sh.edit.editor.buf.clone(), sh.edit.editor.pos);
        let start = complete::dabbrev_start(sh, &buf, pos);
        let words = complete::history_words(sh, &buf[start..pos]);
        if words.is_empty() {
            sh.edit.menu = None;
            return false;
        }
        let mut items = vec![complete::common_prefix(&words)];
        if words.len() > 1 {
            items.extend(words);
        }
        sh.edit.menu = Some(Menu {
            start,
            end: pos,
            items,
            idx: Some(0),
            orig: buf[start..pos].to_vec(),
        });
    }
    let Some(m) = sh.edit.menu.as_mut() else {
        return false;
    };
    let n = m.items.len();
    let i = if n == 1 {
        0
    } else {
        (m.idx.unwrap_or(0) + 1) % n
    };
    m.idx = Some(i);
    let text = m.items[i].clone();
    let (start, end) = (m.start, m.end);
    m.end = start + text.len();
    let ed = &mut sh.edit.editor;
    ed.replace(start, end, &text);
    ed.menu_completed();
    // Back at the common prefix: the bell.
    !(i == 0 && n > 1)
}

/// A `menu-complete` in progress.
#[derive(Clone, Debug, Default)]
pub struct Menu {
    start: usize,
    end: usize,
    items: Vec<Vec<u8>>,
    idx: Option<usize>,
    orig: Vec<u8>,
}

/// `$INPUTRC`, or `~/.inputrc`, or `/etc/inputrc`.
pub fn inputrc_path(sh: &Shell) -> Option<Vec<u8>> {
    if let Some(p) = sh.vars.get(b"INPUTRC").filter(|p| !p.is_empty()) {
        return Some(complete::expand_path(sh, p));
    }
    if let Some(p) = home_file(sh, b".inputrc")
        && oscall::fs::metadata(&p[..]).is_ok()
    {
        return Some(p);
    }
    Some(b"/etc/inputrc".to_vec())
}

/// Reads the inputrc file, the first time a line is edited or `bind`
/// runs (or again, with `again`).
pub fn load_inputrc(sh: &mut Shell, again: bool) {
    if sh.edit.inputrc_done && !again {
        return;
    }
    sh.edit.inputrc_done = true;
    sh.edit.editor.vi_mode = sh.opts.vi;
    if let Some(p) = inputrc_path(sh)
        && let Ok(data) = std::fs::read(os(&p))
    {
        let term = sh.vars.get(b"TERM").unwrap_or_default().to_vec();
        inputrc::parse(&mut sh.edit.editor, &data, &term, &p, 0, |msg| {
            let _ = sys::write_all(2, format!("readline: {msg}\n").as_bytes());
        });
    }
    sh.opts.vi = sh.edit.editor.vi_mode;
}

/// `read -e`: reads a line with the line editor from terminal `fd`,
/// showing `prompt` and starting with `initial`. `Err(130)` after
/// Ctrl-C; `Ok(None)` at end of file.
pub fn read_line_edited(
    sh: &mut Shell,
    fd: i32,
    prompt: &[u8],
    initial: &[u8],
) -> Result<Option<Vec<u8>>, i32> {
    let raw = terminal::RawMode::enter(fd).ok();
    if raw.is_none() {
        return Ok(None);
    }
    // The shell's own line, if any, is kept.
    let saved = std::mem::take(&mut sh.edit.editor.buf);
    let saved_pos = sh.edit.editor.pos;
    let mut line = Vec::new();
    let r = edit_line(sh, fd, prompt, &mut line, raw, initial);
    sh.edit.interrupted = false;
    sh.edit.editor.buf = saved;
    sh.edit.editor.pos = saved_pos;
    match r {
        Read::Line => Ok(Some(line)),
        Read::Eof if !line.is_empty() => Ok(Some(line)),
        Read::Eof => Ok(None),
        Read::Discard => Err(130),
        Read::Exit(n) => Err(n),
    }
}

/// readline's `get_y_or_n`: `Some(true)` for `y`, `Y` or space,
/// `Some(false)` for `n`, `N` or Delete (and, for the pager, `q`, `Q`),
/// `None` for Enter (the pager's one more line); Ctrl-G or Ctrl-C (or
/// end of input) abort, as `n`. Other keys ring the bell.
fn y_or_n(sh: &Shell, fd: i32, pager: bool) -> Option<bool> {
    loop {
        match read_byte(fd) {
            Some(b'y' | b'Y' | b' ') => return Some(true),
            Some(b'n' | b'N' | 0x7f) => return Some(false),
            Some(7 | 3) | None => return Some(false),
            Some(b'\r' | b'\n') if pager => return None,
            Some(b'q' | b'Q') if pager => return Some(false),
            _ => bell(sh),
        }
    }
}

/// Lists the candidates of `found` below the line as readline does:
/// asks first when there are `completion-query-items` or more, and
/// pages with `--More--` (`page-completions`).
fn list(sh: &Shell, fd: i32, found: &complete::Found, width: usize) {
    let vars = &sh.edit.editor.vars;
    let entries = complete::list_entries(sh, found);
    let query = vars.number("completion-query-items", 100);
    if query > 0 && entries.len() as i64 >= query {
        let _ = sys::write_all(
            2,
            format!("Display all {} possibilities? (y or n)", entries.len()).as_bytes(),
        );
        let yes = y_or_n(sh, fd, false) == Some(true);
        let _ = sys::write_all(2, b"\r\n");
        if !yes {
            return;
        }
    }
    let lcd = complete::lcd(found);
    let lcd = if found.filenames {
        complete::printable_part(&lcd).to_vec()
    } else {
        lcd
    };
    let o = listing::Opts {
        width,
        display_width: vars.number("completion-display-width", -1),
        horizontal: vars.on("print-completions-horizontally"),
        mark_dirs: vars.on("mark-directories"),
        visible_stats: vars.on("visible-stats"),
        colored_stats: vars.on("colored-stats"),
        colored_prefix: vars.on("colored-completion-prefix"),
        prefix_len: vars.number("completion-prefix-display-length", 0),
        ls_colors: sh.vars.get(b"LS_COLORS").map(<[u8]>::to_vec),
    };
    let lines = listing::lines(&entries, &lcd, &o);
    let page = vars.on("page-completions");
    let height = terminal::rows();
    let mut shown = 0;
    for (i, l) in lines.iter().enumerate() {
        let mut text = l.clone();
        text.extend_from_slice(b"\r\n");
        let _ = sys::write_all(2, &text);
        shown += 1;
        if page && shown >= height.saturating_sub(1) && i + 1 < lines.len() {
            let _ = sys::write_all(2, b"--More--");
            let k = y_or_n(sh, fd, true);
            let _ = sys::write_all(2, b"\r\x1b[K");
            match k {
                Some(true) => shown = 0,
                None => shown -= 1,
                Some(false) => return,
            }
        }
    }
}

/// `edit-and-execute-command`, as bash: the line goes to the history,
/// then `fc -e "${VISUAL:-${EDITOR:-emacs}}"` (`vi` in vi mode) edits
/// and runs it, taking the place of a dummy entry. With an argument,
/// `fc` edits that history entry. Returns the status if it ran `exit`.
fn edit_and_execute(sh: &mut Shell) -> Option<i32> {
    let ed = &sh.edit.editor;
    let default = if ed.vi_mode { "vi" } else { "emacs" };
    let mut cmd = format!("fc -e \"${{VISUAL:-${{EDITOR:-{default}}}}}\"");
    let line = ed.buf.clone();
    let mut dummy = false;
    match ed.edit_arg {
        Some(n) => {
            cmd.push_str(&format!(" {n}"));
            sh.edit.history.last_added = true;
        }
        None if sh.edit.history_on => {
            record(sh, &line);
            sh.edit.history.push(Vec::new(), crate::tz::now());
            sh.edit.history.last_added = true;
            dummy = true;
        }
        None => {}
    }
    let saved = sh.status;
    let r = sh.run_source(cmd.as_bytes());
    // The dummy entry goes when `fc` did not take its place.
    let h = &mut sh.edit.history;
    if dummy && h.entries.last().is_some_and(Vec::is_empty) {
        h.pop();
    }
    h.last_added = false;
    sh.status = match r {
        Ok(n) => n,
        Err(Flow::Exit(n)) => return Some(n),
        Err(_) => saved,
    };
    None
}

/// Writes `text` to a temporary file, runs `editor` (or `$FCEDIT`,
/// `$VISUAL`, `$EDITOR`, `vi`) on it, and returns what it holds then.
/// `None` when the editor failed.
pub fn edit_in_editor(sh: &mut Shell, text: &[u8], editor: Option<&[u8]>) -> Option<Vec<u8>> {
    let dir = sh
        .vars
        .get(b"TMPDIR")
        .filter(|d| !d.is_empty())
        .unwrap_or(b"/tmp")
        .to_vec();
    let mut path = dir;
    path.extend_from_slice(
        format!(
            "/azsh-edit-{}-{}.sh",
            sh.pid,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos())
        )
        .as_bytes(),
    );
    let mut body = text.to_vec();
    if !body.is_empty() && !body.ends_with(b"\n") {
        body.push(b'\n');
    }
    if let Err(e) = std::fs::write(os(&path), &body) {
        sh.error(format!("{}: {e}", lossy(&path)));
        return None;
    }
    let ed = match editor {
        Some(e) => e.to_vec(),
        None => [&b"FCEDIT"[..], b"VISUAL", b"EDITOR"]
            .iter()
            .find_map(|v| sh.vars.get(v).filter(|x| !x.is_empty()))
            .unwrap_or(b"vi")
            .to_vec(),
    };
    let mut cmd = ed;
    cmd.extend_from_slice(b" '");
    cmd.extend_from_slice(&path);
    cmd.push(b'\'');
    let saved = sh.status;
    let r = sh.run_source(&cmd);
    let ok = matches!(r, Ok(0));
    let out = std::fs::read(os(&path)).ok();
    let _ = std::fs::remove_file(os(&path));
    sh.status = saved;
    if let Err(Flow::Exit(_)) = r {
        return None;
    }
    if ok { out } else { None }
}

/// Sources `path` if it exists (startup files). Returns the exit status
/// if the file ran `exit`.
pub fn source_if_exists(sh: &mut Shell, path: &[u8]) -> Option<i32> {
    if !oscall::fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return None;
    }
    match sh.source_file(path, None) {
        Err(Flow::Exit(n)) => Some(n),
        _ => None,
    }
}

fn home_file(sh: &Shell, name: &[u8]) -> Option<Vec<u8>> {
    let mut p = sh.vars.get(b"HOME")?.to_vec();
    p.push(b'/');
    p.extend_from_slice(name);
    Some(p)
}

/// Which startup files a shell reads.
#[derive(Clone, Debug, Default)]
pub struct Startup {
    /// A login shell (`-l`, `--login`, or `argv[0]` starting with `-`).
    pub login: bool,
    /// Interactive.
    pub interactive: bool,
    /// `--noprofile`
    pub no_profile: bool,
    /// `--norc`
    pub no_rc: bool,
    /// `--rcfile FILE`
    pub rc_file: Option<Vec<u8>>,
    /// `--posix`: `$ENV` instead of `~/.azshrc`.
    pub posix: bool,
}

/// Reads the startup files: `/etc/profile` and the first of
/// `~/.azsh_profile`, `~/.profile` for a login shell; `~/.azshrc` (or
/// `--rcfile`, or `$ENV` with `--posix`) for an interactive one that is
/// not a login shell. Returns the status if one of them ran `exit`.
pub fn run_startup(sh: &mut Shell, s: &Startup) -> Option<i32> {
    if s.login {
        if !s.no_profile {
            if let Some(n) = source_if_exists(sh, b"/etc/profile") {
                return Some(n);
            }
            let names: &[&[u8]] = if s.posix {
                &[b".profile"]
            } else {
                &[b".azsh_profile", b".profile"]
            };
            for &name in names {
                if let Some(p) = home_file(sh, name)
                    && oscall::fs::metadata(&p[..]).is_ok()
                {
                    return source_if_exists(sh, &p);
                }
            }
        }
    } else if s.interactive {
        if s.posix {
            if let Some(env) = sh.vars.get(b"ENV").map(<[u8]>::to_vec)
                && !env.is_empty()
            {
                let p = complete::expand_path(sh, &env);
                return source_if_exists(sh, &p);
            }
        } else if !s.no_rc {
            let rc = match &s.rc_file {
                Some(f) => Some(f.clone()),
                None => home_file(sh, b".azshrc"),
            };
            if let Some(rc) = rc {
                return source_if_exists(sh, &rc);
            }
        }
    }
    None
}

/// What runs when an interactive shell ends: the history is saved
/// (`~/.azsh_logout` ran in [`Shell::finish`]).
pub fn on_exit(sh: &mut Shell, _s: &Startup) {
    if sh.specials.interactive_shell {
        save(sh);
    }
}

/// Whether the shell, ending, sources `~/.azsh_logout`: a login shell
/// that is interactive or ran `exit`, as bash.
pub fn logs_out(sh: &Shell) -> bool {
    sh.edit.login && !sh.is_child && (sh.opts.interactive || sh.edit.exit_called)
}

/// Read the logout file matching the invocation name, independent of
/// any changes to `$0` in a script or through `BASH_ARGV0`.
pub fn logout(sh: &mut Shell) {
    let name: &[u8] = match crate::applets_base(&sh.specials.shell_name) {
        b"bash" | b"rbash" => b".bash_logout",
        _ => b".azsh_logout",
    };
    if let Some(p) = home_file(sh, name) {
        let _ = source_if_exists(sh, &p);
    }
}

/// `$BASH_ENV`, expanded, which a non-interactive shell sources before
/// its script (not in POSIX mode). Returns the status if it ran `exit`.
pub fn run_bash_env(sh: &mut Shell) -> Option<i32> {
    let v = sh.vars.get(b"BASH_ENV")?.to_vec();
    if v.is_empty() {
        return None;
    }
    let mut src = b"_=\"".to_vec();
    for &c in &v {
        if c == b'"' || c == b'\\' {
            src.push(b'\\');
        }
        src.push(c);
    }
    src.push(b'"');
    let path = crate::parser::Parser::parse_all(&src)
        .ok()
        .and_then(|prog| {
            let item = prog.first()?;
            let crate::ast::Command::Simple(cmd) = item.and_or.first.commands.first()? else {
                return None;
            };
            let crate::ast::AssignValue::Scalar(word) = &cmd.assigns.first()?.value else {
                return None;
            };
            sh.expand_string(word).ok()
        })
        .unwrap_or(v);
    if !oscall::fs::metadata(&path[..]).is_ok_and(|m| m.is_file()) {
        return None;
    }
    match sh.source_file(&path, None) {
        Err(Flow::Exit(n)) => Some(n),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_word() {
        assert_eq!(as_one_word(b"echo $((1+2)) x"), b"echo\\ $((1+2))\\ x");
        assert_eq!(
            as_one_word(b"a 'b c' \"$(x y)\" `p q`;{a,b}"),
            b"a\\ 'b c'\\ \"$(x y)\"\\ `p q`\\;\\{a,b}"
        );
    }

    #[test]
    fn alias_words() {
        let mut sh = Shell::new(b"azsh".to_vec(), true);
        sh.misc.aliases.insert(b"ll".to_vec(), b"ls -l".to_vec());
        assert_eq!(
            alias_expanded(&sh, b"ll x; (ll) | $(ll)"),
            b"ls -l x; (ls -l) | $(ls -l)"
        );
    }
}
