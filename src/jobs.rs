//! Jobs: the processes the shell started and has not forgotten, job
//! control (process groups and the terminal), and the wait for
//! foreground commands.
//!
//! Every background command (`&`) is a job, with or without job control.
//! A foreground pipeline becomes one only when it is stopped (Ctrl-Z).
//!
//! The shell waits for the processes it knows by their pid (`wait4(pid)`),
//! not for any child: a child the rest of the shell waits for itself (a
//! command substitution, a process substitution) is never taken from it.

use crate::shell::{Shell, lossy};
use crate::sys::{self, WaitStatus, sig};

/// The state of one process of a job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcState {
    /// Running.
    Running,
    /// Stopped by this signal.
    Stopped(i32),
    /// Ended.
    Done(WaitStatus),
}

/// A process of a job.
#[derive(Clone, Debug)]
pub struct Proc {
    /// Its pid.
    pub pid: u32,
    /// Its state.
    pub state: ProcState,
    /// Its command, for `jobs -l`.
    pub text: String,
}

/// A job: a pipeline, or a list run in the background.
#[derive(Clone, Debug)]
pub struct Job {
    /// Its number, `%n`.
    pub id: usize,
    /// Its process group, 0 without job control.
    pub pgid: u32,
    /// Its processes, in pipeline order.
    pub procs: Vec<Proc>,
    /// Started with `&`.
    pub background: bool,
    /// Its state changed since it was last reported.
    pub changed: bool,
    /// `disown -h`: not sent `SIGHUP` when the shell exits.
    pub nohup: bool,
    /// The terminal settings it had when it stopped.
    pub tmodes: Option<sys::Termios>,
    /// `set -o pipefail` when it started.
    pub pipefail: bool,
}

/// What a job is doing, overall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobState {
    /// At least one process runs.
    Running,
    /// No process runs, some are stopped.
    Stopped(i32),
    /// Every process has ended.
    Done,
}

impl Job {
    /// A job of `procs`, not yet numbered.
    pub fn new(pgid: u32, procs: Vec<Proc>, background: bool, pipefail: bool) -> Job {
        Job {
            id: 0,
            pgid,
            procs,
            background,
            changed: false,
            nohup: false,
            tmodes: None,
            pipefail,
        }
    }

    /// The overall state.
    pub fn state(&self) -> JobState {
        let mut stopped = None;
        for p in &self.procs {
            match p.state {
                ProcState::Running => return JobState::Running,
                ProcState::Stopped(s) => stopped = Some(s),
                ProcState::Done(_) => {}
            }
        }
        match stopped {
            Some(s) => JobState::Stopped(s),
            None => JobState::Done,
        }
    }

    /// The statuses of its processes (`$PIPESTATUS`).
    pub fn statuses(&self) -> Vec<i32> {
        self.procs
            .iter()
            .map(|p| match p.state {
                ProcState::Done(st) => st.code(),
                ProcState::Stopped(s) => 128 + s,
                ProcState::Running => 0,
            })
            .collect()
    }

    /// Its status: the last process's, or with pipefail the last that
    /// failed.
    pub fn status(&self) -> i32 {
        if let JobState::Stopped(s) = self.state() {
            return 128 + s;
        }
        let st = self.statuses();
        let last = st.last().copied().unwrap_or(0);
        if self.pipefail {
            st.iter().rev().find(|&&s| s != 0).copied().unwrap_or(0)
        } else {
            last
        }
    }

    /// The status of the last process, as `jobs` reports it.
    fn last_wait_status(&self) -> Option<WaitStatus> {
        match self.procs.last()?.state {
            ProcState::Done(st) => Some(st),
            _ => None,
        }
    }

    /// The command of the whole job.
    pub fn text(&self) -> String {
        let parts: Vec<&str> = self.procs.iter().map(|p| p.text.as_str()).collect();
        parts.join(" | ")
    }

    /// Whether `pid` is one of its processes.
    pub fn has_pid(&self, pid: u32) -> bool {
        self.procs.iter().any(|p| p.pid == pid)
    }

    /// The pid `jobs -p` shows: the group leader, or the first process.
    pub fn leader(&self) -> u32 {
        if self.pgid != 0 {
            self.pgid
        } else {
            self.procs.first().map_or(0, |p| p.pid)
        }
    }

