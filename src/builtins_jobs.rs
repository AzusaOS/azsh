//! Builtins of processes and jobs: `jobs`, `fg`, `bg`, `disown`,
//! `suspend`, `wait`, `kill`, `ulimit`, `times` (`trap` is in
//! [`crate::trap`]).

use crate::builtins::AssignmentTarget;
use crate::jobs::{JobState, ProcState};
use crate::shell::{Exec, Shell, lossy};
use crate::sys::{self, sig};
use crate::trap;

/// Writes `s` to standard output; 1 when that fails.
pub fn out(s: &[u8]) -> i32 {
    match sys::write_all(1, s) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

/// Splits the leading `-abc` options of `a` (after the name): returns the
/// option letters and the index of the first operand.
fn short_opts(a: &[Vec<u8>], allowed: &[u8]) -> Result<(Vec<u8>, usize), u8> {
    let mut opts = Vec::new();
    let mut i = 1;
    while let Some(arg) = a.get(i) {
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' {
            break;
        }
        for &c in &arg[1..] {
            if !allowed.contains(&c) {
                return Err(c);
            }
            opts.push(c);
        }
        i += 1;
    }
    Ok((opts, i))
}

/// Prints a builtin's usage line, as bash does (without the shell's
/// name).
fn usage(text: &str) {
    let _ = sys::write_all(2, format!("{text}\n").as_bytes());
}

/// `jobs [-lnprs] [jobspec...]`, `jobs -x command [args...]`
pub fn jobs(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut long = false;
    let mut pids = false;
    let mut execute = false;
    let mut only_changed = false;
    let mut running = false;
    let mut stopped = false;
    let mut i = 1;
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
                b'l' => long = true,
                b'p' => pids = true,
                b'n' => only_changed = true,
                b'r' => running = true,
                b's' => stopped = true,
                b'x' => {
                    if long || pids {
                        sh.error("jobs: no other options allowed with `-x'");
                        return Ok(1);
                    }
                    execute = true;
                }
                _ => {
                    sh.error(format!("jobs: -{}: invalid option", c as char));
                    usage("jobs: usage: jobs [-lnprs] [jobspec ...] or jobs -x command [args]");
                    return Ok(2);
                }
            }
        }
        i += 1;
    }
    sh.update_jobs();
    if execute {
        return jobs_execute(sh, &a[i..]);
    }
    // `exit`, `jobs`, `exit` still counts as two exits in a row.
    if sh.exit_warned == Some(sh.command_count.wrapping_sub(1)) {
        sh.exit_warned = Some(sh.command_count);
    }
    let mut status = 0;
    let ids: Vec<usize> = if i < a.len() {
        let mut v = Vec::new();
        for spec in &a[i..] {
            let found = job_spec(sh, "jobs", spec);
            match found {
                Some(id) => v.push(id),
                None => status = 1,
            }
        }
        v
    } else {
        sh.jobs.jobs.iter().map(|j| j.id).collect()
    };
    let mut buf = String::new();
    let mut shown = Vec::new();
    for id in ids {
        let Some(job) = sh.jobs.get(id) else { continue };
        let state = job.state();
        if running && state != JobState::Running
            || stopped && !matches!(state, JobState::Stopped(_))
            || only_changed && !job.changed
        {
            continue;
        }
        if pids {
            buf.push_str(&format!("{}\n", job.leader()));
            continue;
        }
        buf.push_str(&sh.format_job(id, long));
        if let Some(j) = sh.jobs.get_mut(id) {
            j.changed = false;
        }
        shown.push(id);
    }
    out(buf.as_bytes());
    // Jobs reported done are forgotten, once all are listed.
    for id in shown {
        if sh.jobs.get(id).is_some_and(|j| j.state() == JobState::Done) {
            sh.jobs.remove(id);
        }
    }
    Ok(status)
}

/// `jobs -x command args...`: runs the command with each job spec among
/// its words replaced by the job's process group.
fn jobs_execute(sh: &mut Shell, words: &[Vec<u8>]) -> Exec {
    use crate::ast::{Command, SimpleCommand, WordPart};
    if words.is_empty() {
        return Ok(0);
    }
    let mut argv = Vec::with_capacity(words.len());
    for w in words {
        let job = if w.first() == Some(&b'%') {
            // Only an ambiguous spec is reported; others stay words.
            let r = sh.find_job_quiet(w);
            if r.is_none() && sh.find_job_ambiguous(w) {
                sh.find_job("jobs", w);
            }
            r
        } else {
            None
        };
        match job.and_then(|id| sh.jobs.get(id)) {
            Some(j) => argv.push(j.leader().to_string().into_bytes()),
            None => argv.push(w.clone()),
        }
    }
    let cmd = Command::Simple(SimpleCommand {
        assigns: Vec::new(),
        words: argv
            .into_iter()
            .map(|w| vec![WordPart::Quoted(w)])
            .collect(),
        redirects: Vec::new(),
        line: 0,
    });
    sh.run_command(&cmd)
}

