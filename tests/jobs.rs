//! Jobs, signals and traps: scripts run with `azsh -c`, and job control
//! driven through a pseudo-terminal (skipped when none can be opened).

use std::process::{Command, Stdio};

fn run(script: &str) -> (String, String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .args(["--system-path", "-c", script])
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .expect("start azsh");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

fn out(script: &str) -> String {
    run(script).0
}

#[test]
fn trap_listing() {
    assert_eq!(
        out(r#"trap "echo hi" INT TERM; trap "" QUIT; trap -p; trap -p INT"#),
        "trap -- 'echo hi' SIGINT\ntrap -- '' SIGQUIT\ntrap -- 'echo hi' SIGTERM\n\
         trap -- 'echo hi' SIGINT\n"
    );
    assert_eq!(out("trap 'echo x' 1 sigint; trap 1 2; trap"), "");
    assert_eq!(out("trap 'a' EXIT; trap - EXIT; trap"), "");
    let (_, err, st) = run("trap x BAR");
    assert_eq!(st, 1);
    assert!(err.contains("BAR: invalid signal specification"), "{err}");
    let table = out("trap -l");
    assert!(table.starts_with(" 1) SIGHUP\t 2) SIGINT\t"), "{table}");
    assert!(table.contains("34) SIGRTMIN\t35) SIGRTMIN+1"), "{table}");
    assert!(table.ends_with("64) SIGRTMAX\t\n"), "{table}");
    // A subshell shows the traps of its parent until it sets one.
    assert_eq!(
        out("trap 'echo a' USR1; x=$(trap); echo \"$x\""),
        "trap -- 'echo a' SIGUSR1\n"
    );
}

#[test]
fn signal_traps_run_between_commands() {
    assert_eq!(
        out("trap 'echo got $?' USR1; false; kill -USR1 $$; echo after $?"),
        "got 0\nafter 0\n"
    );
    // A trapped signal interrupts `wait`, which returns 128 + signal.
    assert_eq!(
        out("trap 'echo T' USR2; sleep 3 & (sleep 0.2; kill -USR2 $$) & wait %1; echo $?; kill %1"),
        "T\n140\n"
    );
    // Ignored signals stay ignored in subshells; trapped ones are reset.
    assert_eq!(out("trap '' USR1; (kill -USR1 $$; echo alive)"), "alive\n");
    let (o, _, st) =
        run("trap 'echo no' TERM; sh -c 'kill -TERM $PPID; sleep 1'; (kill -TERM $$); echo after");
    assert_eq!((o.as_str(), st), ("no\nno\nafter\n", 0));
    // An untrapped signal ends the shell, with 128 + n.
    let (o, _, st) = run("kill -TERM $$; echo no");
    assert_eq!((o.as_str(), st), ("", -1));
}

#[test]
fn exit_trap() {
    assert_eq!(out("trap 'echo e $?' EXIT; f() { exit 4; }; f"), "e 4\n");
    assert_eq!(
        out("trap 'echo e' EXIT; (trap 'echo sub' EXIT; true); echo x"),
        "sub\nx\ne\n"
    );
    let (o, _, st) = run("trap 'echo bye' EXIT; kill -TERM $$");
    assert_eq!((o.as_str(), st), ("bye\n", -1));
}

#[test]
fn err_debug_return_traps() {
    assert_eq!(
        out(
            "trap 'echo ERR $?' ERR; false; true; ! false; false || true; if false; then :; fi; echo end"
        ),
        "ERR 1\nend\n"
    );
    assert_eq!(
        out("trap 'echo ERR' ERR; f() { false; echo in; }; f; set -E; f"),
        "in\nERR\nin\n"
    );
    assert_eq!(
        out("trap 'echo D $BASH_COMMAND' DEBUG; echo a; trap - DEBUG; echo b"),
        "D echo a\na\nD trap - DEBUG\nb\n"
    );
    assert_eq!(
        out("g() { trap 'echo RET $?' RETURN; return 3; }; g; echo g=$?"),
        "RET 3\ng=3\n"
    );
    // set -e: the ERR trap runs before the shell exits.
    let (o, _, st) = run("set -e; trap 'echo err' ERR; false; echo no");
    assert_eq!((o.as_str(), st), ("err\n", 1));
}

#[test]
fn pipestatus() {
    assert_eq!(out("false | true | (exit 4); echo $PIPESTATUS $?"), "1 4\n");
    assert_eq!(
        out("{ false | true; }; echo $PIPESTATUS; x=$(false); echo $PIPESTATUS"),
        "1\n1\n"
    );
    assert_eq!(
        out("true | false; echo $?; set -o pipefail; false | true; echo $?"),
        "1\n1\n"
    );
}

#[test]
fn jobs_listing() {
    assert_eq!(
        out("sleep 1 & sleep 2 & jobs; kill %1 %2"),
        "[1]-  Running                    sleep 1 &\n[2]+  Running                    sleep 2 &\n"
    );
    assert_eq!(
        out("true & false & (exit 3) & sleep 5 & kill %4; sleep 0.3; jobs; echo -; jobs"),
        "[1]   Done                       true\n[2]   Exit 1                     false\n\
         [3]-  Exit 3                     ( exit 3 )\n[4]+  Terminated                 sleep 5\n-\n"
    );
    let o = out("sleep 1 | cat & jobs -l; kill %1");
    let lines: Vec<&str> = o.lines().collect();
    assert_eq!(lines.len(), 2, "{o}");
    assert!(
        lines[0].starts_with("[1]+ ") && lines[0].ends_with(" Running                    sleep 1"),
        "{o}"
    );
    assert!(
        lines[1].starts_with("     ") && lines[1].ends_with("                          | cat &"),
        "{o}"
    );
    let (o, e, st) = run("sleep 1 & jobs %sl; jobs %xx; echo $?; disown %1; jobs; kill $!");
    assert_eq!(o, "[1]+  Running                    sleep 1 &\n1\n");
    assert!(e.contains("jobs: %xx: no such job"), "{e}");
    assert_eq!(st, 0);
    let (_, e, st) = run("fg");
    assert!(e.contains("fg: no job control"), "{e}");
    assert_eq!(st, 1);
}

#[test]
fn wait_statuses() {
    assert_eq!(
        out(
            "sleep 0.3 & (sleep 0.1; exit 7) & p=$!; wait -n; echo $?; wait -n -p w; echo $?; wait $p; echo $?"
        ),
        "7\n0\n7\n"
    );
    assert_eq!(out("sleep 3 & kill %1; wait %1; echo $?"), "143\n");
    let (o, e, _) = run("wait 99999; echo $?; wait %3; echo $?");
    assert_eq!(o, "127\n127\n");
    assert!(e.contains("pid 99999 is not a child of this shell"), "{e}");
    assert!(e.contains("wait: %3: no such job"), "{e}");
    assert_eq!(out("(exit 5) & (exit 6) & wait; echo $?"), "0\n");
}

#[test]
fn kill_builtin() {
    assert_eq!(out("kill -l 9 SIGKILL 137 term"), "KILL\n9\nKILL\n15\n");
    assert!(out("kill -l").starts_with(" 1) SIGHUP\t"));
    assert_eq!(
        out("kill -0 $$; echo $?; kill -n 0 $$; echo $?; kill -s 0 $$; echo $?"),
        "0\n0\n0\n"
    );
    let (o, e, _) =
        run("kill -0 999999; echo $?; kill abc; echo $?; kill -s FOO $$; echo $?; kill; echo $?");
    assert_eq!(o, "1\n1\n1\n2\n");
    assert!(e.contains("kill: (999999) - No such process"), "{e}");
    assert!(
        e.contains("kill: `abc': not a pid or valid job spec"),
        "{e}"
    );
    assert!(e.contains("FOO: invalid signal specification"), "{e}");
    assert_eq!(out("sleep 5 & kill -s KILL %1; wait %1; echo $?"), "137\n");
}

#[test]
fn ulimit_and_times() {
    let n = out("ulimit -n");
    assert!(n.trim().parse::<u64>().is_ok() || n == "unlimited\n", "{n}");
    assert_eq!(out("ulimit -Sn 64; ulimit -n"), "64\n");
    assert_eq!(
        out("ulimit -Hn 100; ulimit -Hn; ulimit -n 200; echo $?")
            .lines()
            .next(),
        Some("100")
    );
    let all = out("ulimit -a");
    assert!(
        all.contains("open files                          (-n) "),
        "{all}"
    );
    assert!(
        all.contains("core file size              (blocks, -c) "),
        "{all}"
    );
    assert_eq!(all.lines().count(), 17, "{all}");
    let (_, e, st) = run("ulimit -n abc");
    assert_eq!(st, 1);
    assert!(e.contains("ulimit: abc: invalid number"), "{e}");
    let t = out("times");
    let shape: String = t
        .chars()
        .map(|c| if c.is_ascii_digit() { 'N' } else { c })
        .collect();
    assert!(
        shape
            .lines()
            .all(|l| l.starts_with("Nm") && l.contains("s Nm") && l.ends_with('s')),
        "{t}"
    );
}

#[test]
fn exec_options() {
    assert_eq!(out("exec -a foo sh -c 'echo $0'"), "foo\n");
    assert_eq!(
        out("X=1; export X; exec -c sh -c 'echo ${X-unset}'"),
        "unset\n"
    );
    assert_eq!(out("exec -l sh -c 'echo $0'"), "-sh\n");
    assert_eq!(out("exec 3>&1; echo kept >&3"), "kept\n");
}

#[test]
fn background_pid() {
    assert_eq!(
        out("sleep 0.1 & p=$!; wait $p; echo $? ${p:+set}"),
        "0 set\n"
    );
}

// ---- job control, through a pseudo-terminal -----------------------------

mod pty {
    use std::io::Read;
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use oscall::raw::linux::syscall;

    const TIOCSPTLCK: usize = 0x4004_5431;
    const TIOCGPTN: usize = 0x8004_5430;
    const TIOCSCTTY: usize = 0x540e;

    pub struct Term {
        master: std::fs::File,
        child: Child,
        pub seen: String,
    }

    impl Term {
        /// Starts `azsh -i` on a new terminal; `None` when there is none.
        pub fn start() -> Option<Term> {
            use std::os::unix::fs::OpenOptionsExt;
            const O_NOCTTY: i32 = 0o400;
            const O_NONBLOCK: i32 = 0o4000;
            let master = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(O_NOCTTY | O_NONBLOCK)
                .open("/dev/ptmx")
                .ok()?;
            let fd = master.as_raw_fd();
            let unlock: i32 = 0;
            let mut n: u32 = 0;
            // SAFETY: both ioctls read or write one int.
            unsafe {
                syscall!(IOCTL, fd, TIOCSPTLCK, &raw const unlock).ok()?;
                syscall!(IOCTL, fd, TIOCGPTN, &raw mut n).ok()?;
            }
            let slave = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(O_NOCTTY)
                .open(format!("/dev/pts/{n}"))
                .ok()?;
            let slave: OwnedFd = slave.into();
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_azsh"));
            cmd.args(["-i", "--system-path"])
                .env("PS1", "$ ")
                .env("TERM", "dumb")
                .env("PATH", "/usr/bin:/bin")
                .stdin(Stdio::from(slave.try_clone().ok()?))
                .stdout(Stdio::from(slave.try_clone().ok()?))
                .stderr(Stdio::from(slave));
            // SAFETY: only system calls between fork and exec.
            unsafe {
                cmd.pre_exec(|| {
                    syscall!(SETSID).map_err(|_| std::io::Error::other("setsid"))?;
                    syscall!(IOCTL, 0, TIOCSCTTY, 0).map_err(|_| std::io::Error::other("ctty"))?;
                    Ok(())
                });
            }
            let child = cmd.spawn().ok()?;
            let mut t = Term {
                master,
                child,
                seen: String::new(),
            };
            if !t.expect("$ ") {
                return None;
            }
            Some(t)
        }

        pub fn send(&mut self, s: &str) {
            use std::io::Write;
            let _ = self.master.write_all(s.as_bytes());
        }

        /// Reads until `pat` shows up in what was not matched yet.
        pub fn expect(&mut self, pat: &str) -> bool {
            let end = Instant::now() + Duration::from_secs(10);
            let mut buf = [0u8; 4096];
            loop {
                if let Some(i) = self.seen.find(pat) {
                    self.seen.drain(..i + pat.len());
                    return true;
                }
                if Instant::now() > end {
                    return false;
                }
                match self.master.read(&mut buf) {
                    Ok(0) => return false,
                    Ok(n) => self
                        .seen
                        .push_str(&String::from_utf8_lossy(&buf[..n]).replace('\r', "")),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => return false,
                }
            }
        }
    }

    impl Drop for Term {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[test]
fn job_control_stop_bg_fg() {
    let Some(mut t) = pty::Term::start() else {
        eprintln!("no pseudo-terminal: skipped");
        return;
    };
    t.send("sleep 5\n");
    std::thread::sleep(std::time::Duration::from_millis(300));
    t.send("\x1a");
    assert!(
        t.expect("[1]+  Stopped                    sleep 5\n"),
        "{}",
        t.seen
    );
    t.send("jobs\n");
    assert!(
        t.expect("[1]+  Stopped                    sleep 5\n"),
        "{}",
        t.seen
    );
    t.send("bg\n");
    assert!(t.expect("[1]+ sleep 5 &\n"), "{}", t.seen);
    t.send("jobs\n");
    assert!(
        t.expect("[1]+  Running                    sleep 5 &\n"),
        "{}",
        t.seen
    );
    t.send("fg\n");
    assert!(t.expect("sleep 5\n"), "{}", t.seen);
    std::thread::sleep(std::time::Duration::from_millis(200));
    t.send("\x03");
    t.send("echo st=$?\n");
    assert!(t.expect("st=130\n"), "{}", t.seen);
    // A stopped pipeline, killed.
    t.send("sleep 5 | cat\n");
    std::thread::sleep(std::time::Duration::from_millis(300));
    t.send("\x1a");
    assert!(
        t.expect("[1]+  Stopped                    sleep 5 | cat\n"),
        "{}",
        t.seen
    );
    t.send("kill %1\n");
    std::thread::sleep(std::time::Duration::from_millis(300));
    t.send("echo x\n");
    assert!(
        t.expect("Terminated                 sleep 5 | cat\n"),
        "{}",
        t.seen
    );
    t.send("exit\n");
}

#[test]
fn job_control_interrupt_and_exit() {
    let Some(mut t) = pty::Term::start() else {
        eprintln!("no pseudo-terminal: skipped");
        return;
    };
    // Ctrl-C ends a loop of builtins, and a loop whose command dies of it.
    t.send("while :; do :; done\n");
    std::thread::sleep(std::time::Duration::from_millis(300));
    t.send("\x03");
    t.send("echo st=$?\n");
    assert!(t.expect("st=130\n"), "{}", t.seen);
    t.send("for i in 1 2 3; do sleep 5; echo i=$i; done\n");
    std::thread::sleep(std::time::Duration::from_millis(300));
    t.send("\x03");
    t.send("echo done=$?\n");
    assert!(t.expect("done=130\n"), "{}", t.seen);
    assert!(!t.seen.contains("i=1"), "{}", t.seen);
    // A subshell stops and continues as one job.
    t.send("(sleep 0.5; echo sub-done)\n");
    std::thread::sleep(std::time::Duration::from_millis(200));
    t.send("\x1a");
    assert!(
        t.expect("Stopped                    ( sleep 0.5; echo sub-done )\n"),
        "{}",
        t.seen
    );
    t.send("fg\n");
    assert!(t.expect("sub-done\n"), "{}", t.seen);
    // The first exit with a stopped job only warns.
    t.send("sleep 5\n");
    std::thread::sleep(std::time::Duration::from_millis(300));
    t.send("\x1a");
    assert!(t.expect("Stopped"), "{}", t.seen);
    t.send("exit\n");
    assert!(t.expect("There are stopped jobs.\n"), "{}", t.seen);
    t.send("exit\n");
    assert!(t.expect("exit\n"), "{}", t.seen);
}
