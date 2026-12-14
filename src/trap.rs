//! Signals and traps.
//!
//! A trapped signal is caught by a handler that only records it in an
//! atomic set (`PENDING`); the shell runs the trap's command between two
//! commands ([`Shell::run_pending_traps`]). The handler is installed
//! without `SA_RESTART`, so that the `wait` builtin, blocked in `wait4`,
//! is interrupted by a trapped signal and returns 128 plus its number.
//!
//! The shell also catches `SIGINT` when nothing traps it: Ctrl-C reaches
//! the shell and its foreground child alike, and the shell decides
//! between two commands whether it ends (a script, when the child died of
//! the signal too), or stops what it was running (an interactive shell).
//!
//! azsh is single-threaded: the handler runs on the shell's only thread.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::shell::{Exec, Flow, Shell, lossy};
use crate::sys::{self, sig};

/// Signals received and not handled yet: bit `n - 1` for signal `n`.
static PENDING: AtomicU64 = AtomicU64::new(0);

extern "C" fn on_signal(signal: i32) {
    if (1..=64).contains(&signal) {
        PENDING.fetch_or(1 << (signal - 1), Ordering::SeqCst);
    }
}

fn bit(signal: i32) -> u64 {
    1u64 << (signal - 1)
}

/// Whether `signal` was received and not handled yet.
pub fn is_pending(signal: i32) -> bool {
    PENDING.load(Ordering::SeqCst) & bit(signal) != 0
}

/// Takes `signal` out of the pending set; whether it was there.
pub fn take_pending(signal: i32) -> bool {
    PENDING.fetch_and(!bit(signal), Ordering::SeqCst) & bit(signal) != 0
}

/// Whether any signal was received and not handled yet.
pub fn any_pending() -> bool {
    PENDING.load(Ordering::SeqCst) != 0
}

/// Marks `signal` as received.
pub fn set_pending(signal: i32) {
    PENDING.fetch_or(bit(signal), Ordering::SeqCst);
}

/// Names of signals 1 to 31, without `SIG`.
const NAMES: [&str; 32] = [
    "", "HUP", "INT", "QUIT", "ILL", "TRAP", "ABRT", "BUS", "FPE", "KILL", "USR1", "SEGV", "USR2",
    "PIPE", "ALRM", "TERM", "STKFLT", "CHLD", "CONT", "STOP", "TSTP", "TTIN", "TTOU", "URG",
    "XCPU", "XFSZ", "VTALRM", "PROF", "WINCH", "IO", "PWR", "SYS",
];

/// The first real-time signal a program may use (`SIGRTMIN` with a C
/// library), and the last.
const RTMIN: i32 = 34;
const RTMAX: i32 = 64;

/// The name of signal `n` without `SIG` (`HUP`, `RTMIN+3`), `EXIT` for
/// 0, empty for 32 and 33 (which have none), or `None`.
pub fn signal_name(n: i32) -> Option<String> {
    match n {
        0 => Some("EXIT".into()),
        1..=31 => Some(NAMES[n as usize].to_string()),
        32 | 33 => Some(String::new()),
        RTMIN => Some("RTMIN".into()),
        RTMAX => Some("RTMAX".into()),
        35..=49 => Some(format!("RTMIN+{}", n - RTMIN)),
        50..=63 => Some(format!("RTMAX-{}", RTMAX - n)),
        _ => None,
    }
}

/// The signal named `s`: a number, or a name with or without `SIG`, in
/// any case (bash's `decode_signal`). Also `EXIT` (0) when `with_exit`.
pub fn parse_signal(s: &[u8], with_exit: bool) -> Option<i32> {
    let text = std::str::from_utf8(s).ok()?;
    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
        let n: i32 = text.parse().ok()?;
        return match n {
            0 if with_exit => Some(0),
            1..=64 => Some(n),
            _ => None,
        };
    }
    let up = text.to_ascii_uppercase();
    // `RTMIN+n` for any n that stays a signal.
    if let Some(off) = up
        .strip_prefix("SIGRTMIN+")
        .or_else(|| up.strip_prefix("RTMIN+"))
    {
        if off.is_empty() || !off.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let off: i32 = off.parse().ok()?;
        return (off <= RTMAX - RTMIN).then_some(RTMIN + off);
    }
    if up == "EXIT" {
        return with_exit.then_some(0);
    }
    let name = up.strip_prefix("SIG").unwrap_or(&up);
    (1..=RTMAX).find(|&n| signal_name(n).is_some_and(|m| !m.is_empty() && m == name))
}

