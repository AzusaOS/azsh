//! Process substitution: `<(cmd)` and `>(cmd)`.
//!
//! The command runs in a child with one end of a pipe as its standard
//! output (or input); the shell keeps the other end open, without
//! close-on-exec, on a high descriptor `N`, and the word becomes
//! `/dev/fd/N`. When the list item that used it has run, the descriptor
//! is closed and the child reaped.

use crate::ast::Program;
use crate::shell::{Flow, Shell};
use crate::sys;

/// The highest descriptor used, as bash does (then 62, 61...).
const TOP_FD: i32 = 63;

impl Shell {
    /// Starts `prog` for `<(prog)` (`write` false) or `>(prog)` (`write`
    /// true) and returns the path that stands for it.
    pub fn process_substitution(&mut self, prog: &Program, write: bool) -> Result<Vec<u8>, Flow> {
        let (r, w) = match sys::pipe() {
            Ok(p) => p,
            Err(e) => {
                self.error(format!("pipe: {}", sys::strerror(e)));
                return Err(Flow::Error(1));
            }
        };
        let (mine, theirs) = if write { (w, r) } else { (r, w) };
        match sys::fork() {
            Err(e) => {
                self.error(format!("fork: {}", sys::strerror(e)));
                sys::close(r);
                sys::close(w);
                Err(Flow::Error(1))
            }
            Ok(None) => {
                self.enter_child();
                self.trace_level += 1;
                // Other substitutions' ends are not for this one: keeping
                // them would hold their pipes open.
                for (fd, _) in self.procsubs.drain(..) {
                    if fd >= 0 {
                        sys::close(fd);
                    }
                }
                sys::close(mine);
                let _ = sys::dup2(theirs, if write { 0 } else { 1 });
                sys::close(theirs);
                let status = match self.run_program(prog) {
                    Ok(s) => s,
                    Err(Flow::Exit(n) | Flow::Return(n) | Flow::Error(n)) => n,
                    Err(Flow::Discard(_)) => 1,
                    Err(_) => self.status,
                };
                self.exit_child(status)
            }
            Ok(Some(pid)) => {
                sys::close(theirs);
                let fd = (sys::SAVE_FD_BASE..=TOP_FD)
                    .rev()
                    .find(|&n| !sys::is_open(n))
                    .and_then(|n| sys::dup2(mine, n).ok().map(|()| n));
                let fd = match fd {
                    Some(n) => {
                        sys::close(mine);
                        n
                    }
                    None => {
                        // No high descriptor free: keep the pipe's own.
                        let _ = sys::set_cloexec(mine, false);
                        mine
                    }
                };
                self.procsubs.push((fd, pid));
                self.last_bg = Some(pid);
                Ok(format!("/dev/fd/{fd}").into_bytes())
            }
        }
    }

    /// Closes the process substitutions opened since `mark` and reaps
    /// those that ended (others are reaped later).
    pub fn close_procsubs(&mut self, mark: usize) {
        let mark = mark.min(self.procsubs.len());
        for (fd, _) in &mut self.procsubs[mark..] {
            if *fd >= 0 {
                sys::close(*fd);
                *fd = -1;
            }
        }
        self.reap_procsubs();
        self.procsubs.retain(|&(fd, pid)| fd >= 0 || pid != 0);
    }

    /// Reaps the process substitutions that ended, without blocking, and
    /// keeps their statuses for `wait PID`.
    pub fn reap_procsubs(&mut self) {
        let pids: Vec<u32> = self
            .procsubs
            .iter()
            .filter(|&&(_, pid)| pid != 0)
            .map(|&(_, pid)| pid)
            .collect();
        for pid in pids {
            match sys::wait(pid as i32, true) {
                Ok(Some((_, st))) => {
                    self.procsub_ended(pid, st);
                }
                Ok(None) => {}
                Err(_) => {
                    self.procsub_ended(pid, sys::WaitStatus::Exited(127));
                }
            }
        }
    }

    /// Whether `pid` is a process substitution not yet reaped.
    pub fn is_procsub(&self, pid: u32) -> bool {
        pid != 0 && self.procsubs.iter().any(|&(_, p)| p == pid)
    }

    /// Whether a process substitution is still to be reaped.
    pub fn procsubs_running(&self) -> bool {
        self.procsubs.iter().any(|&(_, p)| p != 0)
    }

    /// Records that process substitution `pid` ended (reaped by any
    /// `wait4`): its status is kept for `wait PID`. Returns whether `pid`
    /// was one.
    pub fn procsub_ended(&mut self, pid: u32, st: sys::WaitStatus) -> bool {
        if !self.is_procsub(pid) {
            return false;
        }
        for e in &mut self.procsubs {
            if e.1 == pid {
                e.1 = 0;
            }
        }
        self.jobs.save_status(pid, st.code());
        true
    }
}