    /// Records a change of state of `pid`.
    fn update(&mut self, pid: u32, st: WaitStatus) -> bool {
        for p in &mut self.procs {
            if p.pid == pid {
                p.state = match st {
                    WaitStatus::Stopped(s) => ProcState::Stopped(s),
                    WaitStatus::Continued => ProcState::Running,
                    other => ProcState::Done(other),
                };
                self.changed = true;
                return true;
            }
        }
        false
    }

    /// Sends `signal` to the job: to its group, or to each process.
    pub fn signal(&self, signal: i32) -> sys::Result<()> {
        if self.pgid != 0 {
            return sys::kill_group(self.pgid, signal);
        }
        let mut r = Ok(());
        for p in &self.procs {
            if !matches!(p.state, ProcState::Done(_)) {
                r = r.and(sys::kill(p.pid as i32, signal));
            }
        }
        r
    }
}

/// The job table.
#[derive(Clone, Debug, Default)]
pub struct JobTable {
    /// The jobs, by increasing number.
    pub jobs: Vec<Job>,
    /// The current job (`%+`), by number; 0 for none.
    pub current: usize,
    /// The previous job (`%-`); 0 for none.
    pub previous: usize,
    /// Statuses of background processes reaped and forgotten, for
    /// `wait PID` (bash keeps the last `CHILD_MAX`).
    pub saved: Vec<(u32, i32)>,
}

/// How many statuses of forgotten background processes are kept.
const SAVED_MAX: usize = 1024;

impl JobTable {
    /// Whether there is no job.
    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }

    /// Adds `job`, makes it current and returns its number.
    /// A job that already has a number (`fg` of a job that stops again)
    /// keeps it when it is free.
    pub fn add(&mut self, mut job: Job) -> usize {
        let id = if job.id != 0 && self.get(job.id).is_none() {
            job.id
        } else {
            self.jobs.last().map_or(1, |j| j.id + 1)
        };
        job.id = id;
        let pos = self
            .jobs
            .iter()
            .position(|j| j.id > id)
            .unwrap_or(self.jobs.len());
        self.jobs.insert(pos, job);
        self.make_current(id);
        id
    }

    /// The job numbered `id`.
    pub fn get(&self, id: usize) -> Option<&Job> {
        self.jobs.iter().find(|j| j.id == id)
    }

    /// The job numbered `id`.
    pub fn get_mut(&mut self, id: usize) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|j| j.id == id)
    }

    /// The number of the job with `pid`.
    pub fn find_pid(&self, pid: u32) -> Option<usize> {
        self.jobs.iter().find(|j| j.has_pid(pid)).map(|j| j.id)
    }

    /// Makes `id` the current job.
    pub fn make_current(&mut self, id: usize) {
        if self.current != id {
            self.previous = self.current;
            self.current = id;
        }
        if self.previous == self.current {
            self.previous = 0;
        }
        self.fix_previous();
    }

    fn fix_previous(&mut self) {
        if self.previous == 0 || self.get(self.previous).is_none() {
            // The most recent other job, a stopped one first.
            let cur = self.current;
            let pick = |want_stopped: bool| {
                self.jobs
                    .iter()
                    .rev()
                    .filter(|j| j.id != cur)
                    .find(|j| !want_stopped || matches!(j.state(), JobState::Stopped(_)))
                    .map(|j| j.id)
            };
            self.previous = pick(true).or_else(|| pick(false)).unwrap_or(0);
        }
    }

    /// Takes the job `id` out of the table, keeping the status of its
    /// last process for `wait PID`.
    pub fn remove(&mut self, id: usize) -> Option<Job> {
        let pos = self.jobs.iter().position(|j| j.id == id)?;
        let job = self.jobs.remove(pos);
        if job.state() == JobState::Done
            && let Some(p) = job.procs.last()
        {
            self.saved.push((p.pid, job.status()));
            if self.saved.len() > SAVED_MAX {
                self.saved.remove(0);
            }
        }
        if self.current == id {
            self.current = self.previous;
            self.previous = 0;
            if self.current == 0 || self.get(self.current).is_none() {
                self.current = self.jobs.last().map_or(0, |j| j.id);
            }
        }
        if self.previous == id {
            self.previous = 0;
        }
        self.fix_previous();
        Some(job)
    }

    /// `+`, `-` or a space: how `jobs` marks job `id`.
    pub fn mark(&self, id: usize) -> char {
        if id == self.current {
            '+'
        } else if id == self.previous {
            '-'
        } else {
            ' '
        }
    }

    /// Records a change of state reported by `wait4`. Returns whether the
    /// pid belonged to a job.
    pub fn update(&mut self, pid: u32, st: WaitStatus) -> bool {
        for j in &mut self.jobs {
            if j.update(pid, st) {
                return true;
            }
        }
        false
    }
}