/// What `strsignal` says of signal `n`, as glibc words it.
pub fn description(n: i32) -> String {
    let s = match n {
        1 => "Hangup",
        2 => "Interrupt",
        3 => "Quit",
        4 => "Illegal instruction",
        5 => "Trace/breakpoint trap",
        6 => "Aborted",
        7 => "Bus error",
        8 => "Floating point exception",
        9 => "Killed",
        10 => "User defined signal 1",
        11 => "Segmentation fault",
        12 => "User defined signal 2",
        13 => "Broken pipe",
        14 => "Alarm clock",
        15 => "Terminated",
        16 => "Stack fault",
        17 => "Child exited",
        18 => "Continued",
        19 => "Stopped (signal)",
        20 => "Stopped",
        21 => "Stopped (tty input)",
        22 => "Stopped (tty output)",
        23 => "Urgent I/O condition",
        24 => "CPU time limit exceeded",
        25 => "File size limit exceeded",
        26 => "Virtual timer expired",
        27 => "Profiling timer expired",
        28 => "Window changed",
        29 => "I/O possible",
        30 => "Power failure",
        31 => "Bad system call",
        _ if (RTMIN..=RTMAX).contains(&n) => return format!("Real-time signal {}", n - RTMIN),
        _ => return format!("Unknown signal {n}"),
    };
    s.to_string()
}

/// The `kill -l` / `trap -l` table.
pub fn signal_table() -> String {
    let mut out = String::new();
    let mut col = 0;
    for n in (1..=31).chain(RTMIN..=RTMAX) {
        out.push_str(&format!("{n:2}) SIG{}", signal_name(n).unwrap_or_default()));
        col += 1;
        if col % 5 == 0 {
            out.push('\n');
        } else {
            out.push('\t');
        }
    }
    if col % 5 != 0 {
        out.push('\n');
    }
    out
}

/// Signals that end the shell by default and that it catches while an
/// `EXIT` trap is set, to run it before dying of them (as bash does).
const FATAL: [i32; 9] = [1, 2, 3, 10, 12, 14, 15, 24, 26];

/// Signals that a handler cannot be installed for.
fn uncatchable(signal: i32) -> bool {
    matches!(signal, 9 | 19 | 32 | 33)
}

/// What the shell does with a signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Disposition {
    Default,
    Ignore,
    Catch,
}

/// The traps of a shell.
#[derive(Clone, Debug)]
pub struct Traps {
    /// The command of each signal's trap, `EXIT` at 0. An empty command
    /// ignores the signal.
    pub sig: Vec<Option<Vec<u8>>>,
    /// `ERR`
    pub err: Option<Vec<u8>>,
    /// `DEBUG`
    pub debug: Option<Vec<u8>>,
    /// `RETURN`
    pub ret: Option<Vec<u8>>,
    /// Signals that were ignored when the shell started: a
    /// non-interactive shell cannot trap them (POSIX).
    orig_ignored: u64,
    /// What each signal was last set to, to skip system calls.
    set: Vec<Disposition>,
    /// Above 0 while a trap runs.
    pub running: u32,
    /// The `DEBUG`, `ERR` and `RETURN` traps do not run while they run.
    pub in_debug: bool,
    /// See `in_debug`.
    pub in_err: bool,
    /// See `in_debug`.
    pub in_return: bool,
    /// `$?` when the running trap started: what `exit` and `return`
    /// without a number use in it (but in a `DEBUG` trap).
    pub saved_status: Option<i32>,
    /// Only a `return` from this frame can use the pre-trap status.
    return_depth: (u32, u32),
    /// While the `EXIT` trap runs: the status the shell exits with,
    /// which an error ending the shell (`${x?}`) leaves as it is.
    pub exiting: Option<i32>,
    /// In a subshell, the traps of the parent, which `trap` shows until
    /// one is set (so that `saved=$(trap)` works, as POSIX asks).
    pub inherited: Option<Box<Traps>>,
    /// Nesting of [`Shell::run_program`], to forget at the top level a
    /// Ctrl-C typed at the prompt.
    pub depth: u32,
}