/// `jobs`, `fg` and `bg` accept a missing percent sign with a warning.
/// Only `disown` also accepts a bare pid.
fn job_spec(sh: &mut Shell, who: &str, spec: &[u8]) -> Option<usize> {
    let strict = matches!(who, "jobs" | "disown");
    if spec.starts_with(b"%") || (who == "disown" && spec.iter().all(u8::is_ascii_digit)) {
        return if strict {
            sh.find_job_strict(who, spec)
        } else {
            sh.find_job(who, spec)
        };
    }
    sh.error(format!(
        "{who}: warning: {}: job specification requires leading `%'",
        lossy(spec)
    ));
    let prefixed = [b"%".as_slice(), spec].concat();
    let id = sh.find_job_quiet(&prefixed);
    if id.is_none() {
        let ambiguous = sh.find_job_ambiguous(&prefixed);
        if ambiguous {
            sh.find_job(who, &prefixed);
        }
        if !ambiguous || strict {
            sh.error(format!("{who}: {}: no such job", lossy(spec)));
        }
    }
    id
}

/// Resolve and validate before changing the job table or process group.
fn controllable_job(sh: &mut Shell, who: &str, spec: Option<&[u8]>) -> Option<usize> {
    let id = if let Some(spec) = spec {
        job_spec(sh, who, spec)?
    } else if sh.jobs.current != 0 {
        sh.jobs.current
    } else {
        sh.error(format!("{who}: current: no such job"));
        return None;
    };
    let job = sh.jobs.get(id)?;
    if sh.jobs_inherited {
        sh.error(format!("{who}: no current jobs"));
    } else if job.pgid == 0 {
        sh.error(format!("{who}: job {id} started without job control"));
    } else if job.state() == JobState::Done {
        sh.error(format!("{who}: job has terminated"));
        if who == "fg" {
            sh.jobs.remove(id);
        }
    } else {
        return Some(id);
    }
    None
}

fn resume_jobs(sh: &mut Shell, a: &[Vec<u8>], foreground: bool) -> Exec {
    let who = if foreground { "fg" } else { "bg" };
    if !(sh.job_control() || sh.in_comsub && sh.opts.monitor) {
        sh.error(format!("{who}: no job control"));
        return Ok(1);
    }
    let i = match short_opts(a, b"") {
        Ok((_, i)) => i,
        Err(c) => {
            sh.error(format!("{who}: -{}: invalid option", c as char));
            usage(if foreground {
                "fg: usage: fg [job_spec]"
            } else {
                "bg: usage: bg [job_spec ...]"
            });
            return Ok(2);
        }
    };
    sh.update_jobs();
    let specs = &a[i..];
    if foreground || specs.is_empty() {
        let Some(id) = controllable_job(sh, who, specs.first().map(Vec::as_slice)) else {
            return Ok(1);
        };
        return Ok(if foreground {
            sh.foreground_job(id)
        } else {
            sh.background_job(id)
        });
    }
    let mut status = 0;
    for spec in specs {
        if controllable_job(sh, who, Some(spec)).is_none_or(|id| sh.background_job(id) != 0) {
            status = 1;
        }
    }
    Ok(status)
}

/// `fg [jobspec]`
pub fn fg(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    resume_jobs(sh, a, true)
}

/// `bg [jobspec...]`
pub fn bg(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    resume_jobs(sh, a, false)
}

/// `disown [-h] [-ar] [jobspec... | pid...]`
pub fn disown(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let (opts, i) = match short_opts(a, b"har") {
        Ok(r) => r,
        Err(c) => {
            sh.error(format!("disown: -{}: invalid option", c as char));
            usage("disown: usage: disown [-h] [-ar] [jobspec ... | pid ...]");
            return Ok(2);
        }
    };
    sh.update_jobs();
    let nohup = opts.contains(&b'h');
    let all = opts.contains(&b'a');
    let running = opts.contains(&b'r');
    let mut status = 0;
    let ids: Vec<usize> = if i < a.len() {
        let mut v = Vec::new();
        for spec in &a[i..] {
            match job_spec(sh, "disown", spec) {
                Some(id) => v.push(id),
                None => status = 1,
            }
        }
        v
    } else if all || running {
        sh.jobs.jobs.iter().map(|j| j.id).collect()
    } else if sh.jobs.current != 0 {
        vec![sh.jobs.current]
    } else {
        sh.error("disown: current: no such job");
        return Ok(1);
    };
    for id in ids {
        if running
            && sh
                .jobs
                .get(id)
                .is_some_and(|j| j.state() != JobState::Running)
        {
            continue;
        }
        if nohup {
            if let Some(j) = sh.jobs.get_mut(id) {
                j.nohup = true;
            }
        } else {
            sh.jobs.remove(id);
        }
    }
    Ok(status)
}