/// The text `jobs` shows for a state.
pub fn state_text(job: &Job) -> String {
    match job.state() {
        JobState::Running => "Running".into(),
        JobState::Stopped(s) => crate::trap::description(s),
        JobState::Done => match job.last_wait_status() {
            Some(WaitStatus::Exited(0)) | None => "Done".into(),
            Some(WaitStatus::Exited(n)) => format!("Exit {n}"),
            Some(WaitStatus::Signaled(s)) => crate::trap::description(s),
            Some(WaitStatus::Dumped(s)) => {
                format!("{} (core dumped)", crate::trap::description(s))
            }
            Some(_) => "Done".into(),
        },
    }
}

/// Width of the state column of `jobs`.
const STATE_WIDTH: usize = 27;

impl JobTable {
    /// The `jobs` line(s) of job `id`. `long`: one line per process, with
    /// pids (`jobs -l`).
    pub fn format(&self, id: usize, long: bool) -> String {
        let Some(job) = self.get(id) else {
            return String::new();
        };
        let mark = self.mark(id);
        let state = state_text(job);
        let amp = if job.background && job.state() == JobState::Running {
            " &"
        } else {
            ""
        };
        if !long {
            return format!("[{id}]{mark}  {state:<STATE_WIDTH$}{}{amp}\n", job.text());
        }
        let mut out = String::new();
        for (i, p) in job.procs.iter().enumerate() {
            let last = i + 1 == job.procs.len();
            let tail = if last { amp } else { "" };
            if i == 0 {
                out.push_str(&format!(
                    "[{id}]{mark} {} {state:<STATE_WIDTH$}{}{tail}\n",
                    p.pid, p.text
                ));
            } else {
                out.push_str(&format!(
                    "     {} {:<w$}| {}{tail}\n",
                    p.pid,
                    "",
                    p.text,
                    w = STATE_WIDTH - 2
                ));
            }
        }
        out
    }
}

impl Shell {
    /// Whether job control is on: `set -m`, with a terminal.
    pub fn job_control(&self) -> bool {
        self.opts.monitor && self.tty_fd >= 0 && !self.is_child
    }

    /// Turns job control on or off (`set -m`, and an interactive shell
    /// at start). Returns false, with a message, when it cannot be on.
    pub fn set_monitor(&mut self, on: bool) -> bool {
        if !on {
            self.opts.monitor = false;
            self.sync_signals();
            return true;
        }
        if self.is_child {
            self.opts.monitor = true;
            return true;
        }
        if self.tty_fd < 0 {
            let fd = match sys::open(b"/dev/tty", sys::OpenMode::ReadWrite) {
                Ok(fd) => fd,
                Err(_) => {
                    self.error(
                        "cannot set terminal process group (-1): Inappropriate ioctl for device",
                    );
                    self.error("no job control in this shell");
                    self.opts.monitor = false;
                    return false;
                }
            };
            let high = sys::dup_above(fd, 255).or_else(|_| sys::dup_above(fd, sys::SAVE_FD_BASE));
            sys::close(fd);
            let Ok(fd) = high else {
                self.opts.monitor = false;
                return false;
            };
            // Wait to be in the foreground, as bash does: a shell started
            // in the background stops until it is brought forward.
            loop {
                let Ok(fg) = sys::tcgetpgrp(fd) else {
                    sys::close(fd);
                    self.error("no job control in this shell");
                    self.opts.monitor = false;
                    return false;
                };
                let me = sys::getpgrp();
                if fg == me {
                    break;
                }
                let _ = sys::kill_group(me, sig::SIGTTIN);
            }
            self.tty_fd = fd;
            self.orig_pgid = sys::getpgrp();
        }
        self.opts.monitor = true;
        self.sync_signals();
        let me = sys::getpid();
        if sys::getpgrp() != me {
            let _ = sys::setpgid(0, 0);
        }
        self.shell_pgid = me;
        let _ = sys::tcsetpgrp(self.tty_fd, me);
        self.shell_tmodes = sys::tcgetattr(self.tty_fd).ok();
        true
    }

    /// Gives the terminal back to the process group the shell started in
    /// (on exit, and before `suspend` or `exec`).
    pub fn release_terminal(&mut self) {
        if self.tty_fd >= 0 && !self.is_child && self.orig_pgid != 0 {
            if self.orig_pgid != self.shell_pgid {
                let _ = sys::setpgid(0, self.orig_pgid);
            }
            let _ = sys::tcsetpgrp(self.tty_fd, self.orig_pgid);
        }
    }