impl Default for Traps {
    fn default() -> Self {
        Traps::new()
    }
}

impl Traps {
    /// No traps; reads which signals the process started with ignored.
    pub fn new() -> Traps {
        let mut orig_ignored = 0;
        for s in 1..=sig::NSIG {
            if !uncatchable(s) && sys::signal_ignored(s) {
                orig_ignored |= bit(s);
            }
        }
        Traps {
            sig: vec![None; 65],
            err: None,
            debug: None,
            ret: None,
            orig_ignored,
            set: vec![Disposition::Default; 65],
            running: 0,
            in_debug: false,
            in_err: false,
            in_return: false,
            saved_status: None,
            return_depth: (0, 0),
            exiting: None,
            inherited: None,
            depth: 0,
        }
    }

    /// Treats `signal` as ignored since the shell started (a background
    /// subshell without job control ignores Ctrl-C).
    pub fn ignore_from_start(&mut self, signal: i32) {
        self.orig_ignored |= bit(signal);
    }

    /// Whether `signal` was ignored when the shell started.
    pub fn was_ignored(&self, signal: i32) -> bool {
        self.orig_ignored & bit(signal) != 0
    }

    /// The trap command of `signal`, when one is set and not empty.
    pub fn command(&self, signal: i32) -> Option<&[u8]> {
        self.sig
            .get(signal as usize)?
            .as_deref()
            .filter(|c| !c.is_empty())
    }
}

/// What a trap runs for: decides its `$LINENO`, and what `exit` and
/// `return` without a number use in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrapKind {
    /// A signal.
    Signal,
    /// `EXIT`
    Exit,
    /// `ERR`
    Err,
    /// `DEBUG`
    Debug,
    /// `RETURN`
    Return,
}

/// A trap condition named in `trap`: a signal (or `EXIT`), or one of the
/// shell's own conditions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cond {
    Sig(i32),
    Err,
    Debug,
    Return,
}

fn parse_cond(s: &[u8]) -> Option<Cond> {
    let up = s.to_ascii_uppercase();
    match up.as_slice() {
        b"ERR" => Some(Cond::Err),
        b"DEBUG" => Some(Cond::Debug),
        b"RETURN" => Some(Cond::Return),
        _ => parse_signal(s, true).map(Cond::Sig),
    }
}

fn cond_name(c: Cond) -> String {
    match c {
        Cond::Sig(0) => "EXIT".into(),
        Cond::Sig(n) => match signal_name(n) {
            Some(name) if !name.is_empty() => format!("SIG{name}"),
            _ => n.to_string(),
        },
        Cond::Err => "ERR".into(),
        Cond::Debug => "DEBUG".into(),
        Cond::Return => "RETURN".into(),
    }
}

/// Quotes `v` in single quotes, as `trap -p` prints it.
fn single_quote(v: &[u8]) -> Vec<u8> {
    let mut out = vec![b'\''];
    for &c in v {
        if c == b'\'' {
            out.extend_from_slice(b"'\\''");
        } else {
            out.push(c);
        }
    }
    out.push(b'\'');
    out
}

impl Shell {
    /// The disposition `signal` should have now.
    fn wanted_disposition(&self, signal: i32) -> Disposition {
        let t = &self.traps;
        match &t.sig[signal as usize] {
            Some(c) if c.is_empty() => return Disposition::Ignore,
            Some(_) => return Disposition::Catch,
            None => {}
        }
        if t.was_ignored(signal) && !self.opts.interactive {
            return Disposition::Ignore;
        }
        let interactive = self.opts.interactive && !self.is_child;
        match signal {
            sig::SIGINT => Disposition::Catch,
            // An interactive shell hangs up its jobs before it goes.
            sig::SIGHUP if interactive => Disposition::Catch,
            sig::SIGQUIT | sig::SIGTERM if interactive => Disposition::Ignore,
            sig::SIGTSTP | sig::SIGTTIN | sig::SIGTTOU if self.job_control() => Disposition::Ignore,
            _ if t.was_ignored(signal) => Disposition::Ignore,
            s if FATAL.contains(&s) && t.sig[0].is_some() => Disposition::Catch,
            _ => Disposition::Default,
        }
    }

