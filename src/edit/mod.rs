//! Interactive input: the line editor, history, completion, prompts, and
//! the startup files of interactive and login shells.
//!
//! - [`editor`]: the key bindings, as a state machine over input bytes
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
    /// Lines are recorded in the history (interactive shells).
    pub history_on: bool,
    /// `!` history expansion (`set -H`; on in interactive shells).
    pub hist_expand: bool,
    /// The line editor is used when input is a terminal (`set -o
    /// emacs`).
    pub editing: bool,
    /// Commands read so far, for `\#`.
    pub command_number: usize,
    /// End-of-file keys in a row, for `IGNOREEOF`.
    eof_count: usize,
}

impl Default for EditState {
    fn default() -> Self {
        EditState {
            history: History::default(),
            hist_exp: ExpandState::default(),
            editor: Editor::default(),
            comp: complete::CompState::default(),
            history_on: false,
            hist_expand: false,
            editing: false,
            command_number: 1,
            eof_count: 0,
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
}

/// `$HISTFILE`, or `None` when it is unset or empty.
pub fn hist_file(sh: &Shell) -> Option<Vec<u8>> {
    sh.vars
        .get(b"HISTFILE")
        .filter(|f| !f.is_empty())
        .map(<[u8]>::to_vec)
}

fn hist_filter(sh: &Shell) -> Filter {
    Filter::new(
        sh.vars.get(b"HISTCONTROL"),
        sh.vars.get(b"HISTIGNORE"),
        sh.vars.get(b"HISTSIZE"),
    )
}

fn os(p: &[u8]) -> &std::ffi::OsStr {
    <std::ffi::OsStr as crate::shell::FromBytesCompat>::from_bytes_compat(p)
}

/// Turns history on for an interactive shell: sets `HISTFILE`,
/// `HISTSIZE` and `HISTFILESIZE` defaults and reads the history file.
pub fn start(sh: &mut Shell) {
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
    if sh.vars.get(b"HISTFILESIZE").is_none() {
        let v = sh.vars.get(b"HISTSIZE").unwrap_or(b"500").to_vec();
        let _ = sh.vars.set(b"HISTFILESIZE", v);
    }
    if let Some(f) = hist_file(sh)
        && let Ok(data) = std::fs::read(os(&f))
    {
        sh.edit.history.read(&data);
        if let Some(n) = hist_filter(sh).size {
            sh.edit.history.trim(n);
        }
        sh.edit.history.saved = sh.edit.history.entries.len();
    }
}

/// Appends the lines entered since the last save to `file`, then cuts
/// the file to `HISTFILESIZE` lines.
pub fn append_history(sh: &mut Shell, file: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let h = &sh.edit.history;
    let new = h.serialize(h.saved);
    if !new.is_empty() {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(os(file))?;
        f.write_all(&new)?;
    }
    sh.edit.history.saved = sh.edit.history.entries.len();
    truncate_file(sh, file)
}

/// Cuts the history file to `HISTFILESIZE` lines.
pub fn truncate_file(sh: &Shell, file: &[u8]) -> std::io::Result<()> {
    let max = history::parse_size(sh.vars.get(b"HISTFILESIZE"), 500);
    if let Some(max) = max {
        let data = std::fs::read(os(file))?;
        let kept = history::truncate_lines(&data, max);
        if kept.len() != data.len() {
            std::fs::write(os(file), kept)?;
        }
    }
    Ok(())
}

/// Saves the history when the shell ends.
pub fn save(sh: &mut Shell) {
    if !sh.edit.history_on {
        return;
    }
    if let Some(f) = hist_file(sh) {
        let _ = append_history(sh, &f);
    }
}

/// Adds a complete command to the history (lines joined as `cmdhist`
/// does).
pub fn record(sh: &mut Shell, text: &[u8]) {
    if !sh.edit.history_on {
        return;
    }
    let line = history::join_lines(text);
    let f = hist_filter(sh);
    sh.edit.history.add(&line, &f);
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
/// (an error, or `:p`, which prints it).
pub fn expand_line(sh: &mut Shell, line: &[u8]) -> Option<Vec<u8>> {
    if !sh.edit.hist_expand || !(line.contains(&b'!') || line.starts_with(b"^")) {
        return Some(line.to_vec());
    }
    let entries = std::mem::take(&mut sh.edit.history.entries);
    let r = history::expand(line, &entries, sh.edit.history.base, &mut sh.edit.hist_exp);
    sh.edit.history.entries = entries;
    match r {
        Ok(Expanded::Unchanged) => Some(line.to_vec()),
        Ok(Expanded::Changed(l)) => {
            // bash shows what will run, on standard error.
            let _ = sys::write_all(2, &l);
            if !l.ends_with(b"\n") {
                let _ = sys::write_all(2, b"\n");
            }
            Some(l)
        }
        Ok(Expanded::Print(l)) => {
            let _ = sys::write_all(2, &l);
            if !l.ends_with(b"\n") {
                let _ = sys::write_all(2, b"\n");
            }
            record(sh, &l);
            None
        }
        Err(e) => {
            sh.error(e);
            None
        }
    }
}

/// Reads one line of an interactive shell into `buf` (which holds the
/// lines of the command so far): shows the prompt, edits the line when
/// input is a terminal, expands history, and records complete commands.
pub fn read_input(sh: &mut Shell, fd: i32, buf: &mut Vec<u8>) -> Read {
    let which: &[u8] = if buf.is_empty() { b"PS1" } else { b"PS2" };
    let prompt = sh.prompt(which);
    let mut line = Vec::new();
    let r = if sh.edit.editing && sys::isatty(fd) {
        match terminal::RawMode::enter(fd) {
            Ok(raw) => edit_line(sh, fd, &prompt, &mut line, raw),
            Err(_) => plain(fd, &prompt, &mut line),
        }
    } else {
        plain(fd, &prompt, &mut line)
    };
    match r {
        Read::Eof if line.is_empty() => {
            if buf.is_empty() && ignore_eof(sh) {
                return Read::Discard;
            }
            return Read::Eof;
        }
        Read::Discard => return Read::Discard,
        _ => {}
    }
    sh.edit.eof_count = 0;
    let Some(line) = expand_line(sh, &line) else {
        return Read::Discard;
    };
    let eof = r == Read::Eof;
    buf.extend_from_slice(&line);
    if !incomplete(buf) {
        let text = buf.clone();
        record(sh, &text);
        sh.edit.command_number += 1;
    }
    if eof { Read::Eof } else { Read::Line }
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
}

impl Screen {
    fn draw(&mut self, ed: &Editor, prompt: &[u8]) {
        let (p, b, pos) = ed.view(prompt);
        let d = display::draw(&p, b, pos, self.width, self.row);
        let _ = sys::write_all(self.fd_out, &d.out);
        self.row = d.cursor_row;
    }

    /// Draws the line with the cursor at its end, and moves below it.
    fn leave(&mut self, ed: &Editor, prompt: &[u8], extra: &[u8]) {
        let d = display::draw(prompt, &ed.buf, ed.buf.len(), self.width, self.row);
        let mut out = d.out;
        out.extend_from_slice(extra);
        out.extend_from_slice(b"\r\n");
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

/// Edits one line on terminal `fd` (in raw mode while `raw` lives).
fn edit_line(
    sh: &mut Shell,
    fd: i32,
    prompt: &[u8],
    line: &mut Vec<u8>,
    raw: terminal::RawMode,
) -> Read {
    let mut ed = std::mem::take(&mut sh.edit.editor);
    ed.reset(&sh.edit.history.entries);
    let mut scr = Screen {
        fd_out: 2,
        width: terminal::columns(sh.vars.get(b"COLUMNS")),
        row: 0,
    };
    scr.draw(&ed, prompt);
    let result = loop {
        let Some(b) = read_byte(fd) else {
            scr.leave(&ed, prompt, b"");
            line.extend_from_slice(&ed.buf);
            break Read::Eof;
        };
        let out = ed.feed(b, &sh.edit.history.entries);
        match out {
            Outcome::Nothing => {}
            Outcome::Redraw => {
                if !input_pending(fd) {
                    scr.draw(&ed, prompt);
                }
            }
            Outcome::Bell => {
                let _ = sys::write_all(2, b"\x07");
                scr.draw(&ed, prompt);
            }
            Outcome::Accept => {
                scr.leave(&ed, prompt, b"");
                line.extend_from_slice(&ed.buf);
                line.push(b'\n');
                break Read::Line;
            }
            Outcome::Eof => {
                break Read::Eof;
            }
            Outcome::Interrupt => {
                scr.leave(&ed, prompt, b"^C");
                sh.status = 130;
                break Read::Discard;
            }
            Outcome::ClearScreen => {
                let _ = sys::write_all(2, b"\x1b[H\x1b[2J");
                scr.row = 0;
                scr.draw(&ed, prompt);
            }
            Outcome::Complete => {
                let found = complete::complete(sh, &ed.buf, ed.pos, b'\t');
                match complete::insertion(&found) {
                    Some(text) => {
                        let pos = ed.pos;
                        ed.replace(found.start, pos, &text);
                        ed.completed();
                    }
                    None => {
                        let _ = sys::write_all(2, b"\x07");
                    }
                }
                scr.draw(&ed, prompt);
            }
            Outcome::List => {
                let found = complete::complete(sh, &ed.buf, ed.pos, b'?');
                if found.matches.is_empty() {
                    let _ = sys::write_all(2, b"\x07");
                } else {
                    scr.leave(&ed, prompt, b"");
                    list(fd, &complete::display_names(&found), scr.width);
                }
                scr.draw(&ed, prompt);
            }
            Outcome::EditExternal => {
                scr.leave(&ed, prompt, b"");
                drop(raw);
                let text = ed.buf.clone();
                sh.edit.editor = ed;
                return match edit_in_editor(sh, &text, None) {
                    Some(t) => {
                        let _ = sys::write_all(2, &t);
                        line.extend_from_slice(&t);
                        if !line.ends_with(b"\n") {
                            line.push(b'\n');
                        }
                        Read::Line
                    }
                    None => Read::Discard,
                };
            }
        }
    };
    sh.edit.editor = ed;
    drop(raw);
    result
}

/// How many completions are shown without asking first
/// (readline's `completion-query-items`).
const QUERY_ITEMS: usize = 100;

/// Lists completions in columns below the line, asking first when there
/// are many, and paging with `--More--`.
fn list(fd: i32, items: &[Vec<u8>], width: usize) {
    if items.len() >= QUERY_ITEMS {
        let _ = sys::write_all(
            2,
            format!("Display all {} possibilities? (y or n)", items.len()).as_bytes(),
        );
        let yes = loop {
            match read_byte(fd) {
                Some(b'y' | b'Y' | b' ') => break true,
                Some(b'n' | b'N' | 0x7f | 3 | 7) | None => break false,
                _ => {}
            }
        };
        let _ = sys::write_all(2, b"\r\n");
        if !yes {
            return;
        }
    }
    let text = display::columns(items, width);
    let lines: Vec<&[u8]> = text.split_inclusive(|&c| c == b'\n').collect();
    let page = terminal::rows().saturating_sub(1).max(1);
    let mut shown = 0;
    let mut until = page;
    while shown < lines.len() {
        if shown == until {
            let _ = sys::write_all(2, b"--More--");
            let k = read_byte(fd);
            let _ = sys::write_all(2, b"\r\x1b[K");
            match k {
                Some(b' ') => until += page,
                Some(b'\r' | b'\n') => until += 1,
                _ => return,
            }
        }
        let _ = sys::write_all(2, lines[shown]);
        shown += 1;
    }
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

/// What runs when an interactive shell ends: `~/.azsh_logout` for a login
/// shell, then the history is saved.
pub fn on_exit(sh: &mut Shell, s: &Startup) {
    if s.login
        && s.interactive
        && let Some(p) = home_file(sh, b".azsh_logout")
    {
        let _ = source_if_exists(sh, &p);
    }
    save(sh);
}