/// `suspend [-f]`
pub fn suspend(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let force = match short_opts(a, b"f") {
        Ok((o, _)) => !o.is_empty(),
        Err(c) => {
            sh.error(format!("suspend: -{}: invalid option", c as char));
            usage("suspend: usage: suspend [-f]");
            return Ok(2);
        }
    };
    // `-f` stops the shell even without job control, as bash's.
    if !sh.job_control() && !force {
        sh.error("suspend: cannot suspend: no job control");
        return Ok(1);
    }
    if (sh.arg0.first() == Some(&b'-') || sh.shopt.login_shell) && !force {
        sh.error("suspend: cannot suspend a login shell");
        return Ok(1);
    }
    let jc = sh.job_control();
    if jc {
        sh.release_terminal();
    }
    let _ = sys::kill(sys::getpid() as i32, sig::SIGSTOP);
    if jc {
        // Continued: take the terminal again.
        let me = sys::getpid();
        let _ = sys::setpgid(0, me);
        let _ = sys::tcsetpgrp(sh.tty_fd, me);
    }
    Ok(0)
}

/// What a wait for one job or process ended with.
enum Waited {
    /// It ended, or stopped, with this status.
    Status(i32),
    /// A trapped signal came first: 128 plus its number.
    Interrupted(i32),
}

impl Shell {
    /// The signal that interrupts `wait`: one that is trapped, or a
    /// Ctrl-C that ends the shell.
    fn wait_interrupt(&self) -> Option<i32> {
        // Not `SIGCHLD`: its trap runs for the children `wait` reaps.
        (1..=sig::NSIG).find(|&s| {
            s != sig::SIGCHLD
                && trap::is_pending(s)
                && (self.traps.command(s).is_some()
                    || s == sig::SIGINT && self.traps.sig[s as usize].is_none())
        })
    }

    /// Waits until `done` holds, collecting what the children do as it
    /// happens (with `others`, also children that are not jobs). A
    /// trapped signal (or a Ctrl-C that ends the shell) interrupts the
    /// wait: `Err(128 + signal)`. Signals are blocked between the checks
    /// and the sleep, which they end, so none is missed.
    fn wait_until(
        &mut self,
        others: bool,
        mut done: impl FnMut(&Shell) -> bool,
    ) -> Result<(), i32> {
        let old = sys::block_all_signals();
        let chld = sys::SigchldFd::new();
        let r = loop {
            if let Some(s) = self.wait_interrupt() {
                break Err(128 + s);
            }
            self.update_jobs();
            let mut children_left = false;
            if others {
                loop {
                    match sys::wait(-1, true) {
                        Ok(Some((pid, st))) => {
                            self.record_status(pid, st);
                        }
                        Ok(None) => {
                            children_left = true;
                            break;
                        }
                        Err(_) => break,
                    }
                }
            }
            if done(self) && !children_left {
                break Ok(());
            }
            let _ = crate::jobs::sleep_blocked(old, chld.as_ref(), true, None);
        };
        sys::set_sigmask(old);
        r
    }

    /// Waits for every process of job `id` to end (or, with `untraced`,
    /// stop), interruptibly.
    fn wait_job(&mut self, id: usize, untraced: bool) -> Waited {
        let r = self.wait_until(false, |sh| match sh.jobs.get(id) {
            None => true,
            Some(j) => {
                let st = j.state();
                st == JobState::Done || untraced && matches!(st, JobState::Stopped(_))
            }
        });
        if let Err(n) = r {
            return Waited::Interrupted(n);
        }
        match self.jobs.get(id) {
            Some(j) => Waited::Status(j.status()),
            None => Waited::Status(127),
        }
    }
}

/// `wait [-fn] [-p var] [id...]`
pub fn wait(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let r = wait_for(sh, a);
    // Jobs it found killed are reported at its line.
    if !sh.killed_reports.is_empty() {
        sh.show_killed_reports();
    }
    r
}