    /// Forks a process of a job. `pgid` is the job's process group, 0
    /// before its first process (set to that process's pid when job
    /// control is on). `fg`: the job gets the terminal.
    ///
    /// Returns `Some(pid)` in the parent and `None` in the child, which
    /// is set up as a subshell ([`Shell::enter_child`]).
    pub fn fork_job(&mut self, pgid: &mut u32, fg: bool) -> sys::Result<Option<u32>> {
        let jc = self.job_control();
        let tty = self.tty_fd;
        match sys::fork()? {
            None => {
                if jc {
                    let me = sys::getpid();
                    let group = if *pgid == 0 { me } else { *pgid };
                    let _ = sys::setpgid(0, group);
                    if fg {
                        let _ = sys::tcsetpgrp(tty, group);
                    }
                }
                self.enter_child();
                Ok(None)
            }
            Some(pid) => {
                if jc {
                    let group = if *pgid == 0 { pid } else { *pgid };
                    let _ = sys::setpgid(pid, group);
                    if fg && *pgid == 0 {
                        let _ = sys::tcsetpgrp(tty, group);
                    }
                    *pgid = group;
                }
                Ok(Some(pid))
            }
        }
    }

    /// Waits for a foreground job until it ends or stops. A stopped job
    /// goes into the job table. Returns its status, and sets
    /// `$PIPESTATUS`.
    pub fn wait_foreground(&mut self, mut job: Job) -> i32 {
        let jc = self.job_control() && job.pgid != 0;
        let untraced = if jc { sys::WAIT_UNTRACED } else { 0 };
        for i in 0..job.procs.len() {
            while job.procs[i].state == ProcState::Running {
                let pid = job.procs[i].pid;
                match sys::wait_flags(pid as i32, untraced, false) {
                    Ok(Some((_, st))) => {
                        job.update(pid, st);
                    }
                    _ => {
                        // Not our child (any more): count it as failed.
                        job.procs[i].state = ProcState::Done(WaitStatus::Exited(127));
                    }
                }
            }
        }
        if jc {
            let _ = sys::tcsetpgrp(self.tty_fd, self.shell_pgid);
        }
        let state = job.state();
        let stopped = matches!(state, JobState::Stopped(_));
        let killed = job.last_wait_status().and_then(WaitStatus::signal);
        if jc && (stopped || killed.is_some()) {
            if stopped {
                job.tmodes = sys::tcgetattr(self.tty_fd).ok();
            }
            if let Some(t) = &self.shell_tmodes {
                let _ = sys::tcsetattr(self.tty_fd, t);
            }
        }
        self.pipestatus = job.statuses();
        let status = job.status();
        if stopped {
            job.background = false;
            job.changed = false;
            let id = self.jobs.add(job);
            let line = self.jobs.format(id, false);
            let _ = sys::write_all(2, format!("\n{line}").as_bytes());
            return status;
        }
        self.after_foreground(&job);
        status
    }

    /// What follows a foreground job that ended: the message for a signal
    /// that killed it, and Ctrl-C handling.
    fn after_foreground(&mut self, job: &Job) {
        let Some(last) = job.last_wait_status() else {
            return;
        };
        let any_int = job
            .procs
            .iter()
            .any(|p| matches!(p.state, ProcState::Done(st) if st.signal() == Some(sig::SIGINT)));
        if let Some(s) = last.signal()
            && s != sig::SIGINT
            && s != sig::SIGPIPE
        {
            let mut msg = crate::trap::description(s);
            if matches!(last, WaitStatus::Dumped(_)) {
                msg.push_str(" (core dumped)");
            }
            msg.push('\n');
            let _ = sys::write_all(2, msg.as_bytes());
        }
        if any_int {
            if self.opts.interactive && !self.is_child {
                // As if the shell had been interrupted: stop what runs
                // (which writes the new line).
                if self.traps.sig[sig::SIGINT as usize].is_none() {
                    crate::trap::set_pending(sig::SIGINT);
                } else {
                    let _ = sys::write_all(2, b"\n");
                }
            } else if self.job_control() {
                crate::trap::set_pending(sig::SIGINT);
            }
            // Without job control, the shell got the signal too (same
            // process group): what it received decides.
        } else if crate::trap::is_pending(sig::SIGINT)
            && self.traps.sig[sig::SIGINT as usize].is_none()
            && job.procs.iter().all(|p| p.state != ProcState::Running)
        {
            // The child handled Ctrl-C itself and exited: the shell goes on
            // (bash's "wait and cooperative exit").
            crate::trap::take_pending(sig::SIGINT);
        }
    }