    /// Gives `signal` the disposition the shell's state asks for.
    pub fn sync_signal(&mut self, signal: i32) {
        if signal <= 0 || signal > sig::NSIG || uncatchable(signal) {
            return;
        }
        let want = self.wanted_disposition(signal);
        if self.traps.set[signal as usize] == want {
            return;
        }
        let ok = match want {
            Disposition::Default => oscall::process::unix::default_signal(signal).is_ok(),
            Disposition::Ignore => oscall::process::unix::ignore_signal(signal).is_ok(),
            Disposition::Catch => sys::catch_signal(signal, on_signal).is_ok(),
        };
        if ok {
            self.traps.set[signal as usize] = want;
        }
    }

    /// Gives every signal the disposition the shell's state asks for; to
    /// call when the shell becomes interactive, or job control changes.
    pub fn sync_signals(&mut self) {
        for s in [
            sig::SIGINT,
            sig::SIGQUIT,
            sig::SIGTERM,
            sig::SIGTSTP,
            sig::SIGTTIN,
            sig::SIGTTOU,
            sig::SIGHUP,
        ] {
            self.sync_signal(s);
        }
    }

    /// In a freshly forked subshell: traps are reset, except those that
    /// ignore their signal (and `ERR` with `set -E`, `DEBUG` and `RETURN`
    /// with `set -T`); what the interactive shell ignored for itself gets
    /// its default action back.
    pub fn reset_traps_in_child(&mut self) {
        let mut parent = self.traps.clone();
        parent.inherited = None;
        self.traps.inherited = Some(Box::new(parent));
        self.traps.exiting = None;
        for t in &mut self.traps.sig {
            if t.as_ref().is_some_and(|c| !c.is_empty()) {
                *t = None;
            }
        }
        // `set -E` and `set -T`: subshells keep these.
        if !self.opts.errtrace {
            self.traps.err = None;
        }
        if !self.opts.functrace {
            self.traps.debug = None;
            self.traps.ret = None;
        }
        self.traps.depth = 0;
        PENDING.store(0, Ordering::SeqCst);
        for s in 1..=sig::NSIG {
            if self.traps.set[s as usize] != Disposition::Default {
                self.sync_signal(s);
            }
        }
    }

    /// Before `exec`: every signal the shell catches or ignores for itself
    /// goes back to what a program should start with. Signals ignored by
    /// a trap, or since the shell started, stay ignored.
    pub fn reset_signals_for_exec(&mut self) {
        for s in 1..=sig::NSIG {
            let keep_ignored = self.traps.sig[s as usize]
                .as_ref()
                .is_some_and(|c| c.is_empty())
                || self.traps.was_ignored(s);
            if self.traps.set[s as usize] != Disposition::Default && !keep_ignored {
                sys::default_signal(s);
                self.traps.set[s as usize] = Disposition::Default;
            }
        }
    }

    /// Runs `cmd` as a trap of `kind`: `$?` and `$LINENO` are kept around
    /// it. Returns the trap's own status, or the flow that leaves the
    /// shell (`exit`) or the function or sourced file (`return`) it runs
    /// in.
    pub fn run_trap(&mut self, cmd: &[u8], kind: TrapKind) -> Result<i32, Flow> {
        // BASH_TRAPSIG is an ordinary, temporarily bound variable. This
        // also makes it visible inside command substitutions in the trap.
        let signal = match kind {
            TrapKind::Signal => return self.run_trap_action(cmd, kind),
            TrapKind::Exit => 0,
            TrapKind::Debug => sig::NSIG + 1,
            TrapKind::Err => sig::NSIG + 2,
            TrapKind::Return => sig::NSIG + 3,
        };
        self.run_numbered_trap(cmd, kind, signal)
    }

