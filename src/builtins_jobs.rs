//! Builtins of processes and jobs: `jobs`, `fg`, `bg`, `disown`,
//! `suspend`, `wait`, `kill`, `ulimit`, `times` (`trap` is in
//! [`crate::trap`]).

use crate::jobs::{JobState, ProcState};
use crate::shell::{Exec, Shell, lossy};
use crate::sys::{self, WaitStatus, sig};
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

/// `jobs [-lnprs] [jobspec...]`
pub fn jobs(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let (opts, i) = match short_opts(a, b"lnprsx") {
        Ok(r) => r,
        Err(c) => {
            sh.error(format!("jobs: -{}: invalid option", c as char));
            sh.error("jobs: usage: jobs [-lnprs] [jobspec ...] or jobs -x command [args]");
            return Ok(2);
        }
    };
    sh.update_jobs();
    // `exit`, `jobs`, `exit` still counts as two exits in a row.
    if sh.exit_warned == Some(sh.command_count) {
        sh.exit_warned = Some(sh.command_count + 1);
    }
    let long = opts.contains(&b'l');
    let pids = opts.contains(&b'p');
    let only_changed = opts.contains(&b'n');
    let running = opts.contains(&b'r');
    let stopped = opts.contains(&b's');
    let mut status = 0;
    let ids: Vec<usize> = if i < a.len() {
        let mut v = Vec::new();
        for spec in &a[i..] {
            match sh.find_job("jobs", spec) {
                Some(id) => v.push(id),
                None => status = 1,
            }
        }
        v
    } else {
        sh.jobs.jobs.iter().map(|j| j.id).collect()
    };
    let mut buf = String::new();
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
        } else {
            buf.push_str(&sh.jobs.format(id, long));
        }
        if let Some(j) = sh.jobs.get_mut(id) {
            j.changed = false;
        }
        if state == JobState::Done {
            sh.jobs.remove(id);
        }
    }
    out(buf.as_bytes());
    Ok(status)
}

fn current_or(sh: &mut Shell, who: &str, a: &[Vec<u8>]) -> Option<usize> {
    match a.get(1) {
        Some(spec) if spec != b"--" => sh.find_job(who, spec),
        _ => match a.get(2) {
            Some(spec) => sh.find_job(who, spec),
            None => {
                if sh.jobs.current == 0 {
                    sh.error(format!("{who}: current: no such job"));
                    None
                } else {
                    Some(sh.jobs.current)
                }
            }
        },
    }
}

/// `fg [jobspec]`
pub fn fg(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if !sh.job_control() {
        sh.error("fg: no job control");
        return Ok(1);
    }
    sh.update_jobs();
    let Some(id) = current_or(sh, "fg", a) else {
        return Ok(1);
    };
    if sh.jobs.get(id).is_some_and(|j| j.state() == JobState::Done) {
        sh.error("fg: job has terminated");
        sh.jobs.remove(id);
        return Ok(1);
    }
    Ok(sh.foreground_job(id))
}

/// `bg [jobspec...]`
pub fn bg(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if !sh.job_control() {
        sh.error("bg: no job control");
        return Ok(1);
    }
    sh.update_jobs();
    let specs: Vec<Vec<u8>> = a[1..].iter().filter(|s| *s != b"--").cloned().collect();
    if specs.is_empty() {
        let Some(id) = current_or(sh, "bg", a) else {
            return Ok(1);
        };
        return Ok(sh.background_job(id));
    }
    let mut status = 0;
    for spec in specs {
        match sh.find_job("bg", &spec) {
            Some(id) => {
                if sh.jobs.get(id).is_some_and(|j| j.state() == JobState::Done) {
                    sh.error("bg: job has terminated");
                    status = 1;
                    continue;
                }
                if sh.background_job(id) != 0 {
                    status = 1;
                }
            }
            None => status = 1,
        }
    }
    Ok(status)
}