fn wait_for(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut any = false;
    let mut force = false;
    let mut pvar: Option<Vec<u8>> = None;
    let mut i = 1;
    while let Some(arg) = a.get(i) {
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' {
            break;
        }
        let mut k = 1;
        while k < arg.len() {
            match arg[k] {
                b'n' => any = true,
                b'f' => force = true,
                b'p' => {
                    let rest = &arg[k + 1..];
                    if !rest.is_empty() {
                        pvar = Some(rest.to_vec());
                    } else {
                        i += 1;
                        match a.get(i) {
                            Some(v) => pvar = Some(v.clone()),
                            None => {
                                sh.error("wait: -p: option requires an argument");
                                usage("wait: usage: wait [-fn] [-p var] [id ...]");
                                return Ok(2);
                            }
                        }
                    }
                    k = arg.len();
                    continue;
                }
                c => {
                    sh.error(format!("wait: -{}: invalid option", c as char));
                    usage("wait: usage: wait [-fn] [-p var] [id ...]");
                    return Ok(2);
                }
            }
            k += 1;
        }
        i += 1;
    }
    let pvar = if let Some(v) = &pvar {
        let Some(target) = AssignmentTarget::parse(sh, v) else {
            sh.error(format!("wait: `{}': not a valid identifier", lossy(v)));
            return Ok(1);
        };
        // Only a plain variable is cleared up front. An array subscript
        // is evaluated once, when the completed pid is available.
        if matches!(target, AssignmentTarget::Variable(_)) && sh.vars.unset(v).is_err() {
            sh.error(format!(
                "wait: {}: cannot unset: readonly variable",
                lossy(v)
            ));
            return Ok(1);
        }
        Some(target)
    } else {
        None
    };
    if let Some(st) = wait_inherited(sh, any, &a[i..], pvar.as_ref()) {
        return st;
    }
    // The parent's jobs are not this child's to wait for.
    sh.forget_inherited_jobs();
    let untraced = sh.job_control() && !force;
    sh.update_jobs();
    let args = &a[i..];

    if any {
        return wait_any(sh, args, untraced, pvar.as_ref());
    }

    if args.is_empty() {
        // Every running job, and children that are not jobs (process
        // substitutions); stopped jobs are not waited for (with job
        // control, as bash, which says so).
        let mut stopped = false;
        if untraced {
            for j in &sh.jobs.jobs {
                if matches!(j.state(), JobState::Stopped(_)) {
                    sh.error(format!(
                        "wait: warning: job {}[{}] stopped",
                        j.id,
                        j.leader()
                    ));
                    stopped = true;
                }
            }
        }
        let r = sh.wait_until(!stopped, |sh| {
            sh.jobs.jobs.iter().all(|j| j.state() != JobState::Running)
        });
        sh.forget_done();
        if r.is_ok() && !stopped {
            sh.jobs.saved.clear();
        }
        return Ok(r.err().unwrap_or(0));
    }

    let mut status = 0;
    for arg in args {
        let (id, pid) = if arg.first() == Some(&b'%') {
            match sh.find_job("wait", arg) {
                Some(id) => (id, None),
                None => {
                    status = 127;
                    continue;
                }
            }
        } else {
            let Some(pid) = std::str::from_utf8(arg)
                .ok()
                .and_then(|s| s.parse::<u32>().ok())
            else {
                sh.error(format!(
                    "wait: `{}': not a pid or valid job spec",
                    lossy(arg)
                ));
                status = 1;
                continue;
            };
            match sh.jobs.find_pid(pid) {
                Some(id) => (id, Some(pid)),
                None => {
                    if sh.jobs.substitutions.contains(&pid)
                        && let Err(n) =
                            sh.wait_until(false, |sh| !sh.jobs.substitutions.contains(&pid))
                    {
                        return Ok(n);
                    }
                    if let Some(&(_, st)) = sh.jobs.saved.iter().rev().find(|(p, _)| *p == pid) {
                        status = st;
                        if let Some(v) = &pvar {
                            v.assign(sh, "wait", pid.to_string().into_bytes())?;
                        }
                    } else {
                        sh.error(format!("wait: pid {pid} is not a child of this shell"));
                        status = 127;
                    }
                    continue;
                }
            }
        };
        if untraced
            && pid.is_none()
            && let Some(JobState::Stopped(s)) = sh.jobs.get(id).map(|j| j.state())
        {
            sh.error(format!("warning: wait_for_job: job {id} is stopped"));
            status = 128 + s;
            continue;
        }
        match sh.wait_job(id, untraced) {
            Waited::Interrupted(n) => return Ok(n),
            Waited::Status(st) => {
                status = st;
                if let (Some(pid), Some(job)) = (pid, sh.jobs.get(id)) {
                    // `wait PID`: that process's status.
                    if let Some(p) = job.procs.iter().find(|p| p.pid == pid)
                        && let ProcState::Done(ws) = p.state
                    {
                        status = ws.code();
                    }
                }
                if let Some(v) = &pvar
                    && let Some(job) = sh.jobs.get(id)
                {
                    let shown = pid.unwrap_or_else(|| job.procs.last().map_or(0, |p| p.pid));
                    v.assign(sh, "wait", shown.to_string().into_bytes())?;
                }
                if sh.jobs.get(id).is_some_and(|j| j.state() == JobState::Done)
                    && let Some(job) = sh.jobs.remove(id)
                    && let Some(p) = job.procs.last()
                {
                    sh.jobs.waited.push(p.pid);
                    if sh.jobs.waited.len() > 4096 {
                        sh.jobs.waited.remove(0);
                    }
                }
            }
        }
    }
    Ok(status)
}

