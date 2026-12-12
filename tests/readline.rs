//! The line editor on a pseudo-terminal: readline functions, variables
//! and completion listings, checked against what bash 5.3 does with the
//! same keys.
//!
//! Each session types its keys in chunks, waiting for the output to
//! settle after each; what is checked is what was run (the history file
//! written at exit) or text bash also writes, not the timing.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// A scratch directory, removed when dropped.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

fn scratch(name: &str) -> Scratch {
    let d = std::env::temp_dir().join(format!("azsh-rl-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Scratch(d)
}

/// A pseudo-terminal `cols` wide and `rows` high: (master, slave), or
/// `None` where there is none.
fn open_pty(cols: u16, rows: u16) -> Option<(std::fs::File, std::fs::File)> {
    use oscall::raw::linux::syscall;
    use std::os::fd::AsRawFd;
    const TIOCGPTN: usize = 0x8004_5430;
    const TIOCSPTLCK: usize = 0x4004_5431;
    const TIOCSWINSZ: usize = 0x5414;
    let master = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/ptmx")
        .ok()?;
    let fd = master.as_raw_fd();
    let mut unlock: i32 = 0;
    let mut n: u32 = 0;
    let ws: [u16; 4] = [rows, cols, 0, 0];
    // SAFETY: each ioctl reads or writes the one integer (or winsize)
    // passed.
    unsafe {
        syscall!(IOCTL, fd, TIOCSPTLCK, &raw mut unlock).ok()?;
        syscall!(IOCTL, fd, TIOCGPTN, &raw mut n).ok()?;
        syscall!(IOCTL, fd, TIOCSWINSZ, ws.as_ptr()).ok()?;
    }
    let slave = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("/dev/pts/{n}"))
        .ok()?;
    Some((master, slave))
}

/// What a session gave: everything written to the terminal, and the
/// lines of the history file at exit.
struct Session {
    out: String,
    history: Vec<String>,
}

/// Options of a session.
#[derive(Default)]
struct Opts<'a> {
    inputrc: &'a str,
    env: &'a [(&'a str, &'a str)],
    cols: u16,
    rows: u16,
}