    pub(crate) fn run_numbered_trap(
        &mut self,
        cmd: &[u8],
        kind: TrapKind,
        signal: i32,
    ) -> Result<i32, Flow> {
        let old_signal = self.vars.var(b"BASH_TRAPSIG").cloned();
        if self.vars.set(b"BASH_TRAPSIG", signal.to_string()).is_err() {
            self.error("BASH_TRAPSIG: readonly variable");
        }
        let result = self.run_trap_action(cmd, kind);
        if let Some(var) = old_signal {
            *self.vars.entry(b"BASH_TRAPSIG") = var;
        } else {
            let _ = self.vars.unset_raw(b"BASH_TRAPSIG");
        }
        result
    }

    fn run_trap_action(&mut self, cmd: &[u8], kind: TrapKind) -> Result<i32, Flow> {
        let saved = self.status;
        let line = self.specials.lineno;
        let old_saved = self.traps.saved_status;
        self.traps.saved_status = (kind != TrapKind::Debug).then_some(saved);
        let old_depth = self.traps.return_depth;
        self.traps.return_depth = (self.func_depth, self.source_depth);
        let flag = match kind {
            TrapKind::Debug => Some(&mut self.traps.in_debug),
            TrapKind::Err => Some(&mut self.traps.in_err),
            TrapKind::Return => Some(&mut self.traps.in_return),
            _ => None,
        };
        let old_flag = flag.map(|f| std::mem::replace(f, true));
        self.traps.running += 1;
        let trace = usize::from(kind != TrapKind::Exit);
        self.trace_level += trace;
        // `ERR`, `DEBUG` and `RETURN` traps see the line of the command;
        // the others start at line 1.
        let r = match kind {
            TrapKind::Err | TrapKind::Debug | TrapKind::Return => {
                self.run_source_at(cmd, line.max(1))
            }
            _ => self.run_source(cmd),
        };
        self.trace_level -= trace;
        self.traps.running -= 1;
        if let Some(old) = old_flag {
            match kind {
                TrapKind::Debug => self.traps.in_debug = old,
                TrapKind::Err => self.traps.in_err = old,
                _ => self.traps.in_return = old,
            }
        }
        self.traps.saved_status = old_saved;
        self.traps.return_depth = old_depth;
        self.specials.lineno = line;
        let st = match r {
            Err(Flow::Exit(n)) => return Err(Flow::Exit(n)),
            Err(Flow::Return(n)) if self.func_depth > 0 || self.source_depth > 0 => {
                return Err(Flow::Return(n));
            }
            // An error that abandons the whole command line.
            Err(Flow::Discard(true)) => return Err(Flow::Discard(true)),
            Ok(st) | Err(Flow::Error(st)) => st,
            Err(Flow::Discard(false)) => 1,
            Err(_) => self.status,
        };
        self.status = saved;
        Ok(st)
    }

    /// The status `exit` uses without a number: `$?` before
    /// the running trap (but a `DEBUG` trap), or `$?`.
    pub fn default_exit_status(&self) -> i32 {
        self.traps.saved_status.unwrap_or(self.status)
    }

    /// A function called by a trap returns its own last command's
    /// status. Only a bare `return` in the action unwinds the interrupted
    /// frame with the saved status (POSIX interpretation 1602).
    pub(crate) fn default_return_status(&self) -> i32 {
        if self.traps.in_return || self.traps.return_depth != (self.func_depth, self.source_depth) {
            self.status
        } else {
            self.default_exit_status()
        }
    }

