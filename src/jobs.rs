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
    /// The directory it started in, for `(wd: dir)` in reports.
    pub wd: Vec<u8>,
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
            wd: Vec::new(),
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
    /// The previous job (`%-`); 0 for none. The same as `current` when
    /// there is a single job.
    pub previous: usize,
    /// Statuses of background processes reaped and forgotten, for
    /// `wait PID` (bash keeps the last `CHILD_MAX`).
    pub saved: std::collections::VecDeque<(u32, i32)>,
    /// Processes `wait` waited for while they ran: `wait -n` no longer
    /// finds them (`wait` still does), as in bash.
    pub waited: Vec<u32>,
    /// Process substitutions have waitable PIDs but never occupy a job
    /// number or appear in jobs output.
    pub substitutions: Vec<u32>,
}

/// How many statuses of forgotten background processes are kept (bash's
/// `CHILD_MAX`, as it bounds it).
const SAVED_MAX: usize = 32768;

/// How many jobs a shell that does not report them keeps before it
/// forgets the oldest finished ones (bash would keep them all).
const JOBS_MAX: usize = 4096;

impl JobTable {
    /// Whether there is no job.
    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }

    /// Adds `job` and returns its number; the current job does not
    /// change (see [`JobTable::reset_current`], [`JobTable::set_current`]).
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

    /// Whether job `id` is stopped.
    pub fn is_stopped(&self, id: usize) -> bool {
        self.get(id)
            .is_some_and(|j| matches!(j.state(), JobState::Stopped(_)))
    }

    fn is_running(&self, id: usize) -> bool {
        self.get(id).is_some_and(|j| j.state() == JobState::Running)
    }

    /// The newest job numbered below `below` that is stopped; 0 for none.
    fn last_stopped(&self, below: usize) -> usize {
        self.jobs
            .iter()
            .rev()
            .find(|j| j.id < below && matches!(j.state(), JobState::Stopped(_)))
            .map_or(0, |j| j.id)
    }

    /// The newest job numbered below `below` that runs; 0 for none.
    fn last_running(&self, below: usize) -> usize {
        self.jobs
            .iter()
            .rev()
            .find(|j| j.id < below && j.state() == JobState::Running)
            .map_or(0, |j| j.id)
    }

    /// Makes `id` the current job and picks the previous one, as bash's
    /// `set_current_job`: the old current job if it is stopped, else the
    /// newest older stopped job, else the newest running job.
    pub fn set_current(&mut self, id: usize) {
        if self.current != id {
            self.previous = self.current;
            self.current = id;
        }
        if self.previous != self.current && self.is_stopped(self.previous) {
            return;
        }
        if self.is_stopped(self.current) {
            let c = self.last_stopped(self.current);
            if c != 0 {
                self.previous = c;
                return;
            }
        }
        let c = if self.is_running(self.current) {
            self.last_running(self.current)
        } else {
            self.last_running(usize::MAX)
        };
        self.previous = if c != 0 { c } else { self.current };
    }

    /// Chooses the current job again, as bash's `reset_current`: a
    /// stopped current job stays; else the previous job if stopped, the
    /// newest stopped job, or the newest running one.
    pub fn reset_current(&mut self) {
        let cand = if self.is_stopped(self.current) {
            self.current
        } else if self.is_stopped(self.previous) {
            self.previous
        } else {
            match self.last_stopped(usize::MAX) {
                0 => self.last_running(usize::MAX),
                c => c,
            }
        };
        if cand != 0 {
            self.set_current(cand);
        } else {
            self.current = 0;
            self.previous = 0;
        }
    }

    /// Takes the job `id` out of the table, keeping the status of its
    /// last process for `wait PID`.
    pub fn remove(&mut self, id: usize) -> Option<Job> {
        let job = self.take(id)?;
        if job.state() == JobState::Done
            && let Some(p) = job.procs.last()
        {
            self.save_status(p.pid, job.status());
        }
        if id == self.current || id == self.previous {
            self.reset_current();
        }
        Some(job)
    }

    /// Takes the job `id` out of the table as it is, for `fg`: its number
    /// stays current.
    pub fn take(&mut self, id: usize) -> Option<Job> {
        let pos = self.jobs.iter().position(|j| j.id == id)?;
        Some(self.jobs.remove(pos))
    }

    /// Remembers the status of a background process that is forgotten.
    fn save_status(&mut self, pid: u32, status: i32) {
        self.saved.push_back((pid, status));
        if self.saved.len() > SAVED_MAX {
            self.saved.pop_front();
        }
    }

    /// Forgets the oldest finished jobs when there are too many, except
    /// the one of `$!` (`keep`), which a script may still `wait` for.
    pub fn prune(&mut self, keep: Option<u32>) {
        if self.jobs.len() <= JOBS_MAX {
            return;
        }
        let excess = self.jobs.len() - JOBS_MAX;
        let ids: Vec<usize> = self
            .jobs
            .iter()
            .filter(|j| j.state() == JobState::Done && !keep.is_some_and(|p| j.has_pid(p)))
            .take(excess)
            .map(|j| j.id)
            .collect();
        for id in ids {
            self.remove(id);
        }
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

/// The text `jobs` shows for a state; `jobs -l` names the signal that
/// stopped a job.
pub fn state_text(job: &Job, long: bool) -> String {
    match job.state() {
        JobState::Running => "Running".into(),
        JobState::Stopped(s) if long => crate::trap::description(s),
        JobState::Stopped(_) => "Stopped".into(),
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

/// The state of one process that ended, as a job report shows it.
fn proc_state_text(ws: WaitStatus) -> String {
    match ws {
        WaitStatus::Exited(0) => "Done".into(),
        WaitStatus::Exited(n) => format!("Exit {n}"),
        WaitStatus::Signaled(s) => crate::trap::description(s),
        WaitStatus::Dumped(s) => format!("{} (core dumped)", crate::trap::description(s)),
        _ => "Done".into(),
    }
}

/// Width of the state column of `jobs`.
const STATE_WIDTH: usize = 27;

impl JobTable {
    /// The `jobs` line(s) of job `id`. `long`: one line per process, with
    /// pids (`jobs -l`).
    pub fn format(&self, id: usize, long: bool) -> String {
        self.format_with(id, long, "")
    }

    /// [`JobTable::format`], with `note` (`  (wd: dir)`) at the end of
    /// the last line.
    pub fn format_with(&self, id: usize, long: bool, note: &str) -> String {
        let Some(job) = self.get(id) else {
            return String::new();
        };
        let mark = self.mark(id);
        let state = state_text(job, long);
        let amp = if job.background && job.state() == JobState::Running {
            " &"
        } else {
            ""
        };
        if !long {
            return format!(
                "[{id}]{mark}  {state:<STATE_WIDTH$}{}{amp}{note}\n",
                job.text()
            );
        }
        let mut out = String::new();
        for (i, p) in job.procs.iter().enumerate() {
            let last = i + 1 == job.procs.len();
            let tail = if last { amp } else { "" };
            let note = if last { note } else { "" };
            if i == 0 {
                out.push_str(&format!(
                    "[{id}]{mark} {} {state:<STATE_WIDTH$}{}{tail}{note}\n",
                    p.pid, p.text
                ));
            } else {
                out.push_str(&format!(
                    "     {} {:<w$}| {}{tail}{note}\n",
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

/// `dir` as bash shows it in job reports: `~` for `$HOME`.
pub fn polite_dir(dir: &[u8], home: Option<&[u8]>) -> String {
    if let Some(h) = home
        && h.len() > 1
        && let Some(rest) = dir.strip_prefix(h)
        && (rest.is_empty() || rest[0] == b'/')
    {
        return format!("~{}", lossy(rest));
    }
    lossy(dir).into_owned()
}

/// What [`Shell::wait_for_input`] returned for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputWait {
    /// Input is waiting on the descriptor.
    Ready,
    /// With `set -b`, jobs changed state: the caller (a line editor)
    /// moves to a fresh line, calls [`Shell::notify_jobs`] and redraws.
    JobsChanged,
    /// A signal handler ran (a trap is pending, or Ctrl-C).
    Interrupted,
}

/// Sleeps, with every signal blocked by the caller (`old` is the mask
/// from before), until a child changes state (`chld`, made while
/// `SIGCHLD` was blocked; with `children` and no signalfd, every 20 ms),
/// a signal is handled, or `fd` is readable. Returns whether `fd` is.
pub(crate) fn sleep_blocked(
    old: sys::SigSet,
    chld: Option<&sys::SigchldFd>,
    children: bool,
    fd: Option<i32>,
) -> Result<bool, ()> {
    let sfd = chld.map_or(-1, sys::SigchldFd::fd);
    let mut fds = [
        sys::PollFd {
            fd: fd.unwrap_or(-1),
            events: sys::POLLIN,
            revents: 0,
        },
        sys::PollFd {
            fd: sfd,
            events: sys::POLLIN,
            revents: 0,
        },
    ];
    // Without signalfd, look at the children again every 20 ms.
    let timeout = (children && sfd < 0).then_some(20);
    // SIGCHLD stays blocked, for the signalfd to see it.
    match sys::ppoll(&mut fds, old | sys::sig_bit(sig::SIGCHLD), timeout) {
        Ok(_) => {
            if fds[1].revents != 0 {
                sys::drain_sigchld_fd(sfd);
            }
            Ok(fds[0].revents != 0)
        }
        Err(_) => Err(()),
    }
}

impl Shell {
    /// Whether job control is on: `set -m` (without a terminal, jobs
    /// still get process groups of their own, as in bash).
    pub fn job_control(&self) -> bool {
        self.opts.monitor && !self.is_child
    }

    /// Turns job control on or off. `at_start` (an interactive shell or
    /// `-m` at start): without a terminal, it stays off, with a message;
    /// later (`set -m`), it goes on without one, as in bash. Returns false
    /// when it cannot be on.
    pub fn set_monitor(&mut self, on: bool, at_start: bool) -> bool {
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
                Err(_) if !at_start => {
                    self.opts.monitor = true;
                    self.sync_signals();
                    return true;
                }
                Err(_) => {
                    self.startup_error(
                        "cannot set terminal process group (-1): Inappropriate ioctl for device",
                    );
                    self.startup_error("no job control in this shell");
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
                    self.startup_error("no job control in this shell");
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

    /// A message about the shell's own setup: `name: msg`, without a line
    /// number (the shell's name in full when not interactive), as bash.
    fn startup_error(&self, msg: &str) {
        let name = if self.specials.interactive_shell {
            self.error_name()
        } else {
            &self.specials.shell_name
        };
        let mut line = name.to_vec();
        line.extend_from_slice(b": ");
        line.extend_from_slice(msg.as_bytes());
        line.push(b'\n');
        let _ = sys::write_all(2, &line);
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
        if self.opts.notify && self.reports_jobs() && !self.jobs.is_empty() {
            self.wait_foreground_notifying(&mut job, untraced);
        }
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
            let id = self.add_job(job);
            let line = self.format_job(id, false);
            let _ = sys::write_all(2, format!("\n{line}").as_bytes());
            return status;
        }
        self.after_foreground(&job);
        status
    }

    /// `set -b`: waits for the foreground job while reporting background
    /// jobs that change state as it happens.
    fn wait_foreground_notifying(&mut self, job: &mut Job, untraced: i32) {
        let old = sys::block_all_signals();
        let chld = sys::SigchldFd::new();
        loop {
            for i in 0..job.procs.len() {
                if job.procs[i].state != ProcState::Running {
                    continue;
                }
                let pid = job.procs[i].pid;
                match sys::wait_flags(pid as i32, untraced | sys::WAIT_NOHANG, false) {
                    Ok(Some((_, st))) => {
                        job.update(pid, st);
                    }
                    Ok(None) => {}
                    Err(_) => job.procs[i].state = ProcState::Done(WaitStatus::Exited(127)),
                }
            }
            if job.procs.iter().all(|p| p.state != ProcState::Running) {
                break;
            }
            self.notify_now();
            let _ = sleep_blocked(old, chld.as_ref(), true, None);
        }
        sys::set_sigmask(old);
    }

    /// `set -b`: reports the jobs that changed state, now.
    pub fn notify_now(&mut self) {
        if self.reports_jobs() && !self.jobs.is_empty() {
            self.update_jobs();
            if self
                .jobs
                .jobs
                .iter()
                .any(|j| j.changed && j.state() != JobState::Running)
            {
                self.notify_jobs();
            }
        }
    }

    /// For a line editor: waits until input is readable on `fd`. With
    /// `set -b`, returns early when jobs changed state (the caller moves
    /// to a new line, calls [`Shell::notify_jobs`] and redraws), and on
    /// a signal handled meanwhile (a trap to run, `SIGWINCH`...). Free of
    /// races: a child that ends or a signal that arrives just before the
    /// sleep still ends it.
    pub fn wait_for_input(&mut self, fd: i32) -> InputWait {
        let notify = self.opts.notify && self.reports_jobs();
        let old = sys::block_all_signals();
        let chld = notify.then(sys::SigchldFd::new).flatten();
        let r = loop {
            if crate::trap::any_pending() {
                break InputWait::Interrupted;
            }
            if notify && !self.jobs.is_empty() {
                self.update_jobs();
                if self
                    .jobs
                    .jobs
                    .iter()
                    .any(|j| j.changed && j.state() != JobState::Running)
                {
                    break InputWait::JobsChanged;
                }
            }
            match sleep_blocked(old, chld.as_ref(), notify, Some(fd)) {
                Ok(true) => break InputWait::Ready,
                Ok(false) => {}
                Err(()) => break InputWait::Interrupted,
            }
        };
        sys::set_sigmask(old);
        r
    }

    /// What follows a foreground job that ended: the message for a signal
    /// that killed it, and Ctrl-C handling.
    fn after_foreground(&mut self, job: &Job) {
        if job.last_wait_status().is_none() {
            return;
        }
        let any_int = job
            .procs
            .iter()
            .any(|p| matches!(p.state, ProcState::Done(st) if st.signal() == Some(sig::SIGINT)));
        if let Some(msg) = self.signal_report(job, true) {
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
        if self.jobs_inherited {
            // The parent's: not ours to wait for.
            return;
        }
        let flags = sys::WAIT_NOHANG | sys::WAIT_UNTRACED | sys::WAIT_CONTINUED;
        let pids: Vec<u32> = self
            .jobs
            .jobs
            .iter()
            .flat_map(|j| j.procs.iter())
            .filter(|p| !matches!(p.state, ProcState::Done(_)))
            .map(|p| p.pid)
            .chain(self.jobs.substitutions.iter().copied())
            .collect();
        for pid in pids {
            loop {
                match sys::wait_flags(pid as i32, flags, false) {
                    Ok(Some((_, st))) => {
                        self.record_status(pid, st);
                        if !matches!(st, WaitStatus::Stopped(_) | WaitStatus::Continued) {
                            break;
                        }
                    }
                    Err(e) if e.raw_os_error() == oscall::raw::linux::errno::ECHILD => {
                        // Not our child (any more): count it as failed.
                        self.record_status(pid, WaitStatus::Exited(127));
                        break;
                    }
                    _ => break,
                }
            }
        }
    }

    /// In a child: forgets the parent's jobs, still shown until then.
    pub fn forget_inherited_jobs(&mut self) {
        if self.jobs_inherited {
            self.jobs = JobTable::default();
            self.jobs_inherited = false;
        }
    }

    /// Records what `wait4` said of `pid`. A job that stops becomes the
    /// current job, as in bash.
    pub fn record_status(&mut self, pid: u32, st: WaitStatus) -> bool {
        if let Some(index) = self.jobs.substitutions.iter().position(|&p| p == pid) {
            if !matches!(st, WaitStatus::Stopped(_) | WaitStatus::Continued) {
                self.jobs.substitutions.swap_remove(index);
                self.jobs.save_status(pid, st.code());
            }
            return true;
        }
        let was_done = self
            .jobs
            .find_pid(pid)
            .and_then(|id| self.jobs.get(id))
            .is_some_and(|j| j.state() == JobState::Done);
        if !self.jobs.update(pid, st) {
            return false;
        }
        if !matches!(st, WaitStatus::Stopped(_) | WaitStatus::Continued) {
            self.coproc_ended(pid);
            if !self.specials.interactive_shell
                && !was_done
                && let Some(job) = self.jobs.find_pid(pid).and_then(|id| self.jobs.get(id))
                && job.background
                && job.state() == JobState::Done
                && let Some(r) = self.signal_report(job, false)
            {
                self.killed_reports.push(r);
            }
        }
        if matches!(st, WaitStatus::Stopped(_))
            && let Some(id) = self.jobs.find_pid(pid)
            && self.jobs.is_stopped(id)
        {
            self.jobs.set_current(id);
        }
        true
    }

    /// What bash says of `job`, which a signal may have killed (`fg`: in
    /// the foreground): nothing, `Killed<pad>cmd`, or, from a script and
    /// for a signal not trapped (but `SIGTERM`), `pid Killed<pad>cmd` per
    /// process (after `name: line N: `, which a background job's report
    /// gets when shown; see `killed_reports`).
    pub(crate) fn signal_report(&self, job: &Job, fg: bool) -> Option<String> {
        let last = job.last_wait_status()?;
        let s = last.signal()?;
        if self.under_comsub || s == sig::SIGINT || s == sig::SIGPIPE {
            return None;
        }
        let short = || format!("{:<STATE_WIDTH$}{}\n", state_text(job, false), job.text());
        if self.specials.interactive_shell {
            return (fg && self.job_control()).then(short);
        }
        let trapped = self.traps.sig[s as usize].is_some();
        if !trapped && s != sig::SIGTERM {
            let mut out = String::new();
            let mut prev = String::new();
            for (i, p) in job.procs.iter().enumerate() {
                let st = match p.state {
                    ProcState::Done(ws) => proc_state_text(ws),
                    _ => String::new(),
                };
                let shown = if i == 0 || st != prev {
                    st.as_str()
                } else {
                    ""
                };
                if i == 0 {
                    out.push_str(&format!("{:>5} {shown:<STATE_WIDTH$}{}\n", p.pid, p.text));
                } else {
                    out.push_str(&format!(
                        "     {:>5} {shown:<STATE_WIDTH$}| {}\n",
                        p.pid, p.text
                    ));
                }
                prev = st;
            }
            if fg {
                let mut line = self.error_prefix();
                line.extend_from_slice(out.as_bytes());
                return Some(String::from_utf8_lossy(&line).into_owned());
            }
            return Some(out);
        }
        fg.then(short)
    }

    /// Shows the reports of background jobs killed (see
    /// `signal_report`), at the current line.
    pub(crate) fn show_killed_reports(&mut self) {
        for r in std::mem::take(&mut self.killed_reports) {
            let mut line = self.error_prefix();
            line.extend_from_slice(r.as_bytes());
            let _ = sys::write_all(2, &line);
        }
    }

    /// A coprocess that ended: its descriptors are closed, `NAME` and
    /// `NAME_PID` unset.
    fn coproc_ended(&mut self, pid: u32) {
        let Some(i) = self.coprocs.iter().position(|c| c.pid == pid) else {
            return;
        };
        let c = self.coprocs.remove(i);
        for fd in c.fds {
            if fd >= 0 {
                sys::close(fd);
            }
        }
        let mut pid_var = c.name.clone();
        pid_var.extend_from_slice(b"_PID");
        // A reference to an array element could not accept the pipe
        // array. Unset that binding without removing the user's element.
        let removed = if crate::vars::split_subscript(self.vars.resolve(&c.name)).is_some() {
            self.vars.unset_raw(&c.name)
        } else {
            self.vars.unset(&c.name)
        };
        if removed.is_err() {
            self.error(format!(
                "{}: cannot unset: readonly variable",
                lossy(&c.name)
            ));
        }
        // NAME_PID is the shell's transient binding. If it was a
        // nameref, its target survives cleanup.
        self.vars.remove_transient(&pid_var);
    }

    /// The logical current directory, as `cd` keeps it in `$PWD`.
    fn logical_cwd(&self) -> Vec<u8> {
        match self.vars.get(b"PWD") {
            Some(d) if d.first() == Some(&b'/') => d.to_vec(),
            _ => sys::getcwd().unwrap_or_default(),
        }
    }

    /// The directory of job `id`, `~` for `$HOME`, when it is not the
    /// current one.
    fn job_wd(&self, id: usize) -> Option<String> {
        let job = self.jobs.get(id)?;
        if job.wd.is_empty() || job.wd == self.logical_cwd() {
            return None;
        }
        Some(polite_dir(&job.wd, self.vars.get(b"HOME")))
    }

    /// The `jobs` line(s) of job `id`, with `  (wd: dir)` when it started
    /// in another directory.
    pub fn format_job(&self, id: usize, long: bool) -> String {
        let note = self
            .job_wd(id)
            .map(|d| format!("  (wd: {d})"))
            .unwrap_or_default();
        self.jobs.format_with(id, long, &note)
    }

    /// Adds `job` to the table (with the current directory, and stopped
    /// or started in the background) and returns its number. A stopped
    /// job becomes the current job; a background one only when no job is
    /// stopped (bash's rules).
    pub fn add_job(&mut self, mut job: Job) -> usize {
        self.forget_inherited_jobs();
        if job.wd.is_empty() {
            job.wd = self.logical_cwd();
        }
        let stopped = matches!(job.state(), JobState::Stopped(_));
        let id = self.jobs.add(job);
        if stopped {
            self.jobs.set_current(id);
        } else {
            self.jobs.reset_current();
        }
        if !self.reports_jobs() {
            let keep = self.last_bg;
            self.jobs.prune(keep);
        }
        id
    }

    /// Whether job changes are reported (an interactive shell with job
    /// control); otherwise only `jobs` and `wait` show them.
    pub(crate) fn reports_jobs(&self) -> bool {
        self.opts.interactive && !self.is_child && self.job_control()
    }

    /// Reports jobs that ended or stopped since the last report, as an
    /// interactive shell does before its prompt, and forgets those that
    /// ended. Also collects children nobody waits for.
    pub fn reap_jobs(&mut self) {
        self.forget_inherited_jobs();
        self.update_jobs();
        // Children that are not jobs (a here-document writer) and ended.
        while let Ok(Some((pid, st))) = sys::wait(-1, true) {
            self.record_status(pid, st);
        }
        self.notify_jobs();
    }

    /// Shows again the jobs in `job_notes` (stopped jobs `kill`
    /// signalled), in the state they were last seen in.
    pub fn show_job_notes(&mut self) {
        let mut note = String::new();
        for id in std::mem::take(&mut self.job_notes) {
            if self.jobs.get(id).is_some() {
                note.push('\n');
                note.push_str(&self.format_job(id, false));
            }
        }
        let _ = sys::write_all(2, note.as_bytes());
    }

    /// Prints and forgets the jobs whose state changed, as bash does
    /// before a prompt: those that ended, and (with a blank line first)
    /// those that stopped, each followed by `(wd now: dir)` when it ran in
    /// another directory. A script keeps them for `jobs` and `wait`; an
    /// interactive shell without job control forgets those that ended.
    pub fn notify_jobs(&mut self) {
        if !self.reports_jobs() {
            // An interactive shell without job control forgets them
            // silently.
            if self.opts.interactive && !self.is_child {
                self.forget_done();
            }
            return;
        }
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
            if job.changed && state != JobState::Running {
                if matches!(state, JobState::Stopped(_)) {
                    out.push('\n');
                }
                out.push_str(&self.format_job(id, false));
                if self.job_wd(id).is_some() {
                    let here = polite_dir(&self.logical_cwd(), self.vars.get(b"HOME"));
                    out.push_str(&format!("(wd now: {here})\n"));
                }
            }
            if let Some(j) = self.jobs.get_mut(id) {
                j.changed = false;
            }
        }
        // Forgotten once all are reported, which keeps their marks.
        self.forget_done();
        if !out.is_empty() {
            let _ = sys::write_all(2, out.as_bytes());
        }
    }

    /// Forgets the jobs that ended.
    pub fn forget_done(&mut self) {
        let done: Vec<usize> = self
            .jobs
            .jobs
            .iter()
            .filter(|j| j.state() == JobState::Done)
            .map(|j| j.id)
            .collect();
        for id in done {
            self.jobs.remove(id);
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

    /// When the main shell ends: an interactive login shell with
    /// `shopt -s huponexit` hangs up its jobs (but those of `disown -h`);
    /// with job control, stopped jobs are terminated (and continued, to
    /// see it), as bash does. The terminal goes back to where the shell
    /// found it.
    pub fn hangup_jobs(&mut self) {
        if self.is_child {
            return;
        }
        self.update_jobs();
        if self.shopt.huponexit && self.opts.interactive && self.shopt.login_shell {
            self.hangup_all_jobs();
        }
        if self.job_control() {
            for j in &self.jobs.jobs {
                if matches!(j.state(), JobState::Stopped(_)) {
                    let _ = j.signal(sig::SIGTERM);
                    let _ = j.signal(sig::SIGCONT);
                }
            }
        }
        self.release_terminal();
    }

    /// On `SIGHUP` (and on exit with `huponexit`): every job is hung up,
    /// stopped ones continued to see it, except those of `disown -h`.
    pub fn hangup_all_jobs(&mut self) {
        if self.is_child {
            return;
        }
        for j in &self.jobs.jobs {
            let state = j.state();
            if !j.nohup && state != JobState::Done {
                let _ = j.signal(sig::SIGHUP);
                if matches!(state, JobState::Stopped(_)) {
                    let _ = j.signal(sig::SIGCONT);
                }
            }
        }
    }

    /// Resolves a job spec (`%1`, `%+`, `%%`, `%-`, `%name`, `%?text`, or
    /// a pid of a job). Prints the error and returns `None` when none
    /// matches.
    pub fn find_job(&mut self, who: &str, spec: &[u8]) -> Option<usize> {
        match self.resolve_job(spec) {
            Ok(id) => Some(id),
            Err(msg) => {
                self.error(format!("{who}: {msg}"));
                None
            }
        }
    }

    /// [`Shell::find_job`], as `jobs`, `disown` and `wait -n` look one
    /// up: an ambiguous spec is then also not found (two messages).
    pub fn find_job_strict(&mut self, who: &str, spec: &[u8]) -> Option<usize> {
        let r = self.resolve_job(spec);
        if let Err(msg) = &r {
            self.error(format!("{who}: {msg}"));
            if msg.ends_with("ambiguous job spec") {
                self.error(format!("{who}: {}: no such job", lossy(spec)));
            }
        }
        r.ok()
    }

    /// Whether `spec` names more than one job.
    pub fn find_job_ambiguous(&self, spec: &[u8]) -> bool {
        self.resolve_job(spec)
            .is_err_and(|m| m.ends_with("ambiguous job spec"))
    }

    /// [`Shell::find_job`] without the message.
    pub fn find_job_quiet(&self, spec: &[u8]) -> Option<usize> {
        self.resolve_job(spec).ok()
    }

    /// The job `spec` names, or the error to show.
    fn resolve_job(&self, spec: &[u8]) -> Result<usize, String> {
        let s = String::from_utf8_lossy(spec).into_owned();
        let Some(rest) = s.strip_prefix('%') else {
            let pid = s.parse::<u32>().ok();
            if let Some(id) = pid.and_then(|p| self.jobs.find_pid(p)) {
                return Ok(id);
            }
            return Err(format!("{s}: no such job"));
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
                    return Err(format!("{needle}: ambiguous job spec"));
                }
                hits.first().copied()
            }
        };
        // (`fg`, `bg` and `disown` without one say `current`.)
        found.ok_or_else(|| format!("{}: no such job", lossy(spec)))
    }

    /// Puts job `id` in the foreground (`fg`): continues it if stopped
    /// and waits for it. Returns its status.
    pub fn foreground_job(&mut self, id: usize) -> i32 {
        let wd = self.job_wd(id);
        self.jobs.set_current(id);
        let Some(mut job) = self.jobs.take(id) else {
            return 1;
        };
        let mut line = job.text();
        if let Some(d) = wd {
            line.push_str(&format!("\t(wd: {d})"));
        }
        line.push('\n');
        let _ = sys::write_all(1, line.as_bytes());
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
        let status = self.wait_foreground(job);
        if self.jobs.get(id).is_none() && (self.jobs.current == id || self.jobs.previous == id) {
            self.jobs.reset_current();
        }
        status
    }

    /// Continues job `id` in the background (`bg`).
    pub fn background_job(&mut self, id: usize) -> i32 {
        let wd = self.job_wd(id);
        let mark = self.jobs.mark(id);
        let Some(job) = self.jobs.get_mut(id) else {
            return 1;
        };
        if job.state() == JobState::Running {
            self.error(format!("bg: job {id} already in background"));
            return 0;
        }
        let mut line = format!("[{id}]{mark} {} &", job.text());
        if let Some(d) = wd {
            line.push_str(&format!("\t(wd: {d})"));
        }
        line.push('\n');
        let _ = sys::write_all(1, line.as_bytes());
        let _ = job.signal(sig::SIGCONT);
        for p in &mut job.procs {
            if let ProcState::Stopped(_) = p.state {
                p.state = ProcState::Running;
            }
        }
        job.background = true;
        job.changed = false;
        self.jobs.reset_current();
        0
    }
}