/// `disown [-h] [-ar] [jobspec... | pid...]`
pub fn disown(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let (opts, i) = match short_opts(a, b"har") {
        Ok(r) => r,
        Err(c) => {
            sh.error(format!("disown: -{}: invalid option", c as char));
            sh.error("disown: usage: disown [-h] [-ar] [jobspec ... | pid ...]");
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
            match sh.find_job("disown", spec) {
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
            sh.error("suspend: usage: suspend [-f]");
            return Ok(2);
        }
    };
    if sh.arg0.first() == Some(&b'-') && !force {
        sh.error("suspend: cannot suspend a login shell");
        return Ok(1);
    }
    if !sh.job_control() && sh.opts.interactive {
        sh.error("suspend: cannot suspend: no job control");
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
        (1..=sig::NSIG).find(|&s| {
            trap::is_pending(s)
                && (self.traps.command(s).is_some()
                    || s == sig::SIGINT && self.traps.sig[s as usize].is_none())
        })
    }

    /// Waits for every process of job `id` to end (or, with `untraced`,
    /// stop), interruptibly.
    fn wait_job(&mut self, id: usize, untraced: bool) -> Waited {
        let flags = if untraced { sys::WAIT_UNTRACED } else { 0 };
        loop {
            let Some(job) = self.jobs.get(id) else {
                return Waited::Status(127);
            };
            let state = job.state();
            if state == JobState::Done || untraced && matches!(state, JobState::Stopped(_)) {
                return Waited::Status(job.status());
            }
            let Some(pid) = job
                .procs
                .iter()
                .find(|p| {
                    p.state == ProcState::Running
                        || !untraced && matches!(p.state, ProcState::Stopped(_))
                })
                .map(|p| p.pid)
            else {
                return Waited::Status(job.status());
            };
            if let Some(s) = self.wait_interrupt() {
                return Waited::Interrupted(128 + s);
            }
            match sys::wait_flags(pid as i32, flags, true) {
                Ok(Some((_, st))) => {
                    self.jobs.update(pid, st);
                }
                Ok(None) => {}
                Err(e) if e.raw_os_error() == oscall::raw::linux::errno::EINTR => {}
                Err(_) => {
                    // Gone without us: count it as failed.
                    self.jobs.update(pid, WaitStatus::Exited(127));
                }
            }
        }
    }
}

/// `wait [-fn] [-p var] [id...]`
pub fn wait(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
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
                                return Ok(2);
                            }
                        }
                    }
                    k = arg.len();
                    continue;
                }
                c => {
                    sh.error(format!("wait: -{}: invalid option", c as char));
                    sh.error("wait: usage: wait [-fn] [-p var] [id ...]");
                    return Ok(2);
                }
            }
            k += 1;
        }
        i += 1;
    }
    if let Some(v) = &pvar {
        let _ = sh.vars.unset(v);
    }
    let untraced = sh.job_control() && !force;
    sh.update_jobs();
    let args = &a[i..];

    if any {
        return wait_any(sh, args, untraced, pvar.as_deref());
    }

    if args.is_empty() {
        let ids: Vec<usize> = sh.jobs.jobs.iter().map(|j| j.id).collect();
        for id in ids {
            match sh.wait_job(id, false) {
                Waited::Interrupted(n) => return Ok(n),
                Waited::Status(_) => {
                    if sh.jobs.get(id).is_some_and(|j| j.state() == JobState::Done) {
                        sh.jobs.remove(id);
                    }
                }
            }
        }
        // And children that are not jobs (process substitutions).
        loop {
            if let Some(s) = sh.wait_interrupt() {
                return Ok(128 + s);
            }
            match sys::wait_flags(-1, 0, true) {
                Ok(Some(_)) => {}
                Err(e) if e.raw_os_error() == oscall::raw::linux::errno::EINTR => {}
                _ => break,
            }
        }
        return Ok(0);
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
                status = 2;
                continue;
            };
            match sh.jobs.find_pid(pid) {
                Some(id) => (id, Some(pid)),
                None => {
                    if let Some(&(_, st)) = sh.jobs.saved.iter().rev().find(|(p, _)| *p == pid) {
                        status = st;
                    } else {
                        sh.error(format!("wait: pid {pid} is not a child of this shell"));
                        status = 127;
                    }
                    continue;
                }
            }
        };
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
                    sh.set_var(v, shown.to_string())?;
                }
                if sh.jobs.get(id).is_some_and(|j| j.state() == JobState::Done) {
                    sh.jobs.remove(id);
                }
            }
        }
    }
    Ok(status)
}