    /// Runs the traps of the signals received since the last call; ends
    /// the shell for a `SIGINT` nothing traps (in a script), or stops what
    /// an interactive shell runs. Called between commands.
    pub fn run_pending_traps(&mut self) -> Result<(), Flow> {
        // A `SIGCHLD` trap runs once per child reaped, as in bash (the
        // signal may also have been taken by a wait, or merged).
        let chld = self.traps.command(sig::SIGCHLD).is_some()
            && sys::CHILDREN_REAPED.load(Ordering::Relaxed) > 0;
        if chld {
            PENDING.fetch_or(bit(sig::SIGCHLD), Ordering::SeqCst);
        }
        if PENDING.load(Ordering::Relaxed) == 0 {
            return Ok(());
        }
        let bits = PENDING.swap(0, Ordering::SeqCst);
        for s in 1..=sig::NSIG {
            if bits & bit(s) == 0 {
                continue;
            }
            if s == sig::SIGCHLD
                && let Some(cmd) = self.traps.command(s).map(<[u8]>::to_vec)
            {
                // Every child that ended is reaped now, as bash does.
                self.update_jobs();
                while let Ok(Some((pid, st))) = sys::wait(-1, true) {
                    self.record_status(pid, st);
                }
                let n = sys::CHILDREN_REAPED.swap(0, Ordering::Relaxed).max(1);
                for _ in 0..n {
                    if let Err(f) = self.run_numbered_trap(&cmd, TrapKind::Signal, s) {
                        let later = bits & !(bit(s) | (bit(s) - 1));
                        PENDING.fetch_or(later, Ordering::SeqCst);
                        return Err(f);
                    }
                }
                continue;
            }
            // Signals after this one are still to handle if this one
            // changes the flow.
            let later = bits & !(bit(s) | (bit(s) - 1));
            if let Some(cmd) = self.traps.command(s).map(<[u8]>::to_vec) {
                if let Err(f) = self.run_numbered_trap(&cmd, TrapKind::Signal, s) {
                    PENDING.fetch_or(later, Ordering::SeqCst);
                    return Err(f);
                }
            } else if self.traps.sig[s as usize].is_none()
                && (s == sig::SIGINT || FATAL.contains(&s))
            {
                if s == sig::SIGINT && self.opts.interactive && !self.is_child {
                    let _ = sys::write_all(2, b"\n");
                    self.status = 130;
                    PENDING.fetch_or(later, Ordering::SeqCst);
                    return Err(Flow::Error(130));
                }
                self.die_of_signal(s);
            }
        }
        Ok(())
    }

    /// Ends the shell as if `signal` had killed it: the `EXIT` trap runs,
    /// then the signal's default action.
    pub fn die_of_signal(&mut self, signal: i32) -> ! {
        if signal == sig::SIGHUP {
            self.hangup_all_jobs();
        }
        // No `~/.azsh_logout` for a shell killed.
        self.edit.login = false;
        self.finish(128 + signal);
        sys::default_signal(signal);
        let _ = sys::kill(sys::getpid() as i32, signal);
        sys::exit(128 + signal)
    }

    /// Runs the `ERR` trap after a command failed, when it is set (and
    /// not running already).
    pub fn run_err_trap(&mut self) -> Result<(), Flow> {
        if self.traps.in_err {
            return Ok(());
        }
        if let Some(cmd) = self.traps.err.clone() {
            self.run_trap(&cmd, TrapKind::Err)?;
        }
        Ok(())
    }

    /// Sets `$BASH_COMMAND`, the command about to run; not from inside a
    /// trap, where it stays the command the trap interrupted.
    pub fn set_bash_command(&mut self, text: &str) {
        self.set_bash_command_with(|b| b.push_str(text));
    }

    /// [`Shell::set_bash_command`], with the text written by `write` into
    /// the (cleared) buffer.
    pub fn set_bash_command_with(&mut self, write: impl FnOnce(&mut String)) {
        if self.traps.running == 0 {
            self.bash_command.clear();
            write(&mut self.bash_command);
        }
    }

    /// Runs the `DEBUG` trap before a command, when it is set. Returns
    /// whether the command runs: with `shopt -s extdebug`, a trap that
    /// fails skips it, and one that returns 2 in a function or sourced
    /// file returns from it.
    pub fn run_debug_trap(&mut self) -> Result<bool, Flow> {
        if self.traps.in_debug {
            return Ok(true);
        }
        let Some(cmd) = self.traps.debug.clone() else {
            return Ok(true);
        };
        let st = self.run_trap(&cmd, TrapKind::Debug)?;
        if self.shopt.extdebug && st != 0 {
            if st == 2 && (self.func_depth > 0 || self.source_depth > 0) {
                return Err(Flow::Return(2));
            }
            return Ok(false);
        }
        Ok(true)
    }