/// Runs an interactive azsh in `home/w` on a terminal, typing each of
/// `keys` once the output has settled, then `exit`.
fn session(home: &Path, o: &Opts, keys: &[&[u8]]) -> Option<Session> {
    use std::io::{Read, Write};
    let (cols, rows) = (
        if o.cols == 0 { 80 } else { o.cols },
        if o.rows == 0 { 24 } else { o.rows },
    );
    let (mut master, slave) = open_pty(cols, rows)?;
    let _ = std::fs::create_dir(home.join("w"));
    let rc = home.join(".inputrc-test");
    std::fs::write(&rc, o.inputrc).unwrap();
    let hist = home.join(".hist-test");
    let _ = std::fs::remove_file(&hist);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_azsh"));
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env("LC_ALL", "C.UTF-8")
        .env("TERM", "xterm")
        .env("PS1", "P> ")
        .env("INPUTRC", &rc)
        .env("HISTFILE", &hist)
        .envs(o.env.iter().copied())
        .current_dir(home.join("w"))
        .args(["-i", "--norc"])
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave);
    // SAFETY: only system calls run between fork and exec.
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            use oscall::raw::linux::syscall;
            const TIOCSCTTY: usize = 0x540E;
            let _ = syscall!(SETSID);
            let _ = syscall!(IOCTL, 0usize, TIOCSCTTY, 0usize);
            Ok(())
        });
    }
    let mut child = cmd.spawn().expect("start azsh");
    drop(cmd);
    let mut reader = master.try_clone().unwrap();
    let out = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = out.clone();
    let t = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            sink.lock().unwrap().extend_from_slice(&buf[..n]);
        }
    });
    // Waits for some output, then for none for a while.
    let settle = |before: usize| {
        let start = Instant::now();
        let mut last = before;
        let mut since = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
            let n = out.lock().unwrap().len();
            if n != last {
                last = n;
                since = Instant::now();
            } else if (n > before && since.elapsed() > Duration::from_millis(120))
                || since.elapsed() > Duration::from_millis(600)
            {
                return;
            }
        }
    };
    settle(0);
    for k in keys.iter().chain([&&b"\x15exit\r"[..]]) {
        let before = out.lock().unwrap().len();
        if let Some(size) = k.strip_prefix(b"\0resize ") {
            // The terminal changes size: `cols rows`.
            use oscall::raw::linux::syscall;
            use std::os::fd::AsRawFd;
            let t = String::from_utf8_lossy(size).into_owned();
            let mut it = t.split(' ').map(|n| n.parse::<u16>().unwrap());
            let ws: [u16; 4] = [it.next().unwrap(), it.next().unwrap(), 0, 0];
            let ws = [ws[1], ws[0], 0, 0];
            // SAFETY: TIOCSWINSZ reads one winsize; kill sends a signal.
            unsafe {
                let _ = syscall!(IOCTL, master.as_raw_fd(), 0x5414usize, ws.as_ptr());
                let _ = syscall!(KILL, child.id() as usize, 28usize);
            }
        } else {
            master.write_all(k).unwrap();
        }
        settle(before);
    }
    // A shell that does not leave is killed (and the test fails).
    let start = Instant::now();
    while child.try_wait().ok().flatten().is_none() {
        if start.elapsed() > Duration::from_secs(10) {
            let _ = child.kill();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(master);
    let _ = t.join();
    // (`\r\n` written with the terminal's `onlcr` on is `\r\r\n`.)
    let text = String::from_utf8_lossy(&out.lock().unwrap()).replace("\r\r\n", "\r\n");
    let history = std::fs::read_to_string(&hist)
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect();
    Some(Session { out: text, history })
}

/// Files to complete, in `d/w`.
fn files(d: &Path) {
    let d = &d.join("w");
    std::fs::create_dir(d).unwrap();
    std::fs::create_dir(d.join("dir1")).unwrap();
    std::fs::create_dir(d.join("dir2")).unwrap();
    for f in ["foo.c", "foo.h", "bar.c", "sp ace.txt"] {
        std::fs::write(d.join(f), "").unwrap();
    }
    std::os::unix::fs::symlink("dir1", d.join("linkdir")).unwrap();
}

/// `glob-complete-word` (`M-g`), `glob-expand-word` (`C-x *`),
/// `glob-list-expansions` (`C-x g`), `insert-completions` (`M-*`).
#[test]
fn glob_words() {
    let d = scratch("glob");
    files(&d);
    let Some(s) = session(
        &d,
        &Opts::default(),
        &[
            b": f*\x1bg\x01#\r",
            b": b*\x1bg\x01#\r",
            b": d\x1bg\x01#\r",
            b": *.c\x18*\x01#\r",
            b": d*\x18*\x01#\r",
            b": sp*\x18*\x01#\r",
            b": nomatch*\x18*\x01#\r",
            b": d\x1b*\x01#\r",
            b": d*\x18g",
            b"\x15\r",
        ],
    ) else {
        return;
    };
    assert_eq!(
        s.history,
        [
            "#: foo.",
            "#: bar.c ",
            "#: dir",
            "#: bar.c foo.c ",
            "#: dir1 dir2 ",
            "#: sp\\ ace.txt ",
            "#: nomatch*",
            "#: dir1 dir2 ",
            "exit",
        ],
        "{}",
        s.out
    );
    // The list shows marks; its columns are as wide as the names
    // without them.
    assert!(s.out.contains("\r\ndir1/ dir2/ \r\n"), "{}", s.out);
}

/// Completion listings: hidden files and `.`/`..`, `mark-directories`,
/// links to directories, `visible-stats`, colors, the common prefix.
#[test]
fn listings() {
    let d = scratch("listing");
    files(&d);
    std::fs::write(d.join("w/.hidden"), "").unwrap();
    let Some(s) = session(
        &d,
        &Opts {
            cols: 40,
            ..Opts::default()
        },
        &[b": \t\t", b"\x15: .\t\t", b"\x15: linkd\t\x01#\r"],
    ) else {
        return;
    };
    let want = ".hidden     dir2/       linkdir/\r\nbar.c       foo.c       sp ace.txt\r\n\
                dir1/       foo.h       \r\n";
    assert!(s.out.contains(want), "{}", s.out);
    assert!(
        s.out.contains("./       ../      .hidden  \r\n"),
        "{}",
        s.out
    );
    // A link to a directory, completed: neither `/` nor space.
    assert_eq!(s.history[0], "#: linkdir");
    let Some(s) = session(
        &d,
        &Opts {
            cols: 40,
            inputrc: "set colored-stats on\nset colored-completion-prefix on\n\
                      set visible-stats on\n",
            env: &[("LS_COLORS", "di=01;34:*.c=33")],
            ..Opts::default()
        },
        &[b": foo.\t\t", b"\x15: \t\t"],
    ) else {
        return;
    };
    assert!(
        s.out.contains(
            "\x1b[01;35mfoo.\x1b[0m\x1b[K\x1b[33mc\x1b[0m\x1b[K  \
             \x1b[01;35mfoo.\x1b[0m\x1b[Kh\x1b[0m\x1b[K  \r\n"
        ),
        "{}",
        s.out
    );
    let want = ".hidden\x1b[0m\x1b[K     \x1b[01;34mdir2\x1b[0m\x1b[K/       \
                \x1b[01;36mlinkdir\x1b[0m\x1b[K@\r\n\x1b[33mbar.c\x1b[0m\x1b[K       \
                \x1b[33mfoo.c\x1b[0m\x1b[K       sp ace.txt\x1b[0m\x1b[K\r\n\
                \x1b[01;34mdir1\x1b[0m\x1b[K/       foo.h\x1b[0m\x1b[K       \r\n";
    assert!(s.out.contains(want), "{}", s.out);
    let Some(s) = session(
        &d,
        &Opts {
            cols: 40,
            inputrc: "set completion-prefix-display-length 2\n\
                      set completion-query-items 3\n",
            ..Opts::default()
        },
        &[b": foo.\t\t", b"\x15: \t\t", b"n"],
    ) else {
        return;
    };
    assert!(s.out.contains("\r\n...c  ...h  \r\n"), "{}", s.out);
    assert!(
        s.out.contains("Display all 8 possibilities? (y or n)"),
        "{}",
        s.out
    );
}

/// Bracketed paste is on while a line is read (when the terminal is
/// known); pasted text goes in as it is, carriage returns as newlines.
#[test]
fn bracketed_paste() {
    let d = scratch("paste");
    let Some(s) = session(
        &d,
        &Opts::default(),
        &[b"echo \x1b[200~one\rtwo\tthree\x1b[201~\r"],
    ) else {
        return;
    };
    assert!(s.out.starts_with("\x1b[?2004h"), "{:?}", s.out);
    assert!(s.out.contains("\r\n\x1b[?2004l\r"), "{:?}", s.out);
    assert_eq!(s.history[0], "echo one");
    assert_eq!(s.history[1], "two\tthree");
    // `enable-bracketed-paste off`, or a dumb terminal: none of it.
    let Some(s) = session(
        &d,
        &Opts {
            inputrc: "set enable-bracketed-paste off\n",
            ..Opts::default()
        },
        &[b"echo x\r"],
    ) else {
        return;
    };
    assert!(!s.out.contains("2004"), "{:?}", s.out);
    let Some(s) = session(
        &d,
        &Opts {
            env: &[("TERM", "dumb")],
            ..Opts::default()
        },
        &[b"echo x\r"],
    ) else {
        return;
    };
    assert!(!s.out.contains("2004"), "{:?}", s.out);
}

/// `show-mode-in-prompt` and the mode strings, at the start of the
/// prompt's last line.
#[test]
fn mode_in_prompt() {
    let d = scratch("modestr");
    let Some(s) = session(
        &d,
        &Opts {
            inputrc: "set show-mode-in-prompt on\nset vi-cmd-mode-string \"C> \"\n",
            env: &[("PS1", "top\\nP> ")],
            ..Opts::default()
        },
        &[b"set -o vi\r", b"ab", b"\x1b", b"0i#\r"],
    ) else {
        return;
    };
    assert!(s.out.contains("top\r\n@P> "), "{:?}", s.out);
    assert!(s.out.contains("(ins)P> ab"), "{:?}", s.out);
    assert!(s.out.contains("C> P> ab"), "{:?}", s.out);
}

/// `bind -x`: `READLINE_POINT` and `READLINE_MARK` count characters,
/// both ways.
#[test]
fn bind_x_point_and_mark() {
    let d = scratch("bindx");
    let Some(s) = session(
        &d,
        &Opts::default(),
        &[
            b"bind -x '\"\\C-xp\": echo \"<$READLINE_POINT $READLINE_MARK>\"'\r",
            "éèabc\x01\x06\x00\x06\x18p\x05\x15".as_bytes(),
            b"bind -x '\"\\C-xq\": READLINE_POINT=1'\r",
            "éèabc\x18qX\x01#\r".as_bytes(),
            b"bind -x '\"\\C-xr\": READLINE_MARK=4'\r",
            "éèabc\x18r\x18\x18Y\x01#\r".as_bytes(),
        ],
    ) else {
        return;
    };
    assert!(s.out.contains("<2 1>"), "{}", s.out);
    assert_eq!(s.history[2], "#éXèabc");
    assert_eq!(s.history[4], "#éèabYc");
}

/// A line that fills its last row exactly: the output starts on the
/// next row, with no empty one between.
#[test]
fn exact_width_line() {
    let d = scratch("exact");
    let Some(s) = session(
        &d,
        &Opts {
            cols: 20,
            ..Opts::default()
        },
        &[b"echo 345678901234\r"],
    ) else {
        return;
    };
    assert!(
        s.out
            .contains("echo 345678901234\r\n\r\x1b[?2004l\r345678901234\r\n"),
        "{:?}",
        s.out
    );
}

/// readline functions bash binds: `spell-correct-word`,
/// `dabbrev-expand`, `dynamic-complete-history`, `vi-overstrike`,
/// `shell-expand-line`, `history-and-alias-expand-line`,
/// `yank-last-arg` in a row and with arguments, the digit loop of
/// numeric arguments, `edit-and-execute-command` (what ran, as bash's
/// history has it).
#[test]
fn line_functions() {
    let d = scratch("functions");
    files(&d);
    let Some(s) = session(
        &d,
        &Opts {
            inputrc: "\"\\C-xd\": dabbrev-expand\n\"\\C-xo\": vi-overstrike\n\
                      \"\\C-xa\": history-and-alias-expand-line\n",
            env: &[("VISUAL", "sed -i s/aaa/bbb/")],
            ..Opts::default()
        },
        &[
            b"ls bra.c fo.h\x18s\x01: \r",
            b"echo alpha alphabet beta\r",
            b": al\x18d\x18d\r",
            b": be\x1b\t\r",
            b": abcdef\x01\x06\x06\x06\x18o\x18o\r",
            b"alias ll='ls -l'\r",
            b"x=\"1  2\"\r",
            b"ll $x \"$x\" $((1+2)) {a,b} *.c\x1b\x05\x01: \r",
            b"ll !-2 tail\x01\x06\x06\x06\x18aZ\x01: \r",
            b"true one two three\r",
            b": \x1b.\x1b.\r",
            b"true one two three\r",
            b": \x1b2\x1b.\x1b.\r",
            b"true one two three\r",
            b": \x1b-1\x1b.\r",
            b": abc\x1b12x\x1b3\x1b-\r",
            b"echo aaa\x18\x05",
        ],
    ) else {
        return;
    };
    assert_eq!(
        s.history,
        [
            ": ls bra.c foo.h",
            "echo alpha alphabet beta",
            ": alphabet",
            ": beta ",
            ": aoodef",
            "alias ll='ls -l'",
            "x=\"1  2\"",
            ": ls -l 1 2 1  2 3 {a,b} *.c",
            ": ls -l x=\"1 Z 2\" tail",
            "true one two three",
            ": tail",
            "true one two three",
            ": ",
            "true one two three",
            ": two",
            ": abcxxxxxxxxxxxx---",
            "echo aaa",
            "echo bbb",
            "exit",
        ],
        "{}",
        s.out
    );
}

/// `skip-completed-text`, `completion-ignore-case` with
/// `completion-map-case`, `menu-complete-display-prefix`.
#[test]
fn completion_variables() {
    let d = scratch("compvars");
    std::fs::create_dir(d.join("w")).unwrap();
    for f in ["foo.c", "foo.h", "bar.c", "Foo_bar.txt", "foo-baz.txt"] {
        std::fs::write(d.join("w").join(f), "").unwrap();
    }
    let Some(s) = session(
        &d,
        &Opts {
            inputrc: "set skip-completed-text on\nset completion-ignore-case on\n\
                      set completion-map-case on\nset menu-complete-display-prefix on\n\
                      \"\\C-n\": menu-complete\n",
            ..Opts::default()
        },
        &[
            b": b.c\x02\x02\t\r",
            b": ba x\x02\x02\t\r",
            b": FOO-\t\r",
            b": foo_\t\r",
            b": foo.\x0e\r",
            b": foo.\x0e\x0e\r",
            b": FOO.\t\r",
        ],
    ) else {
        return;
    };
    assert_eq!(
        s.history,
        [
            ": bar.c.c",
            ": bar.c x",
            ": Foo",
            ": foo",
            ": foo.",
            ": foo.c ",
            ": foo.",
            "exit"
        ],
        "{}",
        s.out
    );
}

/// A change of the terminal's size redraws the line at once, from its
/// last row, as readline does.
#[test]
fn resize_redraws() {
    let d = scratch("resize");
    let Some(s) = session(
        &d,
        &Opts {
            cols: 40,
            ..Opts::default()
        },
        &[b"echo abcdef\x01", b"\0resize 10 12", b"X\x05\r"],
    ) else {
        return;
    };
    let at = s.out.find("\r\x1b[K").expect(&s.out);
    assert!(s.out[at..].contains("P> echo abcdef"), "{:?}", s.out);
    assert_eq!(s.history[0], "Xecho abcdef");
}