/// `wait -n`: the next job (of `args`, or any) to end.
fn wait_any(sh: &mut Shell, args: &[Vec<u8>], untraced: bool, pvar: Option<&[u8]>) -> Exec {
    let mut ids = Vec::new();
    for arg in args {
        if arg.first() == Some(&b'%') {
            if let Some(id) = sh.find_job("wait", arg) {
                ids.push(id);
            }
        } else if let Some(id) = std::str::from_utf8(arg)
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
            .and_then(|p| sh.jobs.find_pid(p))
        {
            ids.push(id);
        }
    }
    if !args.is_empty() && ids.is_empty() {
        return Ok(127);
    }
    let flags = if untraced { sys::WAIT_UNTRACED } else { 0 };
    loop {
        // A job that is already done, oldest first.
        let done = sh
            .jobs
            .jobs
            .iter()
            .filter(|j| ids.is_empty() || ids.contains(&j.id))
            .find(|j| {
                let st = j.state();
                st == JobState::Done || untraced && matches!(st, JobState::Stopped(_)) && j.changed
            })
            .map(|j| j.id);
        if let Some(id) = done {
            let job = sh.jobs.get(id).expect("job");
            let status = job.status();
            let pid = job.procs.last().map_or(0, |p| p.pid);
            if job.state() == JobState::Done {
                sh.jobs.remove(id);
            } else if let Some(j) = sh.jobs.get_mut(id) {
                j.changed = false;
            }
            if let Some(v) = pvar {
                sh.set_var(v, pid.to_string())?;
            }
            return Ok(status);
        }
        let waiting = sh
            .jobs
            .jobs
            .iter()
            .any(|j| (ids.is_empty() || ids.contains(&j.id)) && j.state() != JobState::Done);
        if !waiting {
            return Ok(127);
        }
        if let Some(s) = sh.wait_interrupt() {
            return Ok(128 + s);
        }
        match sys::wait_flags(-1, flags, true) {
            Ok(Some((pid, st))) => {
                sh.jobs.update(pid, st);
            }
            Ok(None) => {}
            Err(e) if e.raw_os_error() == oscall::raw::linux::errno::EINTR => {}
            Err(_) => return Ok(127),
        }
    }
}