/// `wait` in a command substitution, with the parent's jobs still
/// listed: bash takes them for its own, finds that they are not, and
/// forgets them. Without ids, it says so of the first; `wait -n` succeeds
/// (with that job's last pid for `-p`); a job spec gives -1.
fn wait_inherited(
    sh: &mut Shell,
    any: bool,
    args: &[Vec<u8>],
    pvar: Option<&AssignmentTarget<'_>>,
) -> Option<Exec> {
    if !sh.jobs_inherited || !sh.in_comsub {
        return None;
    }
    let first = sh
        .jobs
        .jobs
        .iter()
        .find(|j| j.state() == JobState::Running)
        .and_then(|j| j.procs.last())
        .map(|p| p.pid)?;
    let status = if any {
        if let Some(v) = pvar
            && let Err(f) = v.assign(sh, "wait", first.to_string().into_bytes())
        {
            return Some(Err(f));
        }
        0
    } else if args.is_empty() {
        sh.error(format!("wait: pid {first} is not a child of this shell"));
        0
    } else if args
        .iter()
        .any(|a| a.first() == Some(&b'%') && sh.find_job_quiet(a).is_some())
    {
        -1
    } else {
        return None;
    };
    sh.forget_inherited_jobs();
    Some(Ok(status))
}

/// `wait -n`: the next job (of `args`, or any) to end.
fn wait_any(
    sh: &mut Shell,
    args: &[Vec<u8>],
    untraced: bool,
    pvar: Option<&AssignmentTarget<'_>>,
) -> Exec {
    let mut ids = Vec::new();
    let mut substitutions = Vec::new();
    if args.is_empty() {
        substitutions.clone_from(&sh.jobs.substitutions);
    }
    for arg in args {
        if arg.first() == Some(&b'%') {
            if let Some(id) = sh.find_job_strict("wait", arg) {
                ids.push(id);
            }
            continue;
        }
        if !arg.first().is_some_and(u8::is_ascii_digit) {
            sh.error(format!(
                "wait: warning: {}: job specification requires leading `%'",
                lossy(arg)
            ));
        }
        let pid = std::str::from_utf8(arg)
            .ok()
            .and_then(|s| s.parse::<u32>().ok());
        match pid.and_then(|p| sh.jobs.find_pid(p)) {
            Some(id) => ids.push(id),
            None => {
                if let Some(p) = pid
                    && sh.jobs.substitutions.contains(&p)
                {
                    substitutions.push(p);
                    continue;
                }
                // Already waited for: its status, at once.
                if let Some(p) = pid
                    && !sh.jobs.waited.contains(&p)
                    && let Some(&(_, st)) = sh.jobs.saved.iter().rev().find(|&&(q, _)| q == p)
                {
                    if let Some(v) = pvar {
                        v.assign(sh, "wait", p.to_string().into_bytes())?;
                    }
                    return Ok(st);
                }
                sh.error(format!(
                    "wait: `{}': not a pid or valid job spec",
                    lossy(arg)
                ));
            }
        }
    }
    if !args.is_empty() && ids.is_empty() && substitutions.is_empty() {
        return Ok(127);
    }
    let wanted = |id: usize| args.is_empty() || ids.contains(&id);
    // A job that is done (or newly stopped), oldest first.
    let finished = |sh: &Shell| {
        sh.jobs
            .jobs
            .iter()
            .filter(|j| wanted(j.id))
            .find(|j| {
                let st = j.state();
                st == JobState::Done || untraced && matches!(st, JobState::Stopped(_)) && j.changed
            })
            .map(|j| j.id)
    };
    let waiting = |sh: &Shell| {
        sh.jobs
            .jobs
            .iter()
            .any(|j| wanted(j.id) && j.state() == JobState::Running)
    };
    let completed_substitution = |sh: &Shell| {
        substitutions
            .iter()
            .copied()
            .find(|p| !sh.jobs.substitutions.contains(p))
    };
    if let Err(n) = sh.wait_until(false, |sh| {
        finished(sh).is_some()
            || completed_substitution(sh).is_some()
            || (substitutions.is_empty() && !waiting(sh))
    }) {
        return Ok(n);
    }
    let Some(id) = finished(sh) else {
        if let Some(pid) = completed_substitution(sh)
            && let Some(&(_, st)) = sh.jobs.saved.iter().rev().find(|(p, _)| *p == pid)
        {
            if let Some(v) = pvar {
                v.assign(sh, "wait", pid.to_string().into_bytes())?;
            }
            return Ok(st);
        }
        return Ok(127);
    };
    let job = sh.jobs.get(id).expect("job");
    let status = job.status();
    let pid = job.procs.last().map_or(0, |p| p.pid);
    if job.state() == JobState::Done {
        sh.jobs.remove(id);
    } else if let Some(j) = sh.jobs.get_mut(id) {
        j.changed = false;
    }
    if let Some(v) = pvar {
        v.assign(sh, "wait", pid.to_string().into_bytes())?;
    }
    Ok(status)
}

/// The signal `spec` names for `kill`: a name, a number, or `0`.
fn kill_signal(spec: &[u8]) -> Option<i32> {
    if spec == b"0" {
        return Some(0);
    }
    trap::parse_signal(spec, false)
}

