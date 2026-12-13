//! Interactive features of round 2: `bind` and inputrc, vi mode, history
//! times and files, completion actions, `read -e`, Ctrl-C traps, startup
//! (`BASH_ENV`, `~/.azsh_logout`). Expected outputs come from bash 5.3.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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
    let d = std::env::temp_dir().join(format!("azsh-it2-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Scratch(d)
}

fn azsh(home: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_azsh"));
    c.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env("TZ", "UTC0")
        .env("LC_ALL", "C.UTF-8")
        .env("INPUTRC", "/dev/null")
        .current_dir(home);
    c
}

/// Runs azsh with `args` and `env`, feeding `stdin`: (stdout, stderr,
/// status).
fn run(home: &Path, args: &[&str], env: &[(&str, &str)], stdin: &str) -> (String, String, i32) {
    use std::io::Write;
    let mut cmd = azsh(home);
    cmd.args(args)
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("start azsh");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

/// The lines of `text` that start with one of `starts`.
fn pick(text: &str, starts: &[&str]) -> String {
    let mut o = String::new();
    for l in text.lines() {
        if starts.iter().any(|s| l.starts_with(s)) {
            o.push_str(l);
            o.push('\n');
        }
    }
    o
}

fn c(home: &Path, script: &str) -> (String, String, i32) {
    run(home, &["-c", script], &[], "")
}

#[test]
fn bind_listings() {
    let d = scratch("bind");
    let (o, e, s) = c(&d, "bind -p");
    assert_eq!(s, 0);
    assert!(e.contains("bind: warning: line editing not enabled"), "{e}");
    assert!(
        o.starts_with("\n\"\\C-g\": abort\n\"\\C-x\\C-g\": abort\n"),
        "{o}"
    );
    for line in [
        "\"\\e.\": insert-last-argument",
        "\"\\e.\": yank-last-arg",
        "# alias-expand-line (not bound)",
        "\"\\C-x\\C-e\": edit-and-execute-command",
        "\"\\\\\": self-insert",
        "\"\\377\": self-insert",
    ] {
        assert!(o.lines().any(|l| l == line), "{line}\n{o}");
    }
    let (o, _, _) = c(&d, "bind -l | wc -l; bind -l | head -2");
    assert_eq!(o, "176\nabort\naccept-line\n");
    let (o, _, _) = c(&d, "bind -P");
    let o = pick(&o, &["abort ", "self-insert ", "tab-insert "]);
    assert_eq!(
        o,
        "abort can be found on \"\\C-g\", \"\\C-x\\C-g\", \"\\e\\C-g\".\n\
         self-insert can be found on \" \", \"!\", \"\\\"\", \"#\", \"$\", ...\n\
         tab-insert is not bound to any keys\n"
    );
    let (o, _, _) = c(&d, "bind -v | head -3; bind -V");
    let o = pick(&o, &["set b", "keymap ", "bell-style "]);
    assert_eq!(
        o,
        "set bind-tty-special-chars on\nset blink-matching-paren off\nset byte-oriented off\n\
         bell-style is set to `audible'\nkeymap is set to `emacs'\n"
    );
    let (o, _, _) = c(&d, "bind -m vi-command -p");
    assert_eq!(
        pick(&o, &["\"x\"", "\"d\"", "\"w\""]),
        "\"x\": vi-delete\n\"d\": vi-delete-to\n\"w\": vi-next-word\n"
    );
    let (o, _, _) = c(&d, "bind -m emacs-ctlx -p");
    assert_eq!(
        pick(&o, &["\"\\C-g", "\"\\C-?", "# accept-line"]),
        "\"\\C-g\": abort\n# accept-line (not bound)\n\"\\C-?\": backward-kill-line\n"
    );
}

#[test]
fn bind_changes() {
    let d = scratch("bindch");
    let (o, e, _) = c(
        &d,
        r#"bind '"\C-xq": kill-line' 'Control-t: beginning-of-line' '"\C-xm": "ab\"c"'
bind -q kill-line; bind -q beginning-of-line
bind -s; bind -S
bind -u kill-line; bind -q kill-line; echo s=$?
bind -r '\C-t'; bind -q beginning-of-line
bind -x '"\C-xr": echo hi'; bind -X
bind -x '\C-xr: echo'; echo s=$?
bind -m nosuch -p; echo s=$?
bind -q nosuch; echo s=$?
bind 'set nosuchvar on' 'garbage'
bind 'set completion-ignore-case on'; bind -v | while read -r l; do [[ $l = *completion-ignore-case* ]] && echo "$l"; done
bind -z; echo s=$?
"#,
    );
    assert_eq!(
        o,
        "kill-line can be invoked via \"\\C-k\", \"\\C-xq\".\n\
         beginning-of-line can be invoked via \"\\C-a\", \"\\C-t\", \"\\eOH\", \"\\e[1~\", \"\\e[7~\", ...\n\
         \"\\C-xm\": \"ab\\\"c\"\n\
         \\C-xm outputs ab\"c\n\
         kill-line is not bound to any keys.\n\
         s=1\n\
         beginning-of-line can be invoked via \"\\C-a\", \"\\eOH\", \"\\e[1~\", \"\\e[7~\", \"\\e[H\".\n\
         \"\\C-xr\" \"echo hi\"\n\
         s=1\n\
         s=1\n\
         s=1\n\
         set completion-ignore-case on\n\
         s=2\n"
    );
    for msg in [
        "bind: \\C-xr: echo: first non-whitespace character is not `\"'",
        "bind: `nosuch': invalid keymap name",
        "bind: `nosuch': unknown function name",
        "readline: nosuchvar: unknown variable name",
        "readline: garbage: no key sequence terminator",
        "bind: -z: invalid option",
    ] {
        assert!(e.contains(msg), "{msg}\n{e}");
    }
}

#[test]
fn inputrc_files() {
    let d = scratch("inputrc");
    std::fs::write(
        d.join("rc"),
        "set editing-mode vi\n$if mode=vi\nset keymap vi-command\n\"Q\": vi-append-eol\n$endif\n\
         $include inc\n$if term=xterm\nset show-all-if-ambiguous on\n$else\nset mark-directories off\n$endif\n",
    )
    .unwrap();
    std::fs::write(d.join("inc"), "set bell-style none\n").unwrap();
    let (o, e, _) = run(
        &d,
        &[
            "-c",
            "bind -f rc; set -o; bind -m vi -q vi-append-eol; bind -v; bind -f nosuch; echo s=$?",
        ],
        &[("TERM", "xterm-256color")],
        "",
    );
    let o = pick(
        &o,
        &[
            "emacs ",
            "vi ",
            "vi-append",
            "set bell-style",
            "set show-all-if-amb",
            "set mark-dir",
            "s=",
        ],
    );
    assert_eq!(
        o,
        "emacs          \toff\nvi             \toff\n\
         vi-append-eol can be invoked via \"A\", \"Q\".\n\
         set mark-directories on\nset show-all-if-ambiguous on\nset bell-style none\ns=1\n"
    );
    assert!(
        e.contains("bind: nosuch: cannot read: No such file or directory"),
        "{e}"
    );
    // $INPUTRC is read by an interactive shell.
    let (o, _, _) = run(
        &d,
        &["-i", "--norc"],
        &[("INPUTRC", "rc"), ("HISTFILE", "")],
        "set -o\n",
    );
    assert_eq!(pick(&o, &["vi "]), "vi             \ton\n");
}

#[test]
fn history_times_and_files() {
    let d = scratch("histfile");
    let hf = d.join("hist");
    std::fs::write(&hf, "old1\n#1700000000\nold2\n").unwrap();
    let hf = hf.to_str().unwrap();
    let (o, _, _) = run(
        &d,
        &["-i", "--norc"],
        &[("HISTFILE", hf), ("PS1", "")],
        "HISTTIMEFORMAT='%F %T '\necho a\nfor i in 1\ndo\n:\ndone\nhistory 5\nshopt -s lithist\nfor j in 2\ndo :\ndone\nhistory 2\n",
    );
    let shown: Vec<String> = o
        .lines()
        .map(|l| {
            // Times of this session's lines vary.
            if l.len() > 27 && l.as_bytes()[7].is_ascii_digit() && !l.contains("2023-11-14") {
                format!("{}T {}", &l[..7], &l[27..])
            } else {
                l.to_string()
            }
        })
        .collect();
    assert_eq!(
        shown,
        [
            "a",
            "    2  2023-11-14 22:13:20 old2",
            "    3  T HISTTIMEFORMAT='%F %T '",
            "    4  T echo a",
            "    5  T for i in 1; do :; done",
            "    6  T history 5",
            "    8  T for j in 2",
            "do :",
            "done",
            "    9  T history 2",
        ]
    );
    let file = std::fs::read_to_string(hf).unwrap();
    let file: Vec<&str> = file
        .lines()
        .map(|l| {
            if l.starts_with("#1") && l != "#1700000000" {
                "#T"
            } else {
                l
            }
        })
        .collect();
    assert_eq!(
        file,
        [
            "old1",
            "#1700000000",
            "old2",
            "#T",
            "HISTTIMEFORMAT='%F %T '",
            "#T",
            "echo a",
            "#T",
            "for i in 1; do :; done",
            "#T",
            "history 5",
            "#T",
            "shopt -s lithist",
            "#T",
            "for j in 2",
            "do :",
            "done",
            "#T",
            "history 2",
        ]
    );
}

#[test]
fn history_append_and_n() {
    let d = scratch("histn");
    let hf = d.join("hist");
    std::fs::write(&hf, "old1\nold2\n").unwrap();
    let hf = hf.to_str().unwrap();
    let (o, _, _) = run(
        &d,
        &["-i", "--norc"],
        &[("HISTFILE", hf), ("PS1", "")],
        "echo other >> $HISTFILE\necho second >> $HISTFILE\nhistory -n\nhistory\n",
    );
    assert_eq!(
        o,
        "    1  old1\n    2  old2\n    3  echo other >> $HISTFILE\n    4  echo second >> $HISTFILE\n\
         \x20   5  history -n\n    6  other\n    7  second\n    8  history\n"
    );
    // The session's lines are appended (the lines others wrote stay).
    assert_eq!(
        std::fs::read_to_string(hf).unwrap(),
        "old1\nold2\nother\nsecond\necho other >> $HISTFILE\necho second >> $HISTFILE\nhistory -n\nother\nsecond\nhistory\n"
    );
    // cmdhist off: each line is an entry.
    let (o, _, _) = run(
        &d,
        &["-i", "--norc"],
        &[("HISTFILE", ""), ("PS1", "")],
        "shopt -u cmdhist\nfor i in 1\ndo :\ndone\nhistory\n",
    );
    assert_eq!(
        o,
        "    1  shopt -u cmdhist\n    2  for i in 1\n    3  do :\n    4  done\n    5  history\n"
    );
}

#[test]
fn completion_actions() {
    let d = scratch("compact");
    let (o, _, _) = c(
        &d,
        "alias ll=ls la='ls -a'; compgen -a; compgen -a l; arr=(1); declare -A asc=([k]=v); x=1; \
         compgen -A arrayvar a; compgen -A arrayvar x; enable -n echo test; compgen -A disabled; \
         compgen -A enabled ech; compgen -A binding vi-ins",
    );
    assert_eq!(
        o,
        "la\nll\nla\nll\narr\nasc\necho\ntest\nvi-insert-beg\nvi-insertion-mode\n"
    );
    let (o, _, _) = c(
        &d,
        "sleep 3 & sleep 4 & compgen -j; compgen -A running; kill %1 %2; wait; compgen -j; echo end",
    );
    assert_eq!(o, "sleep\nsleep\nsleep\nsleep\nend\n");
}

#[test]
fn prompt_param_and_options_order() {
    let d = scratch("prompt");
    let (o, _, _) = run(
        &d,
        &[
            "-c",
            r#"cd /; x='\w:\$:$((1+2)):\D{%Y}:\[a\]:\D{%H}'; y=${x@P}; echo "${y/[0-9][0-9][0-9][0-9]:a:/Y:a:}""#,
        ],
        &[("TZ", "XYZ-14")],
        "",
    );
    let now_h = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 3600
        + 14)
        % 24;
    let want = format!("/:$:3:Y:a:{now_h:02}\n");
    // The hour may tick over between the two readings.
    let next = format!("/:$:3:Y:a:{:02}\n", (now_h + 1) % 24);
    assert!(o == want || o == next, "{o}");
    // Options given to an interactive shell beat its defaults.
    let (o, _, _) = run(
        &d,
        &["-i", "--norc", "+H", "+o", "history", "-o", "vi"],
        &[("PS1", ""), ("HISTFILE", "")],
        "echo hi\necho !!\nset -o\n",
    );
    let o = pick(
        &o,
        &["hi", "!!", "histexpand ", "emacs ", "vi ", "history "],
    );
    assert_eq!(
        o,
        "hi\n!!\nemacs          \toff\nhistexpand     \toff\nhistory        \toff\nvi             \ton\n"
    );
}

/// Arguments, environment, expected output.
type Case<'a> = (&'a [&'a str], &'a [(&'a str, &'a str)], &'a str);

#[test]
fn bash_env_and_logout() {
    let d = scratch("startup2");
    std::fs::write(d.join(".azsh_logout"), "echo logout-ran\n").unwrap();
    std::fs::write(d.join(".azsh_profile"), "").unwrap();
    std::fs::write(d.join("env.sh"), "echo envran $0 $1\n").unwrap();
    std::fs::write(d.join("s.sh"), "exit 4\n").unwrap();
    let cases: &[Case] = &[
        (&["-l", "-c", "exit 3"], &[], "logout-ran\n"),
        (&["-l", "-c", "true"], &[], ""),
        (&["-l", "s.sh"], &[], "logout-ran\n"),
        (&["-l", "-c", "set -e; false"], &[], ""),
        (&["-l", "-c", "(exit 5)"], &[], ""),
        (
            &["-l", "-c", "trap 'echo trap' EXIT; exit"],
            &[],
            "logout-ran\ntrap\n",
        ),
        (
            &["-c", "echo cmd", "nm", "a1"],
            &[("BASH_ENV", "$HOME/env.sh")],
            "envran nm a1\ncmd\n",
        ),
        (&["s.sh"], &[("BASH_ENV", "env.sh")], "envran s.sh\n"),
        (
            &["--posix", "-c", "echo p"],
            &[("BASH_ENV", "env.sh")],
            "p\n",
        ),
    ];
    for (args, env, want) in cases {
        let (o, e, _) = run(&d, args, env, "");
        assert_eq!(&o, want, "{args:?} {e}");
    }
    let (o, _, _) = run(&d, &[], &[("BASH_ENV", "env.sh")], "echo hi\n");
    assert_eq!(
        o,
        "envran azsh\nhi\n"
            .replace("azsh", env!("CARGO_BIN_EXE_azsh"))
            .as_str()
    );
}

// ---- on a terminal ---------------------------------------------------------------------

/// A pseudo-terminal: (master, slave), or `None` where there is none.
fn open_pty() -> Option<(std::fs::File, std::fs::File)> {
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
    let ws: [u16; 4] = [24, 80, 0, 0];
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

/// Runs an interactive azsh on a terminal, typing `keys` (each after the
/// output so far settles), and returns all it wrote. `None` without
/// pseudo-terminals.
fn on_terminal(home: &Path, env: &[(&str, &str)], keys: &[&[u8]]) -> Option<String> {
    use std::io::{Read, Write};
    use std::time::Duration;
    let (mut master, slave) = open_pty()?;
    let mut cmd = azsh(home);
    cmd.args(["-i", "--norc"])
        .env("PS1", "P> ")
        .env("HISTFILE", "")
        .env("TERM", "dumb")
        .envs(env.iter().copied())
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave);
    // A session of its own, with the terminal as its controlling one,
    // for job control.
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
    // The terminal's other end is the child's only.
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
    for _ in 0..100 {
        if out.lock().unwrap().windows(3).any(|w| w == b"P> ") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    for k in keys {
        master.write_all(k).unwrap();
        std::thread::sleep(Duration::from_millis(200));
    }
    let _ = child.wait();
    drop(master);
    let _ = t.join();
    let text = String::from_utf8_lossy(&out.lock().unwrap()).into_owned();
    Some(text)
}

#[test]
fn vi_mode_on_a_terminal() {
    let d = scratch("vipty");
    let Some(text) = on_terminal(
        &d,
        &[],
        &[
            b"set -o vi\r",
            b"echo one two three\x1b0wcwXX\x1b\r",
            b"\x1bk0wD\x1b",
            b"ahi\r",
            b"echo a-b\x1b0f-r+\r",
            b"\x1b/two\rx\r",
            b"set -o emacs\r",
            b"echo abc\x02\x02X\r",
            b"exit\r",
        ],
    ) else {
        return;
    };
    let lines: Vec<&str> = text.split("\r\n").collect();
    for want in ["XX two three", "hi", "a+b", "XX two three", "aXbc"] {
        assert!(lines.contains(&want), "{want}\n{text}");
    }
    // `/two` found `echo XX two three`, and `x` cut its `e`.
    assert!(lines.contains(&"azsh: cho: command not found"), "{text}");
}

#[test]
fn read_e_bind_x_and_traps_on_a_terminal() {
    let d = scratch("readpty");
    let Some(text) = on_terminal(
        &d,
        &[],
        &[
            b"read -e -i init -p 'R> ' v; echo \"[$v]\"\r",
            b"\x01A\r",
            b"bind -x '\"\\C-xu\": READLINE_LINE=${READLINE_LINE^^}; READLINE_POINT=2'\r",
            b"echo abc",
            b"\x18u",
            b"X\r",
            b"read -e w; echo after\r",
            b"\x03",
            b"trap 'echo TRAPPED' INT\r",
            b"abc\x03",
            b"echo s=$?\r",
            b"exit\r",
        ],
    ) else {
        return;
    };
    let lines: Vec<&str> = text.split("\r\n").collect();
    assert!(lines.contains(&"[Ainit]"), "{text}");
    assert!(
        lines.contains(&"ECXHO ABC") || text.contains("ECXHO: command not found"),
        "{text}"
    );
    assert!(!lines.contains(&"after"), "{text}");
    assert!(text.contains("^C\rTRAPPED"), "{text}");
    assert!(lines.contains(&"s=130"), "{text}");
}

#[test]
fn history_expansion_leaves_parameters() {
    let d = scratch("bangdollar");
    let (o, e, _) = run(
        &d,
        &["-i", "--norc"],
        &[("PS1", ""), ("HISTFILE", "")],
        "echo prev\n: & wait\necho \"[$!]\" | tr -d 0-9\necho \"$!;\" | tr -d 0-9\nx=1 y=x; echo ${!y}\n",
    );
    assert_eq!(o, "prev\n[]\n;\n1\n", "{e}");
    assert!(!e.contains("event not found"), "{e}");
}

#[test]
fn set_b_reports_while_editing() {
    let d = scratch("setb");
    let Some(text) = on_terminal(
        &d,
        &[],
        &[
            b"set -b; sleep 0.2 &\r",
            b"ech",
            b"",
            b"",
            b"",
            b"o x\r",
            b"exit\r",
        ],
    ) else {
        return;
    };
    // The report comes on a line of its own, then the line is drawn
    // again and editing goes on.
    let done = text.find("Done").expect(&text);
    let after = &text[done..];
    assert!(after.contains("P> ech"), "{text}");
    assert!(after.contains("\r\nx\r\n"), "{text}");
}

/// `\M-x` is the meta character, or `ESC x` with `convert-meta` (or
/// `force-meta-prefix`) on; `Meta-x` is always the meta character.
#[test]
fn meta_key_notation() {
    let d = scratch("meta");
    let script = r#"bind '"\M-q": "hello"' 'Meta-w: "world"' '"\M-\C-e": "ce"'; bind -s"#;
    let (o, _, _) = c(&d, script);
    assert_eq!(
        o,
        "\"\\205\": \"ce\"\n\"\\361\": \"hello\"\n\"\\367\": \"world\"\n"
    );
    let (o, _, _) = c(&d, &format!("bind 'set convert-meta on'; {script}"));
    assert_eq!(
        o,
        "\"\\e\\C-e\": \"ce\"\n\"\\eq\": \"hello\"\n\"\\367\": \"world\"\n"
    );
    let (o, _, _) = c(
        &d,
        "bind 'set input-meta off'; bind -v | grep -e meta-flag -e input-meta",
    );
    assert_eq!(o, "set input-meta off\nset meta-flag off\n");
}

#[test]
fn startup_sees_arguments_and_printing_skips_startup() {
    let d = scratch("startup-args");
    std::fs::write(d.join("rc"), "echo marker $0 $# $*; shift\n").unwrap();
    std::fs::write(d.join("script"), "echo $\"translated\"\n").unwrap();
    let (o, e, s) = run(
        &d,
        &[
            "--rcfile", "rc", "-i", "+m", "-c", "echo $1", "testname", "aa", "bb",
        ],
        &[],
        "",
    );
    assert_eq!((o.as_str(), s), ("marker testname 2 aa bb\nbb\n", 0), "{e}");
    for flag in [
        "--pretty-print",
        "-D",
        "--dump-strings",
        "--dump-po-strings",
    ] {
        for (args, input) in [
            (vec![flag, "-c", "echo $\"translated\""], ""),
            (vec![flag, "script"], ""),
            (vec![flag], "echo $\"translated\"\n"),
            (
                vec![
                    flag,
                    "--rcfile",
                    "rc",
                    "-i",
                    "+m",
                    "-c",
                    "echo $\"translated\"",
                ],
                "",
            ),
        ] {
            let (o, e, s) = run(&d, &args, &[("BASH_ENV", "rc")], input);
            assert!(
                s == 0 && o.contains("translated") && !o.contains("marker"),
                "{args:?}: {s} {o} {e}"
            );
        }
    }
}