/// `kill [-s sig | -n num | -sig] pid|jobspec...`, `kill -l|-L [sig...]`
pub fn kill(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    const USAGE: &str = "kill: usage: kill [-s sigspec | -n signum | -sigspec] pid | jobspec ... or kill -l [sigspec]";
    let mut signal = sig::SIGTERM;
    let mut i = 1;
    let mut list = false;
    while let Some(arg) = a.get(i) {
        match arg.as_slice() {
            b"--" => {
                i += 1;
                break;
            }
            b"-l" | b"-L" => list = true,
            b"-s" | b"-n" => {
                i += 1;
                let Some(spec) = a.get(i) else {
                    sh.error(format!("kill: {}: option requires an argument", lossy(arg)));
                    sh.error(USAGE);
                    return Ok(2);
                };
                match trap::parse_signal(spec, false).or_else(|| (spec == b"0").then_some(0)) {
                    Some(s) => signal = s,
                    None => {
                        sh.error(format!(
                            "kill: {}: invalid signal specification",
                            lossy(spec)
                        ));
                        return Ok(1);
                    }
                }
            }
            s if s.len() > 1 && s[0] == b'-' => {
                if list {
                    break;
                }
                let spec = &s[1..];
                match trap::parse_signal(spec, false).or_else(|| (spec == b"0").then_some(0)) {
                    Some(n) => signal = n,
                    None => {
                        sh.error(format!(
                            "kill: {}: invalid signal specification",
                            lossy(spec)
                        ));
                        return Ok(1);
                    }
                }
            }
            _ => break,
        }
        i += 1;
    }
    let args = &a[i..];
    if list {
        if args.is_empty() {
            return Ok(out(trap::signal_table().as_bytes()));
        }
        let mut buf = String::new();
        let mut status = 0;
        for arg in args {
            let text = String::from_utf8_lossy(arg);
            if let Ok(mut n) = text.parse::<i32>() {
                if n > 128 {
                    n -= 128;
                }
                match trap::signal_name(n) {
                    Some(name) => buf.push_str(&format!("{name}\n")),
                    None => {
                        sh.error(format!("kill: {text}: invalid signal specification"));
                        status = 1;
                    }
                }
            } else {
                match trap::parse_signal(arg, false) {
                    Some(n) => buf.push_str(&format!("{n}\n")),
                    None => {
                        sh.error(format!("kill: {text}: invalid signal specification"));
                        status = 1;
                    }
                }
            }
        }
        out(buf.as_bytes());
        return Ok(status);
    }
    if args.is_empty() {
        sh.error(USAGE);
        return Ok(2);
    }
    sh.update_jobs();
    let mut status = 0;
    for arg in args {
        let text = String::from_utf8_lossy(arg).into_owned();
        if text.starts_with('%') {
            let Some(id) = sh.find_job("kill", arg) else {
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
            continue;
        }
        let Ok(pid) = text.parse::<i32>() else {
            sh.error(format!(
                "kill: {text}: arguments must be process or job IDs"
            ));
            status = 1;
            continue;
        };
        if let Err(e) = sys::kill(pid, signal) {
            sh.error(format!("kill: ({pid}) - {}", sys::strerror(e)));
            status = 1;
        }
    }
    Ok(status)
}

/// A resource of `ulimit`.
struct Limit {
    opt: u8,
    /// The `RLIMIT_*` number; `None` for the pipe size, which is fixed.
    resource: Option<u32>,
    /// The unit values are counted in, in bytes (or 1).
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
        unit: 512,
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
        unit: 512,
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

/// `ulimit [-SHa] [-Rcdefilmnpqrstuvx [limit]]`
pub fn ulimit(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut soft = false;
    let mut hard = false;
    let mut all = false;
    let mut chosen: Vec<&Limit> = Vec::new();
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
                b'S' => soft = true,
                b'H' => hard = true,
                b'a' => all = true,
                c => match LIMITS.iter().find(|l| l.opt == c) {
                    Some(l) => chosen.push(l),
                    None => {
                        sh.error(format!("ulimit: -{}: invalid option", c as char));
                        sh.error("ulimit: usage: ulimit [-SHabcdefiklmnpqrstuvxPRT] [limit]");
                        return Ok(2);
                    }
                },
            }
        }
        i += 1;
    }
    let value = a.get(i);
    if all {
        chosen = LIMITS.iter().collect();
    }
    if chosen.is_empty() {
        chosen.push(LIMITS.iter().find(|l| l.opt == b'f').expect("-f"));
    }
    let show_hard = hard && !soft;
    let get = |l: &Limit| -> Result<u64, sys::Error> {
        match l.resource {
            None => Ok(4096 / 512 * 512),
            Some(r) => sys::get_rlimit(r).map(|(s, h)| if show_hard { h } else { s }),
        }
    };
    let show = |v: u64, unit: u64| -> String {
        if v == UNLIMITED {
            "unlimited".into()
        } else {
            (v / unit).to_string()
        }
    };

    let Some(value) = value.filter(|_| !all) else {
        let labels = chosen.len() > 1;
        let mut buf = String::new();
        let mut status = 0;
        for l in chosen {
            match get(l) {
                Ok(v) => {
                    if labels {
                        buf.push_str(l.label);
                        buf.push(' ');
                    }
                    buf.push_str(&show(v, l.unit));
                    buf.push('\n');
                }
                Err(e) => {
                    sh.error(format!("ulimit: {}: {}", label_name(l), sys::strerror(e)));
                    status = 1;
                }
            }
        }
        out(buf.as_bytes());
        return Ok(status);
    };

    let mut status = 0;
    for l in chosen {
        let Some(r) = l.resource else {
            sh.error(format!(
                "ulimit: {}: cannot modify limit: Invalid argument",
                label_name(l)
            ));
            status = 1;
            continue;
        };
        let (cur_soft, cur_hard) = match sys::get_rlimit(r) {
            Ok(x) => x,
            Err(e) => {
                sh.error(format!("ulimit: {}: {}", label_name(l), sys::strerror(e)));
                status = 1;
                continue;
            }
        };
        let v = match value.as_slice() {
            b"unlimited" => UNLIMITED,
            b"soft" => cur_soft,
            b"hard" => cur_hard,
            text => match std::str::from_utf8(text)
                .ok()
                .and_then(|t| t.parse::<u64>().ok())
                .and_then(|n| n.checked_mul(l.unit))
            {
                Some(n) => n,
                None => {
                    sh.error(format!("ulimit: {}: invalid number", lossy(text)));
                    return Ok(1);
                }
            },
        };
        let (new_soft, new_hard) = match (soft, hard) {
            (true, false) => (v, cur_hard),
            (false, true) => (cur_soft.min(v), v),
            _ => (v, v),
        };
        if let Err(e) = sys::set_rlimit(r, new_soft, new_hard) {
            sh.error(format!(
                "ulimit: {}: cannot modify limit: {}",
                label_name(l),
                sys::strerror(e)
            ));
            status = 1;
        }
    }
    Ok(status)
}

/// The name of a limit in messages: its label without the unit.
fn label_name(l: &Limit) -> &'static str {
    l.label.split('(').next().unwrap_or(l.label).trim_end()
}

/// `times`
pub fn times(_: &mut Shell, _: &[Vec<u8>]) -> Exec {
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