/// `kill [-s sig | -n num | -sig] pid|jobspec...`, `kill -l|-L [sig...]`
pub fn kill(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    const USAGE: &str = "kill: usage: kill [-s sigspec | -n signum | -sigspec] pid | jobspec ... or kill -l [sigspec]";
    // As bash parses it: options until a word that is not one; only the
    // first `-SIG` is a signal (a later `-N` is a process group).
    let mut signal = Some(sig::SIGTERM);
    let mut spec_text: Vec<u8> = Vec::new();
    let mut saw_signal = false;
    let mut list = false;
    let mut i = 1;
    while let Some(arg) = a.get(i) {
        let w = arg.as_slice();
        let spec: &[u8] = match w {
            b"-l" | b"-L" => {
                list = true;
                i += 1;
                continue;
            }
            b"-s" | b"-n" => {
                i += 1;
                match a.get(i) {
                    Some(sp) => sp,
                    None => {
                        sh.error(format!("kill: {}: option requires an argument", lossy(w)));
                        return Ok(1);
                    }
                }
            }
            b"--" => {
                i += 1;
                break;
            }
            b"-?" => {
                usage(USAGE);
                return Ok(2);
            }
            _ if w.len() > 2 && w.starts_with(b"-s") && w[2].is_ascii_alphabetic() => &w[2..],
            _ if w.len() > 2 && w.starts_with(b"-n") && w[2].is_ascii_digit() => &w[2..],
            _ if w.len() > 1 && w[0] == b'-' && !saw_signal => &w[1..],
            _ => break,
        };
        signal = kill_signal(spec);
        spec_text = spec.to_vec();
        saw_signal = true;
        i += 1;
    }
    let args = &a[i..];
    if list {
        return Ok(list_signals(sh, args));
    }
    // bash reports a bad signal before a missing pid.
    let Some(signal) = signal else {
        sh.error(format!(
            "kill: {}: invalid signal specification",
            lossy(&spec_text)
        ));
        return Ok(1);
    };
    if args.is_empty() {
        usage(USAGE);
        return Ok(2);
    }
    sh.update_jobs();
    let mut status = 0;
    // Stopped jobs signalled: shown again, as bash does.
    let mut renotify: Vec<usize> = Vec::new();
    for arg in args {
        let text = String::from_utf8_lossy(arg).into_owned();
        if text.starts_with('%') {
            // In a pipeline, the parent's jobs are listed, not killed.
            let inherited = sh.jobs_inherited && !sh.in_comsub;
            let Some(id) = (if inherited {
                sh.error(format!("kill: {text}: no such job"));
                None
            } else {
                sh.find_job("kill", arg)
            }) else {
                status = 1;
                continue;
            };
            let job = sh.jobs.get(id).expect("job");
            let stopped = matches!(job.state(), JobState::Stopped(_));
            if let Err(e) = job.signal(signal) {
                sh.error(format!("kill: ({}) - {}", job.leader(), sys::strerror(e)));
                status = 1;
            } else if stopped && (signal == sig::SIGTERM || signal == sig::SIGHUP) {
                let _ = job.signal(sig::SIGCONT);
            }
            if stopped && signal == sig::SIGCONT {
                // Continued: a running background job now (without waiting
                // to hear it from the system, as bash).
                if let Some(j) = sh.jobs.get_mut(id) {
                    j.background = true;
                    for p in &mut j.procs {
                        if matches!(p.state, ProcState::Stopped(_)) {
                            p.state = ProcState::Running;
                        }
                    }
                }
            } else if stopped && !renotify.contains(&id) {
                renotify.push(id);
            }
            continue;
        }
        let pid = text
            .strip_prefix('-')
            .unwrap_or(&text)
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| text.parse::<i32>().ok())
            .flatten();
        let Some(pid) = pid else {
            sh.error(format!("kill: `{text}': not a pid or valid job spec"));
            status = 1;
            continue;
        };
        if let Err(e) = sys::kill(pid, signal) {
            sh.error(format!("kill: ({pid}) - {}", sys::strerror(e)));
            status = 1;
        }
    }
    if sh.reports_jobs() {
        sh.job_notes.extend(renotify);
    }
    Ok(status)
}

/// `kill -l [sig...]`: the table, or each signal's name or number,
/// written as it goes (errors interleave as in bash).
fn list_signals(sh: &mut Shell, args: &[Vec<u8>]) -> i32 {
    if args.is_empty() {
        return out(trap::signal_table().as_bytes());
    }
    let mut status = 0;
    for arg in args {
        let text = String::from_utf8_lossy(arg);
        let shown = if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
            // An exit status names the signal that caused it.
            match text.parse::<i32>() {
                Ok(n) if n > 128 && n - 128 <= sig::NSIG => trap::signal_name(n - 128),
                Ok(n) if n <= sig::NSIG => trap::signal_name(n),
                _ => None,
            }
            // Signals without a name (32, 33) print nothing.
            .map(|name| if name.is_empty() { name } else { name + "\n" })
        } else {
            match text.to_ascii_uppercase().as_str() {
                "DEBUG" => Some(sig::NSIG + 1),
                "ERR" => Some(sig::NSIG + 2),
                "RETURN" => Some(sig::NSIG + 3),
                _ => trap::parse_signal(arg, true),
            }
            .map(|n| format!("{n}\n"))
        };
        match shown {
            Some(line) => {
                if out(line.as_bytes()) != 0 {
                    status = 1;
                }
            }
            None => {
                sh.error(format!("kill: {text}: invalid signal specification"));
                status = 1;
            }
        }
    }
    status
}

