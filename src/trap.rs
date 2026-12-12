//! Signals and traps.
//!
//! A trapped signal is caught by a handler that only records it in an
//! atomic set ([`PENDING`]); the shell runs the trap's command between two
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

/// The name of signal `n` without `SIG` (`HUP`, `RTMIN+3`), or `None`.
pub fn signal_name(n: i32) -> Option<String> {
    match n {
        1..=31 => Some(NAMES[n as usize].to_string()),
        RTMIN => Some("RTMIN".into()),
        RTMAX => Some("RTMAX".into()),
        35..=49 => Some(format!("RTMIN+{}", n - RTMIN)),
        50..=63 => Some(format!("RTMAX-{}", RTMAX - n)),
        _ => None,
    }
}

/// The signal named `s`: a number, or a name with or without `SIG`, in
/// any case. Also `EXIT` (0) when `with_exit`.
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
    let name = up.strip_prefix("SIG").unwrap_or(&up);
    if name == "EXIT" && with_exit {
        return Some(0);
    }
    if name == "IOT" {
        return Some(6);
    }
    if name == "POLL" {
        return Some(29);
    }
    if let Some(i) = NAMES.iter().skip(1).position(|&n| n == name) {
        return Some(i as i32 + 1);
    }
    let rt = |base: i32, rest: &str, sign: i32| -> Option<i32> {
        if rest.is_empty() {
            return Some(base);
        }
        let off: i32 = rest
            .strip_prefix(if sign > 0 { '+' } else { '-' })?
            .parse()
            .ok()?;
        let n = base + sign * off;
        (RTMIN..=RTMAX).contains(&n).then_some(n)
    };
    if let Some(rest) = name.strip_prefix("RTMIN") {
        return rt(RTMIN, rest, 1);
    }
    if let Some(rest) = name.strip_prefix("RTMAX") {
        return rt(RTMAX, rest, -1);
    }
    None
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
        Cond::Sig(n) => format!("SIG{}", signal_name(n).unwrap_or_default()),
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
    /// ignore their signal; what the interactive shell ignored for itself
    /// gets its default action back.
    pub fn reset_traps_in_child(&mut self) {
        let mut parent = self.traps.clone();
        parent.inherited = None;
        self.traps.inherited = Some(Box::new(parent));
        for t in &mut self.traps.sig {
            if t.as_ref().is_some_and(|c| !c.is_empty()) {
                *t = None;
            }
        }
        self.traps.err = None;
        self.traps.debug = None;
        self.traps.ret = None;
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

    /// Runs `cmd` as a trap: `$?` is kept around it. Returns the flow that
    /// ends the shell (`exit` in the trap), if any.
    pub fn run_trap(&mut self, cmd: &[u8]) -> Result<(), Flow> {
        let saved = self.status;
        self.traps.running += 1;
        let r = self.run_source(cmd);
        self.traps.running -= 1;
        match r {
            Err(Flow::Exit(n)) => Err(Flow::Exit(n)),
            _ => {
                self.status = saved;
                Ok(())
            }
        }
    }

    /// Runs the traps of the signals received since the last call; ends
    /// the shell for a `SIGINT` nothing traps (in a script), or stops what
    /// an interactive shell runs. Called between commands.
    pub fn run_pending_traps(&mut self) -> Result<(), Flow> {
        if PENDING.load(Ordering::Relaxed) == 0 {
            return Ok(());
        }
        let bits = PENDING.swap(0, Ordering::SeqCst);
        for s in 1..=sig::NSIG {
            if bits & bit(s) == 0 {
                continue;
            }
            // Signals after this one are still to handle if this one
            // changes the flow.
            let later = bits & !(bit(s) | (bit(s) - 1));
            if let Some(cmd) = self.traps.command(s).map(<[u8]>::to_vec) {
                if let Err(f) = self.run_trap(&cmd) {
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
        self.finish(128 + signal);
        sys::default_signal(signal);
        let _ = sys::kill(sys::getpid() as i32, signal);
        sys::exit(128 + signal)
    }

    /// Runs the `ERR` trap after a command failed, when it is set.
    pub fn run_err_trap(&mut self) -> Result<(), Flow> {
        if self.traps.running > 0 {
            return Ok(());
        }
        if let Some(cmd) = self.traps.err.clone() {
            self.run_trap(&cmd)?;
        }
        Ok(())
    }

    /// Runs the `DEBUG` trap before a command, when it is set. `text` is
    /// the command, for `$BASH_COMMAND`.
    pub fn run_debug_trap(&mut self, text: impl FnOnce() -> Vec<u8>) -> Result<(), Flow> {
        if self.traps.running > 0 {
            return Ok(());
        }
        if let Some(cmd) = self.traps.debug.clone() {
            let _ = self.vars.set(b"BASH_COMMAND", text());
            self.run_trap(&cmd)?;
        }
        Ok(())
    }

    /// Runs the `RETURN` trap after a function or a sourced file.
    pub fn run_return_trap(&mut self) -> Result<(), Flow> {
        if self.traps.running > 0 {
            return Ok(());
        }
        if let Some(cmd) = self.traps.ret.clone() {
            self.run_trap(&cmd)?;
        }
        Ok(())
    }

    /// Takes away the `DEBUG`, `RETURN` and `ERR` traps that a function
    /// does not inherit (without `set -T` / `set -E`). Returns them, for
    /// [`Shell::restore_function_traps`].
    pub fn enter_function_traps(&mut self) -> [Option<Vec<u8>>; 3] {
        let mut saved = [None, None, None];
        if !self.opts.functrace {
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
            let saved = self.status;
            let r = self.run_source(&cmd);
            if let Err(Flow::Exit(n)) = r {
                return Err(Flow::Exit(n));
            }
            self.status = saved;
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

    fn print_trap(&self, c: Cond, out: &mut Vec<u8>) {
        if let Some(v) = self.trap_value(c) {
            out.extend_from_slice(b"trap -- ");
            out.extend_from_slice(&single_quote(v));
            out.push(b' ');
            out.extend_from_slice(cond_name(c).as_bytes());
            out.push(b'\n');
        }
    }

    fn all_conds() -> impl Iterator<Item = Cond> {
        (0..=sig::NSIG)
            .map(Cond::Sig)
            .chain([Cond::Debug, Cond::Err, Cond::Return])
    }
}

/// The `trap` builtin.
pub fn trap(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut i = 1;
    let mut print = false;
    let mut list = false;
    while let Some(arg) = a.get(i) {
        match arg.as_slice() {
            b"--" => {
                i += 1;
                break;
            }
            b"-p" => print = true,
            b"-l" => list = true,
            b"-lp" | b"-pl" => {
                list = true;
                print = true;
            }
            b"-" => break,
            s if s.len() > 1 && s[0] == b'-' && !s[1].is_ascii_digit() => {
                sh.error(format!("trap: {}: invalid option", lossy(s)));
                sh.error("trap: usage: trap [-lp] [[action] signal_spec ...]");
                return Ok(2);
            }
            _ => break,
        }
        i += 1;
    }
    let args = &a[i..];
    if list {
        return Ok(crate::builtins_jobs::out(signal_table().as_bytes()));
    }
    if args.is_empty() || print {
        let mut out = Vec::new();
        let mut status = 0;
        if args.is_empty() {
            for c in Shell::all_conds() {
                sh.print_trap(c, &mut out);
            }
        } else {
            for s in args {
                match parse_cond(s) {
                    Some(c) => sh.print_trap(c, &mut out),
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
    // `trap SIG...` with a first operand that is a signal number resets;
    // `trap - SIG...` too.
    let (action, conds): (Option<Vec<u8>>, &[Vec<u8>]) = if args.len() == 1 {
        (None, args)
    } else if args[0] == b"-" {
        (None, &args[1..])
    } else if args[0].iter().all(u8::is_ascii_digit) && !args[0].is_empty() {
        (None, args)
    } else {
        (Some(args[0].clone()), &args[1..])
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