    /// Sets `$BASH_COMMAND` (written by `text`) and runs the `DEBUG` trap,
    /// if set. Returns whether the command runs (see
    /// [`Shell::run_debug_trap`]).
    pub fn before_command(&mut self, text: impl FnOnce(&mut String)) -> Result<bool, Flow> {
        self.set_bash_command_with(text);
        if self.traps.debug.is_none() {
            return Ok(true);
        }
        self.run_debug_trap()
    }

    /// Runs the `RETURN` trap after a function or a sourced file.
    pub fn run_return_trap(&mut self) -> Result<(), Flow> {
        // Not for a function the `DEBUG` trap calls either (bash).
        if self.traps.in_return || self.traps.in_debug {
            return Ok(());
        }
        if let Some(cmd) = self.traps.ret.clone() {
            self.run_trap(&cmd, TrapKind::Return)?;
        }
        Ok(())
    }

    /// Takes away the `DEBUG`, `RETURN` and `ERR` traps that a function
    /// does not inherit (without `set -T` / `set -E`). Returns them, for
    /// [`Shell::restore_function_traps`].
    pub fn enter_function_traps(&mut self) -> [Option<Vec<u8>>; 3] {
        let mut saved = [None, None, None];
        let traced = self
            .specials
            .frames
            .last()
            .and_then(|frame| self.specials.func_attrs.get(&frame.func))
            .is_some_and(|attrs| attrs.trace);
        if !self.opts.functrace && !traced {
            saved[0] = self.traps.debug.take();
            saved[1] = self.traps.ret.take();
        }
        if !self.opts.errtrace {
            saved[2] = self.traps.err.take();
        }
        saved
    }

    /// Puts back what [`Shell::enter_function_traps`] took, unless the
    /// function set a trap of its own.
    pub fn restore_function_traps(&mut self, saved: [Option<Vec<u8>>; 3]) {
        let [debug, ret, err] = saved;
        if debug.is_some() && self.traps.debug.is_none() {
            self.traps.debug = debug;
        }
        if ret.is_some() && self.traps.ret.is_none() {
            self.traps.ret = ret;
        }
        if err.is_some() && self.traps.err.is_none() {
            self.traps.err = err;
        }
    }

    /// Runs the `EXIT` trap, once.
    pub fn run_exit_trap(&mut self) -> Result<(), Flow> {
        if let Some(cmd) = self.traps.sig[0].take() {
            let old = self.traps.exiting.replace(self.status);
            let r = self.run_trap(&cmd, TrapKind::Exit);
            self.traps.exiting = old;
            r?;
        }
        Ok(())
    }

    fn set_trap(&mut self, c: Cond, action: Option<Vec<u8>>) {
        self.traps.inherited = None;
        match c {
            Cond::Err => self.traps.err = action,
            Cond::Debug => self.traps.debug = action,
            Cond::Return => self.traps.ret = action,
            Cond::Sig(s) => {
                if s == sig::SIGCHLD {
                    // Children reaped before are not for this trap.
                    sys::CHILDREN_REAPED.store(0, Ordering::Relaxed);
                }
                // A script cannot trap a signal ignored when it started.
                if s != 0 && self.traps.was_ignored(s) && !self.opts.interactive {
                    return;
                }
                self.traps.sig[s as usize] = action;
                if s == 0 {
                    for f in FATAL {
                        self.sync_signal(f);
                    }
                } else {
                    self.sync_signal(s);
                }
            }
        }
    }

    fn trap_value(&self, c: Cond) -> Option<&Vec<u8>> {
        let t = self.traps.inherited.as_deref().unwrap_or(&self.traps);
        match c {
            Cond::Err => t.err.as_ref(),
            Cond::Debug => t.debug.as_ref(),
            Cond::Return => t.ret.as_ref(),
            Cond::Sig(s) => t.sig[s as usize].as_ref(),
        }
    }