/// A resource of `ulimit`.
struct Limit {
    opt: u8,
    /// The `RLIMIT_*` number; `None` for the pipe size, which is fixed.
    resource: Option<u32>,
    /// The unit values are counted in, in bytes (or 1); 0 for blocks
    /// (1024 bytes, 512 in POSIX mode, as bash).
    unit: u64,
    label: &'static str,
}

const LIMITS: &[Limit] = &[
    Limit {
        opt: b'R',
        resource: Some(15),
        unit: 1,
        label: "real-time non-blocking time  (microseconds, -R)",
    },
    Limit {
        opt: b'c',
        resource: Some(4),
        unit: 0,
        label: "core file size              (blocks, -c)",
    },
    Limit {
        opt: b'd',
        resource: Some(2),
        unit: 1024,
        label: "data seg size               (kbytes, -d)",
    },
    Limit {
        opt: b'e',
        resource: Some(13),
        unit: 1,
        label: "scheduling priority                 (-e)",
    },
    Limit {
        opt: b'f',
        resource: Some(1),
        unit: 0,
        label: "file size                   (blocks, -f)",
    },
    Limit {
        opt: b'i',
        resource: Some(11),
        unit: 1,
        label: "pending signals                     (-i)",
    },
    Limit {
        opt: b'l',
        resource: Some(8),
        unit: 1024,
        label: "max locked memory           (kbytes, -l)",
    },
    Limit {
        opt: b'm',
        resource: Some(5),
        unit: 1024,
        label: "max memory size             (kbytes, -m)",
    },
    Limit {
        opt: b'n',
        resource: Some(7),
        unit: 1,
        label: "open files                          (-n)",
    },
    Limit {
        opt: b'p',
        resource: None,
        unit: 512,
        label: "pipe size                (512 bytes, -p)",
    },
    Limit {
        opt: b'q',
        resource: Some(12),
        unit: 1,
        label: "POSIX message queues         (bytes, -q)",
    },
    Limit {
        opt: b'r',
        resource: Some(14),
        unit: 1,
        label: "real-time priority                  (-r)",
    },
    Limit {
        opt: b's',
        resource: Some(3),
        unit: 1024,
        label: "stack size                  (kbytes, -s)",
    },
    Limit {
        opt: b't',
        resource: Some(0),
        unit: 1,
        label: "cpu time                   (seconds, -t)",
    },
    Limit {
        opt: b'u',
        resource: Some(6),
        unit: 1,
        label: "max user processes                  (-u)",
    },
    Limit {
        opt: b'v',
        resource: Some(9),
        unit: 1024,
        label: "virtual memory              (kbytes, -v)",
    },
    Limit {
        opt: b'x',
        resource: Some(10),
        unit: 1,
        label: "file locks                          (-x)",
    },
];

const UNLIMITED: u64 = u64::MAX;