    /// Waits for the foreground process `pid` (a job of one process,
    /// without a group of its own); returns its status.
    pub fn wait_pid(&mut self, pid: u32) -> i32 {
        let job = Job::new(
            0,
            vec![Proc {
                pid,
                state: ProcState::Running,
                text: String::new(),
            }],
            false,
            false,
        );
        let saved = std::mem::take(&mut self.pipestatus);
        let status = self.wait_foreground(job);
        self.pipestatus = saved;
        status
    }

    /// Collects the background processes that changed state, without
    /// blocking.
    pub fn update_jobs(&mut self) {
        let flags = sys::WAIT_NOHANG | sys::WAIT_UNTRACED | sys::WAIT_CONTINUED;
        let pids: Vec<u32> = self
            .jobs
            .jobs
            .iter()
            .flat_map(|j| j.procs.iter())
            .filter(|p| !matches!(p.state, ProcState::Done(_)))
            .map(|p| p.pid)
            .collect();
        for pid in pids {
            while let Ok(Some((_, st))) = sys::wait_flags(pid as i32, flags, false) {
                self.jobs.update(pid, st);
                if !matches!(st, WaitStatus::Stopped(_) | WaitStatus::Continued) {
                    break;
                }
            }
        }
    }

    /// Reports jobs that ended or stopped since the last report, as an
    /// interactive shell does before its prompt, and forgets those that
    /// ended. Also collects children nobody waits for.
    pub fn reap_jobs(&mut self) {
        self.update_jobs();
        // Children that are not jobs (a here-document writer) and ended.
        while let Ok(Some((pid, st))) = sys::wait(-1, true) {
            self.jobs.update(pid, st);
        }
        self.notify_jobs();
    }

    /// Prints and forgets the jobs whose state changed; without a
    /// terminal to report to, only forgets those that ended.
    pub fn notify_jobs(&mut self) {
        let report = self.opts.interactive && !self.is_child;
        let ids: Vec<usize> = self
            .jobs
            .jobs
            .iter()
            .filter(|j| j.changed || j.state() == JobState::Done)
            .map(|j| j.id)
            .collect();
        let mut out = String::new();
        for id in ids {
            let Some(job) = self.jobs.get(id) else {
                continue;
            };
            let state = job.state();
            if report && job.changed && state != JobState::Running {
                out.push_str(&self.jobs.format(id, false));
            }
            if let Some(j) = self.jobs.get_mut(id) {
                j.changed = false;
            }
            if state == JobState::Done {
                self.jobs.remove(id);
            }
        }
        if !out.is_empty() {
            let _ = sys::write_all(2, out.as_bytes());
        }
    }

    /// Whether `exit` must not end an interactive shell yet: the first
    /// attempt with stopped jobs only warns. `at_eof`: the attempt is an
    /// end of file, not the `exit` builtin (which wrote `exit` already).
    pub fn exit_blocked(&mut self, at_eof: bool) -> bool {
        if !self.opts.interactive || self.is_child {
            return false;
        }
        self.update_jobs();
        let stopped = self
            .jobs
            .jobs
            .iter()
            .any(|j| matches!(j.state(), JobState::Stopped(_)));
        // A second attempt right after the warning (or after `jobs`) exits.
        if !stopped
            || self
                .exit_warned
                .is_some_and(|w| self.command_count.saturating_sub(w) <= 1)
        {
            return false;
        }
        self.exit_warned = Some(self.command_count);
        let msg: &[u8] = if at_eof {
            b"exit\nThere are stopped jobs.\n"
        } else {
            b"There are stopped jobs.\n"
        };
        let _ = sys::write_all(2, msg);
        true
    }

    /// When the main shell ends: stopped jobs are hung up and continued
    /// (to die of it), all jobs with `huponexit`; the terminal goes back
    /// to where the shell found it.
    pub fn hangup_jobs(&mut self) {
        if self.is_child {
            return;
        }
        self.update_jobs();
        for j in &self.jobs.jobs {
            if j.nohup || j.state() == JobState::Done {
                continue;
            }
            let stopped = matches!(j.state(), JobState::Stopped(_));
            if self.opts.huponexit && self.opts.interactive || stopped {
                let _ = j.signal(sig::SIGHUP);
                if stopped {
                    let _ = j.signal(sig::SIGCONT);
                }
            }
        }
        self.release_terminal();
    }