    /// `trap -- 'action' SIGNAL`; with `defaults`, `trap -- - SIGNAL` for
    /// one left alone. POSIX mode names signals without `SIG`.
    fn print_trap(&self, c: Cond, defaults: bool, out: &mut Vec<u8>) {
        let v = self.trap_value(c);
        if v.is_none() && !defaults {
            return;
        }
        out.extend_from_slice(b"trap -- ");
        match v {
            Some(v) => out.extend_from_slice(&single_quote(v)),
            None => out.push(b'-'),
        }
        out.push(b' ');
        let name = cond_name(c);
        let name = match name.strip_prefix("SIG") {
            Some(short) if self.opts.posix => short,
            _ => &name,
        };
        out.extend_from_slice(name.as_bytes());
        out.push(b'\n');
    }

    fn all_conds() -> impl Iterator<Item = Cond> {
        (0..=sig::NSIG)
            .map(Cond::Sig)
            .chain([Cond::Debug, Cond::Err, Cond::Return])
    }
}

/// The `trap` builtin.
pub fn trap(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    const USAGE: &str = "trap: usage: trap [-Plp] [[action] signal_spec ...]";
    let mut i = 1;
    let (mut print, mut print_action, mut list) = (false, false, false);
    // Options as `getopt` takes them: `-lp` is `-l -p`.
    while let Some(arg) = a.get(i) {
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' {
            break;
        }
        for &c in &arg[1..] {
            match c {
                b'p' => print = true,
                b'P' => print_action = true,
                b'l' => list = true,
                c => {
                    sh.error(format!("trap: -{}: invalid option", c as char));
                    crate::builtins::usage(USAGE);
                    return Ok(2);
                }
            }
        }
        i += 1;
    }
    let args = &a[i..];
    if print && print_action {
        sh.error("trap: cannot specify both -p and -P");
        return Ok(2);
    }
    if print_action && args.is_empty() {
        sh.error("trap: -P requires at least one signal name");
        return Ok(2);
    }
    if list {
        return Ok(crate::builtins_jobs::out(signal_table().as_bytes()));
    }
    let posix = sh.opts.posix;
    if print_action {
        // `-P`: the actions alone.
        let mut out = Vec::new();
        let mut status = 0;
        for s in args {
            match parse_cond(s) {
                Some(c) => {
                    if let Some(v) = sh.trap_value(c) {
                        out.extend_from_slice(v);
                        out.push(b'\n');
                    }
                }
                None => {
                    sh.error(format!("trap: {}: invalid signal specification", lossy(s)));
                    status = 1;
                }
            }
        }
        crate::builtins_jobs::out(&out);
        return Ok(status);
    }
    if args.is_empty() || print {
        // In POSIX mode, `-p` shows the signals left alone too (`-`).
        let defaults = print && posix;
        let mut out = Vec::new();
        let mut status = 0;
        if args.is_empty() {
            for c in Shell::all_conds() {
                sh.print_trap(c, defaults, &mut out);
            }
        } else {
            for s in args {
                match parse_cond(s) {
                    Some(c) => sh.print_trap(c, defaults, &mut out),
                    None => {
                        sh.error(format!("trap: {}: invalid signal specification", lossy(s)));
                        status = 1;
                    }
                }
            }
        }
        crate::builtins_jobs::out(&out);
        return Ok(status);
    }
    // As bash decides: a first operand that is a signal number resets;
    // so does a lone signal (but in POSIX mode); else it is the action,
    // and signals must follow.
    let first = &args[0];
    let numbered = first.iter().all(u8::is_ascii_digit) && parse_cond(first).is_some();
    let (action, conds): (Option<Vec<u8>>, &[Vec<u8>]) = if numbered
        || (!posix && first != b"-" && args.len() == 1 && parse_cond(first).is_some())
    {
        (None, args)
    } else if args.len() == 1 {
        crate::builtins::usage(USAGE);
        return Ok(2);
    } else if first == b"-" {
        (None, &args[1..])
    } else {
        (Some(first.clone()), &args[1..])
    };
    let mut status = 0;
    for s in conds {
        match parse_cond(s) {
            Some(c) => sh.set_trap(c, action.clone()),
            None => {
                sh.error(format!("trap: {}: invalid signal specification", lossy(s)));
                status = 1;
            }
        }
    }
    Ok(status)
}