/// `ulimit [-SHa] [-Rcdefilmnpqrstuvx [limit]]`, as bash parses it: each
/// resource option takes the word after it as its value unless that word
/// starts with `-` (`-n 100 -c` sets one and shows the other), and the
/// first failure stops it.
pub fn ulimit(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    const USAGE: &str = "ulimit: usage: ulimit [-SHabcdefiklmnpqrstuvxPRT] [limit]";
    let mut soft = false;
    let mut hard = false;
    let mut all = false;
    let mut cmds: Vec<(&Limit, Option<Vec<u8>>)> = Vec::new();
    let mut i = 1;
    'words: while let Some(arg) = a.get(i) {
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' {
            break;
        }
        i += 1;
        for (k, &c) in arg.iter().enumerate().skip(1) {
            match c {
                b'S' => soft = true,
                b'H' => hard = true,
                b'a' => all = true,
                c => match LIMITS.iter().find(|l| l.opt == c) {
                    Some(l) => {
                        // An optional value: the rest of the word, or the
                        // next word unless it looks like an option.
                        let value = if k + 1 < arg.len() {
                            Some(arg[k + 1..].to_vec())
                        } else {
                            match a.get(i) {
                                Some(w) if w.first() != Some(&b'-') => {
                                    i += 1;
                                    Some(w.clone())
                                }
                                _ => None,
                            }
                        };
                        let attached = k + 1 < arg.len();
                        cmds.push((l, value));
                        if attached {
                            continue 'words;
                        }
                    }
                    None => {
                        sh.error(format!("ulimit: -{}: invalid option", c as char));
                        crate::builtins::usage(USAGE);
                        return Ok(2);
                    }
                },
            }
        }
    }
    let mut operands = a[i.min(a.len())..].iter();
    let show_hard = hard && !soft;
    let posix = sh.opts.posix;
    let unit = |l: &Limit| match l.unit {
        0 if posix => 512,
        0 => 1024,
        u => u,
    };
    let get = |l: &Limit| -> Result<u64, sys::Error> {
        match l.resource {
            None => Ok(4096 / 512 * 512),
            Some(r) => sys::get_rlimit(r).map(|(s, h)| if show_hard { h } else { s }),
        }
    };
    let show = |l: &Limit, v: u64| -> String {
        if v == UNLIMITED {
            "unlimited".into()
        } else {
            (v / unit(l)).to_string()
        }
    };
    if all {
        let mut buf = String::new();
        let mut status = 0;
        for l in LIMITS {
            match get(l) {
                Ok(v) => buf.push_str(&format!("{} {}\n", l.label, show(l, v))),
                Err(e) => {
                    sh.error(format!(
                        "ulimit: {}: cannot get limit: {}",
                        label_name(l),
                        sys::strerror(e)
                    ));
                    status = 1;
                }
            }
        }
        out(buf.as_bytes());
        return Ok(status);
    }
    if cmds.is_empty() {
        // `ulimit [limit]` is `ulimit -f [limit]`.
        let f = LIMITS.iter().find(|l| l.opt == b'f').expect("-f");
        cmds.push((f, operands.next().cloned()));
    } else if let Some((_, value @ None)) = cmds.last_mut() {
        // An operand is the value of the last option without one.
        *value = operands.next().cloned();
    }
    let labels = cmds.len() > 1;
    for (l, value) in cmds {
        let Some(value) = value else {
            match get(l) {
                Ok(v) => {
                    let line = if labels {
                        format!("{} {}\n", l.label, show(l, v))
                    } else {
                        format!("{}\n", show(l, v))
                    };
                    out(line.as_bytes());
                }
                Err(e) => {
                    sh.error(format!(
                        "ulimit: {}: cannot get limit: {}",
                        label_name(l),
                        sys::strerror(e)
                    ));
                    return Ok(1);
                }
            }
            continue;
        };
        let Some(r) = l.resource else {
            sh.error(format!(
                "ulimit: {}: cannot modify limit: Invalid argument",
                label_name(l)
            ));
            return Ok(1);
        };
        let (cur_soft, cur_hard) = match sys::get_rlimit(r) {
            Ok(x) => x,
            Err(e) => {
                sh.error(format!(
                    "ulimit: {}: cannot get limit: {}",
                    label_name(l),
                    sys::strerror(e)
                ));
                return Ok(1);
            }
        };
        let v = match value.as_slice() {
            b"unlimited" => UNLIMITED,
            b"soft" => cur_soft,
            b"hard" => cur_hard,
            text if !text.is_empty() && text.iter().all(u8::is_ascii_digit) => {
                match std::str::from_utf8(text)
                    .ok()
                    .and_then(|t| t.parse::<u64>().ok())
                    .and_then(|n| n.checked_mul(unit(l)))
                    .filter(|&n| n != UNLIMITED)
                {
                    Some(n) => n,
                    None => {
                        sh.error(format!("ulimit: {}: limit out of range", lossy(text)));
                        return Ok(1);
                    }
                }
            }
            text => {
                let kind = match text {
                    [b'0', b'x' | b'X', ..] => "hex number",
                    [b'0', d, ..] if d.is_ascii_digit() => "octal number",
                    _ => "number",
                };
                sh.error(format!("ulimit: {}: invalid {kind}", lossy(text)));
                return Ok(1);
            }
        };
        let (new_soft, new_hard) = match (soft, hard) {
            (true, false) => (v, cur_hard),
            (false, true) => (cur_soft, v),
            _ => (v, v),
        };
        if let Err(e) = sys::set_rlimit(r, new_soft, new_hard) {
            sh.error(format!(
                "ulimit: {}: cannot modify limit: {}",
                label_name(l),
                sys::strerror(e)
            ));
            return Ok(1);
        }
    }
    Ok(0)
}

/// The name of a limit in messages: its label without the unit.
fn label_name(l: &Limit) -> &'static str {
    l.label.split('(').next().unwrap_or(l.label).trim_end()
}

/// `times`
pub fn times(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    // No options; operands are ignored, as in bash.
    if let Some(o) = a.get(1)
        && o.len() > 1
        && o[0] == b'-'
        && o != b"--"
    {
        sh.error(format!("times: -{}: invalid option", o[1] as char));
        usage("times: usage: times");
        return Ok(2);
    }
    let fmt = |us: u64| {
        let ms = us / 1000;
        format!("{}m{}.{:03}s", ms / 60_000, ms / 1000 % 60, ms % 1000)
    };
    let (u, s) = sys::cpu_times(false);
    let (cu, cs) = sys::cpu_times(true);
    Ok(out(format!(
        "{} {}\n{} {}\n",
        fmt(u),
        fmt(s),
        fmt(cu),
        fmt(cs)
    )
    .as_bytes()))
}