    /// On `SIGHUP`: every job is hung up (and continued, to see it),
    /// except those of `disown -h`.
    pub fn hangup_all_jobs(&mut self) {
        if self.is_child {
            return;
        }
        for j in &self.jobs.jobs {
            if !j.nohup && j.state() != JobState::Done {
                let _ = j.signal(sig::SIGHUP);
                let _ = j.signal(sig::SIGCONT);
            }
        }
    }

    /// Resolves a job spec (`%1`, `%+`, `%%`, `%-`, `%name`, `%?text`, or
    /// a pid of a job). Prints the error and returns `None` when none
    /// matches.
    pub fn find_job(&mut self, who: &str, spec: &[u8]) -> Option<usize> {
        let s = String::from_utf8_lossy(spec).into_owned();
        let Some(rest) = s.strip_prefix('%') else {
            let pid = s.parse::<u32>().ok();
            if let Some(id) = pid.and_then(|p| self.jobs.find_pid(p)) {
                return Some(id);
            }
            self.error(format!("{who}: {s}: no such job"));
            return None;
        };
        let found = match rest {
            "" | "+" | "%" => (self.jobs.current != 0).then_some(self.jobs.current),
            "-" => (self.jobs.previous != 0)
                .then_some(self.jobs.previous)
                .or((self.jobs.current != 0).then_some(self.jobs.current)),
            n if n.bytes().all(|b| b.is_ascii_digit()) => n
                .parse::<usize>()
                .ok()
                .filter(|&id| self.jobs.get(id).is_some()),
            q => {
                let (contains, needle) = match q.strip_prefix('?') {
                    Some(n) => (true, n),
                    None => (false, q),
                };
                let hits: Vec<usize> = self
                    .jobs
                    .jobs
                    .iter()
                    .filter(|j| {
                        let t = j.text();
                        if contains {
                            t.contains(needle)
                        } else {
                            t.starts_with(needle)
                        }
                    })
                    .map(|j| j.id)
                    .collect();
                if hits.len() > 1 {
                    self.error(format!("{who}: {}: ambiguous job spec", needle));
                    return None;
                }
                hits.first().copied()
            }
        };
        if found.is_none() {
            let shown = if rest.is_empty() || rest == "+" || rest == "%" || rest == "-" {
                "current".to_string()
            } else {
                s.clone()
            };
            if shown == "current" {
                self.error(format!("{who}: {shown}: no such job"));
            } else {
                self.error(format!("{who}: {}: no such job", lossy(spec)));
            }
        }
        found
    }

    /// Puts job `id` in the foreground (`fg`): continues it if stopped
    /// and waits for it. Returns its status.
    pub fn foreground_job(&mut self, id: usize) -> i32 {
        let Some(mut job) = self.jobs.remove(id) else {
            return 1;
        };
        // `remove` saved nothing: the job is not done.
        let _ = sys::write_all(1, format!("{}\n", job.text()).as_bytes());
        let jc = self.job_control() && job.pgid != 0;
        if jc {
            if let Some(t) = &job.tmodes {
                let _ = sys::tcsetattr(self.tty_fd, t);
            }
            let _ = sys::tcsetpgrp(self.tty_fd, job.pgid);
        }
        if matches!(job.state(), JobState::Stopped(_)) {
            let _ = job.signal(sig::SIGCONT);
        }
        for p in &mut job.procs {
            if let ProcState::Stopped(_) = p.state {
                p.state = ProcState::Running;
            }
        }
        job.background = false;
        job.changed = false;
        self.wait_foreground(job)
    }

    /// Continues job `id` in the background (`bg`).
    pub fn background_job(&mut self, id: usize) -> i32 {
        let Some(job) = self.jobs.get_mut(id) else {
            return 1;
        };
        if job.state() == JobState::Running {
            self.error(format!("bg: job {id} already in background"));
            return 0;
        }
        let _ = job.signal(sig::SIGCONT);
        for p in &mut job.procs {
            if let ProcState::Stopped(_) = p.state {
                p.state = ProcState::Running;
            }
        }
        job.background = true;
        job.changed = false;
        let text = job.text();
        self.jobs.make_current(id);
        let mark = self.jobs.mark(id);
        let _ = sys::write_all(1, format!("[{id}]{mark} {text} &\n").as_bytes());
        0
    }
}
