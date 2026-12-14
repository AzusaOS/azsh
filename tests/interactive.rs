//! Interactive features driven without a terminal: `compgen`,
//! `complete`, `history`, `fc`, history expansion and startup files.

use std::path::PathBuf;
use std::process::{Command, Stdio};

/// A scratch directory, removed when dropped.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for Scratch {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}

fn scratch(name: &str) -> Scratch {
    let d = std::env::temp_dir().join(format!("azsh-it-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Scratch(d)
}

/// Runs azsh with `args`, `HOME` set to `home`, feeding `stdin`.
fn run_in(home: &std::path::Path, args: &[&str], stdin: &str) -> (String, String, i32) {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env("PS1", "$ ")
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start azsh");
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

fn c(home: &std::path::Path, script: &str) -> (String, String, i32) {
    run_in(home, &["-c", script], "")
}

#[test]
fn compgen_actions() {
    let d = scratch("compgen");
    std::fs::create_dir(d.join("adir")).unwrap();
    std::fs::write(d.join("afile"), "").unwrap();
    std::fs::write(d.join(".hidden"), "").unwrap();
    let (o, _, st) = c(&d, "compgen -c ech");
    assert_eq!(st, 0);
    assert!(o.lines().any(|l| l == "echo"), "{o}");
    assert_eq!(c(&d, "compgen -b hist").0, "history\n");
    assert_eq!(c(&d, "compgen -k fu").0, "function\n");
    let mut f: Vec<String> = c(&d, "compgen -f a").0.lines().map(String::from).collect();
    f.sort();
    assert_eq!(f, ["adir", "afile"]);
    assert_eq!(c(&d, "compgen -d a").0, "adir\n");
    assert_eq!(c(&d, "compgen -f .h").0, ".hidden\n");
    assert_eq!(c(&d, "compgen -W 'alpha beta alfa' al").0, "alpha\nalfa\n");
    assert_eq!(c(&d, "x=1; compgen -W '$x two' ''").0, "1\ntwo\n");
    assert_eq!(c(&d, "compgen -A signal SIGTS").0, "SIGTSTP\n");
    assert_eq!(c(&d, "ZZTOP=1 ZZTAP=2; compgen -v ZZT").0, "ZZTAP\nZZTOP\n");
    assert_eq!(c(&d, "export ZZE=1; ZZF=1; compgen -e ZZ").0, "ZZE\n");
    assert_eq!(
        c(&d, "fa() { :; }; fb() { :; }; compgen -A function f").0,
        "fa\nfb\n"
    );
    assert_eq!(c(&d, "compgen -A setopt pipe").0, "pipefail\n");
    assert_eq!(c(&d, "compgen -f '~/af'").0, "~/afile\n");
    assert_eq!(c(&d, "compgen -W 'a1 a2 b' -X 'a1' a").0, "a2\n");
    assert_eq!(c(&d, "compgen -W 'a1 a2 b' -X '!a1' ''").0, "a1\n");
    assert_eq!(c(&d, "compgen -W 'x y' -P '<' -S '>' ''").0, "<x>\n<y>\n");
    let (o, _, st) = c(&d, "compgen -W 'a b' z");
    assert_eq!((o.as_str(), st), ("", 1));
    let (_, e, st) = c(&d, "compgen -A nope x");
    assert_eq!(st, 2);
    assert!(e.contains("nope: invalid action name"), "{e}");
}

#[test]
fn compgen_function() {
    let d = scratch("compfn");
    let (o, _, st) = c(
        &d,
        "f() { COMPREPLY=\"$1-x\n$2-y\"; }; compgen -F f -- w; echo $?",
    );
    assert_eq!(st, 0);
    assert_eq!(o, "-x\nw-y\n0\n");
}

#[test]
fn complete_specs() {
    let d = scratch("complete");
    let (o, _, _) = c(
        &d,
        "complete -F _git -o nospace git; complete -W 'start stop' -A directory svc; \
         complete -D -o default; complete -p",
    );
    assert_eq!(
        o,
        "complete -d -W 'start stop' svc\ncomplete -o nospace -F _git git\ncomplete -o default -D\n"
    );
    let (o, e, st) = c(&d, "complete -f x; complete -r x; complete -p x");
    assert_eq!((o.as_str(), st), ("", 1));
    assert!(e.contains("x: no completion specification"));
    let (o, _, _) = c(&d, "complete -d x; compopt -o nospace x; compopt x");
    assert!(
        o.contains("-o nospace") && o.contains("+o default") && o.ends_with(" x\n"),
        "{o}"
    );
    let (_, e, st) = c(&d, "compopt -o nospace");
    assert_eq!(st, 1);
    assert!(e.contains("not currently executing completion function"));
}

#[test]
fn script_history_respects_escaped_apostrophes_in_ansi_c_quotes() {
    let d = scratch("history-ansi");
    let (out, err, code) = run_in(
        &d,
        &[],
        r#"set -o history
set -H
echo alpha
echo !$ $'can\'t !' !!
echo beta
echo $'slashes\\' !$
"#,
    );
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "alpha\nalpha can't ! !!\nbeta\nslashes\\ beta\n");
    assert!(!err.contains("event not found"), "{err}");
}

#[test]
fn history_print_uses_custom_event_characters() {
    let d = scratch("history-print");
    let (out, err, status) = c(
        &d,
        "history -s echo hi; histchars='@^#'; history -p '@@' '!!' '@@:$'",
    );
    assert_eq!(status, 0, "{err}");
    assert_eq!(out, "echo hi\n!!\nhi\n");
}

#[test]
fn history_insert_respects_filters_and_size() {
    let d = scratch("history-insert");
    let (o, e, status) = c(
        &d,
        "HISTSIZE=2; HISTIGNORE='omit*'; HISTCONTROL=ignoreboth
history -s first; history -s second; history -s ' hidden'
history -s second; history -s omitted; history -s third; history",
    );
    assert_eq!(status, 0, "{e}");
    assert_eq!(o, "    2  second\n    3  third\n");
}

#[test]
fn history_builtin() {
    let d = scratch("history");
    let (o, _, _) = c(
        &d,
        "history -s echo one; history -s echo two; history; history 1",
    );
    assert_eq!(o, "    1  echo one\n    2  echo two\n    2  echo two\n");
    let (o, _, _) = c(
        &d,
        "history -s a; history -s b; history -s c; history -d 2; history",
    );
    assert_eq!(o, "    1  a\n    2  c\n");
    let (o, _, _) = c(&d, "history -s a; history -c; history");
    assert_eq!(o, "");
    let (o, _, _) = c(&d, "history -s 'echo x y'; history -p '!!:$' '!!:0'");
    assert_eq!(o, "y\necho\n");
    let f = d.join("h");
    let (o, _, _) = c(
        &d,
        &format!(
            "history -s one; history -s two; history -w {0}; history -c; history -r {0}; history",
            f.display()
        ),
    );
    assert_eq!(o, "    1  one\n    2  two\n");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "one\ntwo\n");
    let (o, _, _) = c(&d, "history -s a; history -s b; fc -l; fc -ln 1 1");
    assert_eq!(o, "1\t a\n2\t b\n\t a\n");
}

#[test]
fn interactive_session_records_and_expands() {
    let d = scratch("session");
    let hist = d.join(".azsh_history");
    std::fs::write(&hist, "old command\n").unwrap();
    let (o, e, _) = run_in(
        &d,
        &["-i", "--norc"],
        "echo one two\necho !$\n^two^three\nfor i in 1 2\ndo echo $i\ndone\nfc -s two=2 'echo one'\n!nope\nhistory\n",
    );
    assert!(o.starts_with("one two\ntwo\nthree\n1\n2\none 2\n"), "{o}");
    assert!(e.contains("echo two\n"), "{e}");
    assert!(e.contains("!nope: event not found"), "{e}");
    let want = "    1  old command\n    2  echo one two\n    3  echo two\n    4  echo three\n    5  for i in 1 2; do echo $i; done\n    6  echo one 2\n    7  history\n";
    assert!(o.ends_with(want), "{o}");
    // Saved on exit.
    let saved = std::fs::read_to_string(&hist).unwrap();
    assert!(saved.starts_with("old command\necho one two\n"), "{saved}");
    assert!(saved.ends_with("history\n"), "{saved}");
    // HISTCONTROL and HISTFILESIZE.
    let (_, _, _) = run_in(
        &d,
        &["-i", "--norc"],
        "HISTCONTROL=ignoreboth; HISTFILESIZE=3\n secret\nls -d .\nls -d .\n",
    );
    let saved = std::fs::read_to_string(&hist).unwrap();
    assert_eq!(saved.lines().count(), 3, "{saved}");
    assert!(!saved.contains("secret"));
    assert!(saved.ends_with("ls -d .\n"), "{saved}");
}

#[test]
fn startup_files() {
    let d = scratch("startup");
    std::fs::write(d.join(".azshrc"), "echo rc\n").unwrap();
    std::fs::write(d.join(".azsh_profile"), "echo profile\n").unwrap();
    std::fs::write(d.join(".profile"), "echo dotprofile\n").unwrap();
    std::fs::write(d.join(".azsh_logout"), "echo logout\n").unwrap();
    std::fs::write(d.join("other"), "echo other\n").unwrap();
    let (o, _, _) = run_in(&d, &["-i"], "echo cmd\n");
    assert_eq!(o, "rc\ncmd\n");
    let (o, _, _) = run_in(&d, &["-i", "--norc"], "echo cmd\n");
    assert_eq!(o, "cmd\n");
    let (o, _, _) = run_in(&d, &["-i", "--rcfile", "other"], "echo cmd\n");
    assert_eq!(o, "other\ncmd\n");
    // A login shell: profile (not .profile, not the rc), and the logout
    // file when interactive.
    let (o, _, _) = run_in(&d, &["-l", "-i"], "echo cmd\n");
    assert!(o.ends_with("profile\ncmd\nlogout\n"), "{o}");
    assert!(!o.contains("rc\n") && !o.contains("dotprofile"), "{o}");
    let (o, _, _) = run_in(&d, &["--login", "-c", "echo cmd"], "");
    assert!(o.ends_with("profile\ncmd\n"), "{o}");
    let (o, _, _) = run_in(&d, &["-l", "--noprofile", "-c", "echo cmd"], "");
    assert_eq!(o, "cmd\n");
    std::fs::remove_file(d.join(".azsh_profile")).unwrap();
    let (o, _, _) = run_in(&d, &["-l", "-c", "echo cmd"], "");
    assert!(o.ends_with("dotprofile\ncmd\n"), "{o}");
    // Non-interactive scripts read nothing.
    let (o, _, _) = run_in(&d, &[], "echo cmd\n");
    assert_eq!(o, "cmd\n");
    // `exit` in the rc file ends the shell.
    std::fs::write(d.join(".azshrc"), "exit 7\n").unwrap();
    let (_, _, st) = run_in(&d, &["-i"], "echo cmd\n");
    assert_eq!(st, 7);
}

#[test]
fn prompt_expansion() {
    let d = scratch("prompt");
    let (_, e, _) = run_in(
        &d,
        &["-i", "--norc"],
        "PS1='[\\u|$((1+2))|\\$|\\!] '\necho\n",
    );
    // The prompt is written to standard error (`\u` is the user's name
    // from the password file).
    assert!(e.contains("|3|$|2] ") || e.contains("|3|#|2] "), "{e}");
}

#[test]
fn apkg_command_completion() {
    // Needs the apkg daemon; CI has none.
    if azsh::apkg::Mount::open_default(None)
        .and_then(|m| m.which(b"bin/bash"))
        .is_none()
    {
        return;
    }
    let d = scratch("apkg");
    let (o, _, _) = run_in(&d, &["-c", "compgen -c bas"], "");
    assert!(o.lines().any(|l| l == "bash"), "{o}");
    assert!(
        o.lines().all(|l| l.starts_with("bas") && !l.contains('/')),
        "{o}"
    );
}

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

#[test]
fn line_editor_on_a_terminal() {
    use std::io::{Read, Write};
    use std::time::Duration;
    let Some((mut master, slave)) = open_pty() else {
        return;
    };
    let d = scratch("pty");
    std::fs::write(d.join("unique_file.txt"), "").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .args(["-i", "--norc"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &*d)
        .env("PS1", "P> ")
        .current_dir(&*d)
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave)
        .spawn()
        .expect("start azsh");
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
    let keys: &[&[u8]] = &[
        b"echo hel\x02l\x05o\r",                  // C-b, insert, C-e
        b"\x1b[A\x17wor\x01\x1bf\x06X\x04\r",     // Up, C-w, C-a, M-f, C-f, C-d
        b"cat uniq\t\r",                          // a unique completion
        b"echo discarded\x03",                    // C-c
        b"echo \xc3\xa9t\xc3\xa9\x02\x02\x7fe\r", // UTF-8 editing
        b"\x12Xo",                                // reverse search
        b"\r",
        b"exit\r",
    ];
    // Typed before the editor runs, keys would be echoed by the terminal.
    for _ in 0..100 {
        if out.lock().unwrap().windows(3).any(|w| w == b"P> ") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    for k in keys {
        master.write_all(k).unwrap();
        std::thread::sleep(Duration::from_millis(150));
    }
    let status = child.wait().unwrap();
    drop(master);
    let _ = t.join();
    let text = String::from_utf8_lossy(&out.lock().unwrap()).into_owned();
    assert_eq!(status.code(), Some(0), "{text}");
    let lines: Vec<&str> = text.split("\r\n").collect();
    let has = |s: &str| lines.contains(&s);
    assert!(has("hello"), "{text}");
    assert!(text.contains("P> echo Xor"), "{text}");
    assert!(text.contains("cat unique_file.txt "), "{text}");
    assert!(text.contains("^C"), "{text}");
    assert!(!has("discarded"), "{text}");
    assert!(has("eté"), "{text}");
    assert_eq!(lines.iter().filter(|l| **l == "Xor").count(), 2, "{text}");
}

/// `fc` operands and `history` errors as bash 5.3 has them, in an
/// interactive shell whose lines go to the history (outputs from bash).
#[test]
fn fc_and_history_operands() {
    let d = scratch("fcops");
    let script = "echo a\necho b\necho c\nfc -l 3\nfc -l 99 1\nfc -l -2\nfc -l nomatch\n\
                  history -s x\nhistory -s y\nhistory -d -2--1\nhistory 3\nhistory -d abc\n\
                  history 1 2\nhistory -anw\nhistory -z\n";
    let (o, e, _) = run_in(&d, &["--norc", "--noediting", "-i"], script);
    assert_eq!(
        o,
        "a\nb\nc\n1\t echo a\n2\t echo b\n3\t echo c\n1\t echo a\n4\t fc -l 3\n\
         5\t fc -l 99 1\n    7  fc -l nomatch\n    8  x\n    9  history 3\n"
    );
    let e = e.replace("$ ", "");
    let e: Vec<&str> = e
        .lines()
        .filter(|l| !l.contains("job control") && !l.contains("terminal process"))
        .collect();
    assert_eq!(
        e,
        [
            "azsh: fc: no command found",
            "azsh: history: abc: invalid number",
            "azsh: history: too many arguments",
            "azsh: history: cannot use more than one of -anrw",
            "azsh: history: -z: invalid option",
            "history: usage: history [-c] [-d offset] [n] or history -anrw [filename] or history -ps arg [arg...]",
            "exit",
        ]
    );
}

#[test]
fn script_history_loads_expands_and_saves_complete_commands() {
    let d = scratch("script-history");
    let script = "HISTFILE=hist\nHISTIGNORE='history*:#*'\nset -o history\nset -H\n\
                  echo one\nfor i in x y; do\n\techo !!\ndone\nhistory\n";
    std::fs::write(d.join("script"), script).unwrap();
    for (args, input) in [
        (&["script"][..], ""),
        (&["-c", script][..], ""),
        (&[][..], script),
    ] {
        std::fs::write(d.join("hist"), "echo old\n").unwrap();
        let (out, err, status) = run_in(&d, args, input);
        assert_eq!(status, 0, "{err}");
        assert_eq!(err, "\techo echo one\n");
        assert_eq!(
            out,
            "one\necho one\necho one\n    1  echo old\n    2  set -H\n    3  echo one\n    4  for i in x y; do \techo echo one; done\n"
        );
        assert_eq!(
            std::fs::read_to_string(d.join("hist")).unwrap(),
            "echo old\nset -H\necho one\nfor i in x y; do \techo echo one; done\n"
        );
    }
}

#[test]
fn script_history_skips_heredoc_bodies_and_nested_input() {
    let d = scratch("script-history-literal");
    let script = "HISTFILE=hist\nset -o history\nset -H\necho start\n\
                  cat <<EOF\n!!\nEOF\neval 'echo !!'\nset +H\necho !!\nset +o history\n";
    std::fs::write(d.join("hist"), "echo old\n").unwrap();
    let (out, err, code) = run_in(&d, &[], script);
    assert_eq!(
        (out.as_str(), err.as_str(), code),
        ("start\n!!\n!!\n!!\n", "", 0)
    );
    assert_eq!(
        std::fs::read_to_string(d.join("hist")).unwrap(),
        "echo old\n"
    );
}

#[cfg(unix)]
#[test]
fn history_output_files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let d = scratch("history-permissions");
    std::fs::write(d.join("existing"), "previous\n").unwrap();
    std::fs::set_permissions(d.join("existing"), std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::hard_link(d.join("existing"), d.join("original")).unwrap();
    std::os::unix::fs::symlink("existing", d.join("link")).unwrap();
    let (_, err, code) = c(
        &d,
        "umask 000; history -s echo hi; history -a appended; history -w written; history -w link",
    );
    assert_eq!(code, 0, "{err}");
    assert!(d.join("link").is_symlink());
    assert_eq!(std::fs::read(d.join("original")).unwrap(), b"previous\n");
    assert_eq!(
        std::fs::metadata(d.join("original"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o644
    );
    for name in ["appended", "written", "existing"] {
        let path = d.join(name);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600,
            "{name}"
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), "echo hi\n");
    }
}
