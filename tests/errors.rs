//! Error messages and what errors end, in `-c` strings and scripts,
//! compared with bash: the expected outputs (standard output and error
//! merged) were taken from bash 5.3 and are written here as literals,
//! `NAME` standing for what messages start with (`$0` for `-c`, the
//! script's name for a script) and `CWD` for the directory they run in.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static DIR: AtomicUsize = AtomicUsize::new(0);

/// A fresh directory to run in, with the files the tests run.
fn scratch() -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let n = DIR.fetch_add(1, Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!(
        "azsh-{}-{}-{n}",
        env!("CARGO_CRATE_NAME"),
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("d")).unwrap();
    for (name, body, mode) in [
        ("ns.sh", &b"echo noshebang $1\n"[..], 0o755),
        ("bi.sh", b"#!/nonexistent\necho x\n", 0o755),
        ("np.sh", b"echo noperm\n", 0o644),
        ("elf", b"\x7fELF\x02garbage", 0o755),
        ("crlf.sh", b"#!/bin/sh\r\necho x\n", 0o755),
    ] {
        let p = d.join(name);
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    d
}

/// Runs azsh in `dir`; returns its output (standard output and error
/// together, `dir` written `CWD`) and status.
fn run_in(dir: &std::path::Path, args: &[&str], stdin: Stdio) -> (String, i32) {
    let (mut reader, writer) = std::io::pipe().unwrap();
    let mut child = {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_azsh"));
        cmd.arg("--system-path")
            .args(args)
            .current_dir(dir)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", "/home/test")
            .env("TZ", "UTC")
            .env("LC_ALL", "C.UTF-8")
            .env("PS1", "")
            .stdin(stdin)
            .stdout(writer.try_clone().unwrap())
            .stderr(writer);
        cmd.spawn().expect("start azsh")
    };
    let mut out = Vec::new();
    reader.read_to_end(&mut out).unwrap();
    let status = child.wait().unwrap().code().unwrap_or(-1);
    let out = String::from_utf8_lossy(&out).replace(dir.to_str().unwrap(), "CWD");
    (out, status)
}

/// `script` prints `expected` both as `azsh -c script x` and as a script
/// file, and exits with the statuses `(command string, script)`.
fn check(script: &str, expected: &str, (status_c, status_s): (i32, i32)) {
    check_each(script, expected, status_c, expected, status_s);
}

/// As [`check`], with what `-c` and a script print told apart.
fn check_each(script: &str, out_c: &str, status_c: i32, out_s: &str, status_s: i32) {
    let dir = scratch();
    let r = run_in(&dir, &["-c", script, "x"], Stdio::null());
    assert_eq!(
        r,
        (out_c.replace("NAME: ", "x: "), status_c),
        "-c: {script}"
    );
    let _ = std::fs::remove_dir_all(&dir);

    let dir = scratch();
    std::fs::write(dir.join("t.sh"), format!("{script}\n")).unwrap();
    let r = run_in(&dir, &["t.sh"], Stdio::null());
    assert_eq!(
        r,
        (out_s.replace("NAME: ", "t.sh: "), status_s),
        "script: {script}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// An interactive shell names itself, without line numbers, and goes on
/// with its next line after any of these errors.
#[test]
fn interactive_errors() {
    let dir = scratch();
    let input = std::fs::File::open({
        let p = dir.join("input");
        std::fs::write(
            &p,
            "readonly r=1; r=2; echo a\necho b\necho ${x:?oops}; echo c\necho d\n\
             (echo ${x:?}; echo e); echo f $?\necho $((1/0)); echo g\nfoo\n",
        )
        .unwrap();
        p
    })
    .unwrap();
    let (out, status) = run_in(&dir, &["--norc", "-i", "+m"], Stdio::from(input));
    let _ = std::fs::remove_dir_all(&dir);
    // Each line is shown after its prompt (empty), as bash's readline
    // does when input is not a terminal.
    assert_eq!(
        out,
        "readonly r=1; r=2; echo a\nazsh: r: readonly variable\necho b\nb\n\
         echo ${x:?oops}; echo c\nazsh: x: oops\necho d\nd\n\
         (echo ${x:?}; echo e); echo f $?\nazsh: x: parameter null or not set\nf 1\n\
         echo $((1/0)); echo g\nazsh: 1/0: division by 0 (error token is \"0\")\n\
         foo\nazsh: foo: command not found\nexit\n"
    );
    assert_eq!(status, 127);
}

/// Options of the command line: `-O`/`+O`, `-o`, and their errors
/// (named after `$0`, at line 0, as bash).
#[test]
fn command_line_options() {
    let dir = scratch();
    let run = |args: &[&str]| run_in(&dir, args, Stdio::null());
    assert_eq!(
        run(&["-O", "extglob", "-c", "shopt extglob"]),
        ("extglob             \ton\n".into(), 0)
    );
    assert_eq!(
        run(&["+O", "checkhash", "-c", "shopt checkhash"]),
        ("checkhash           \toff\n".into(), 1)
    );
    assert_eq!(
        run(&["-cO", "extglob", "shopt -q extglob && echo on"]),
        ("on\n".into(), 0)
    );
    let (o, s) = run(&["-O", "nosuch", "-c", "echo hi"]);
    assert!(
        o.ends_with(": line 0: nosuch: invalid shell option name\n"),
        "{o}"
    );
    assert_eq!(s, 2);
    let (o, s) = run(&["-o", "nosuch", "-c", "echo hi"]);
    assert!(o.ends_with(": nosuch: invalid option name\n"), "{o}");
    assert_eq!(s, 2);
    assert_eq!(
        run(&["-o", "pipefail", "-c", "false | true; echo $?"]),
        ("1\n".into(), 0)
    );
    let (o, s) = run(&["-O"]);
    assert!(o.starts_with("array_expand_once   \toff\n"), "{o}");
    assert_eq!(s, 0);
    let (o, _) = run(&["+O"]);
    assert!(o.starts_with("shopt -u array_expand_once\n"), "{o}");
    let (o, _) = run(&["+o"]);
    assert!(o.starts_with("set +o allexport\n"), "{o}");
    assert_eq!(run(&["-c", "echo $0 $1", "--", "z"]), ("-- z\n".into(), 0));
    let _ = std::fs::remove_dir_all(&dir);
}

/// `set -t` reading standard input: one line, then exit.
#[test]
fn onecmd_stdin() {
    let dir = scratch();
    let p = dir.join("input");
    std::fs::write(&p, "echo a; echo b\necho c\n").unwrap();
    let input = std::fs::File::open(&p).unwrap();
    assert_eq!(
        run_in(&dir, &["-t"], Stdio::from(input)),
        ("a\nb\n".into(), 0)
    );
    std::fs::write(&p, "set -t; false\necho y\n").unwrap();
    let input = std::fs::File::open(&p).unwrap();
    assert_eq!(run_in(&dir, &[], Stdio::from(input)), (String::new(), 1));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn not_found() {
    check(
        "foo\necho after $?",
        "NAME: line 1: foo: command not found\nafter 127\n",
        (0, 0),
    );
}

#[test]
fn syntax_error_c() {
    check_each(
        "echo a; fi\necho b",
        "NAME: -c: line 1: syntax error near unexpected token `fi'\nNAME: -c: line 1: `echo a; fi'\n",
        2,
        "NAME: line 1: syntax error near unexpected token `fi'\nNAME: line 1: `echo a; fi'\n",
        2,
    );
}

#[test]
fn syntax_error_newline() {
    check_each(
        "echo (",
        "NAME: -c: line 1: syntax error near unexpected token `newline'\nNAME: -c: line 1: `echo ('\n",
        2,
        "NAME: line 1: syntax error near unexpected token `newline'\nNAME: line 1: `echo ('\n",
        2,
    );
}

#[test]
fn syntax_error_eof() {
    check_each(
        "if true; then\necho",
        "NAME: -c: line 3: syntax error: unexpected end of file from `if' command on line 1\n",
        2,
        "NAME: line 3: syntax error: unexpected end of file from `if' command on line 1\n",
        2,
    );
}

#[test]
fn eval_syntax_error() {
    check(
        "echo a\neval \"echo b\necho (\"; echo next $?\necho l2",
        "a\nb\nNAME: eval: line 3: syntax error near unexpected token `newline'\nNAME: eval: line 3: `echo ('\nnext 2\nl2\n",
        (0, 0),
    );
}

#[test]
fn eval_lines() {
    check(
        "echo\neval \"\nfoo\"\nf() {\n  foo\n}\nf",
        "\nNAME: line 3: foo: command not found\nNAME: line 5: foo: command not found\n",
        (127, 127),
    );
}

#[test]
fn source_errors() {
    check(
        "printf 'echo s1\\nfoo\\necho (\\necho no\\n' > w.sh\n. ./w.sh; echo next $?\nfoo",
        "s1\n./w.sh: line 2: foo: command not found\n./w.sh: line 3: syntax error near unexpected token `newline'\n./w.sh: line 3: `echo ('\nnext 2\nNAME: line 3: foo: command not found\n",
        (127, 127),
    );
}

#[test]
fn arith_discard() {
    check(
        "echo $((1/0)); echo next\necho \"st=$?\"",
        "NAME: line 1: 1/0: division by 0 (error token is \"0\")\nst=1\n",
        (0, 0),
    );
}

#[test]
fn arith_messages() {
    check(
        "echo $(( 1/0+3 )); echo $(( 2**-1 )); echo $(( 1+ )); echo $(( 1 2 ))\necho $(( x= )); echo $[4/(2-2)]\n((1/0)); echo st=$?\nlet 1/0; echo st=$?\nfor ((i=1/0;;)); do :; done; echo st=$?",
        "NAME: line 1: 1/0+3 : division by 0 (error token is \"0+3 \")\nNAME: line 2: x= : arithmetic syntax error: operand expected (error token is \"= \")\nNAME: line 3: ((: 1/0: division by 0 (error token is \"0\")\nst=1\nNAME: line 4: let: 1/0: division by 0 (error token is \"0\")\nst=1\nNAME: line 5: ((: i=1/0: division by 0 (error token is \"0\")\nst=1\n",
        (0, 0),
    );
}

#[test]
fn arith_in_function() {
    check(
        "f(){ echo a; echo $((1/0)); echo b; }; f; echo next\necho l2 $?",
        "a\nNAME: line 1: 1/0: division by 0 (error token is \"0\")\nl2 1\n",
        (0, 0),
    );
}

#[test]
fn readonly_assign() {
    check(
        "readonly r=1; r=2; echo next\necho \"st=$?\"",
        "NAME: line 1: r: readonly variable\nst=1\n",
        (0, 0),
    );
}

#[test]
fn readonly_in_function() {
    check(
        "readonly r=1\nf(){ r=2; echo inf; }; f; echo after\necho \"st=$?\"",
        "NAME: line 2: r: readonly variable\nst=1\n",
        (0, 0),
    );
}

#[test]
fn readonly_eval() {
    check(
        "readonly r=1; eval \"r=2; echo a\necho b\"; echo c\necho d $?",
        "NAME: line 1: r: readonly variable\nb\nc\nd 0\n",
        (0, 0),
    );
}

#[test]
fn readonly_subshell() {
    check(
        "readonly r=1; (r=2; echo a); echo b $?; x=$(r=2; echo a); echo c $? $x",
        "NAME: line 1: r: readonly variable\nb 1\nNAME: line 1: r: readonly variable\nc 1\n",
        (0, 0),
    );
}

#[test]
fn readonly_temp() {
    check(
        "readonly r=1; r=2 echo a; echo b $?; r=2 :; echo c $?; r=2 /bin/echo x; echo d $?\nr=2 export r; echo e $?; f(){ echo f; }; r=2 f; echo g $?",
        "NAME: line 1: r: readonly variable\na\nb 0\nNAME: line 1: r: readonly variable\nc 0\nNAME: line 1: r: readonly variable\nx\nd 0\nNAME: line 2: r: readonly variable\ne 0\nNAME: line 2: r: readonly variable\nf\ng 0\n",
        (0, 0),
    );
}

#[test]
fn readonly_other() {
    check(
        "readonly r=1; for r in 1; do echo x; done; echo b $?\nread r <<< x; echo c $?\nr+=2; echo no\nr[1]=2; echo no\na=1 r=2 b=3; echo no\necho $a $b",
        "NAME: line 1: r: readonly variable\nb 1\nNAME: line 2: r: readonly variable\nc 1\nNAME: line 3: r: readonly variable\nNAME: line 4: r: readonly variable\nNAME: line 5: r: readonly variable\n1\n",
        (0, 0),
    );
}

#[test]
fn unset_error() {
    check(
        "echo ${x:?msg}; echo next\necho \"st=$?\"",
        "NAME: line 1: x: msg\n",
        (127, 1),
    );
}

#[test]
fn unset_error_null() {
    check(
        "echo ${x:?}",
        "NAME: line 1: x: parameter null or not set\n",
        (127, 1),
    );
}

#[test]
fn unset_error_subshell() {
    check(
        "(echo ${x:?}); echo $?; x=$(echo ${x:?}); echo $?; eval \"echo \\${x:?}\"; echo $?",
        "NAME: line 1: x: parameter null or not set\n1\nNAME: line 1: x: parameter null or not set\n1\nNAME: line 1: x: parameter null or not set\n",
        (127, 1),
    );
}

#[test]
fn nounset() {
    check(
        "set -u; echo $u; echo next\necho l2 $?",
        "NAME: line 1: u: unbound variable\n",
        (127, 1),
    );
    // Under set -e, `-c` exits 1 too.
    check(
        "set -eu; echo $u; echo next\necho l2 $?",
        "NAME: line 1: u: unbound variable\n",
        (1, 1),
    );
}

#[test]
fn bad_substitution() {
    check(
        "echo a; echo ${x/a}b; echo ${x!}\necho next $?\necho ${a b}; echo no\necho \"${x!y}\"; echo no\necho done $?\nf() { echo ${a b}; }; declare -f f",
        "a\nb\nNAME: line 1: ${x!}: bad substitution\nnext 1\nNAME: line 3: ${a b}: bad substitution\nNAME: line 4: ${x!y}: bad substitution\ndone 1\nf () \n{ \n    echo ${a b}\n}\n",
        (0, 0),
    );
}

#[test]
fn subscript_errors() {
    check_each(
        "echo ${a[1/0]}; echo next\necho l2 $?\na[1/0]=1; echo next\necho l3 $?\ndeclare -i i; i=1/0; echo next\necho l4 $?",
        "NAME: line 1: 1/0: division by 0 (error token is \"0\")\n",
        1,
        "NAME: line 1: 1/0: division by 0 (error token is \"0\")\nl2 1\nNAME: line 3: 1/0: division by 0 (error token is \"0\")\nl3 1\nNAME: line 5: 1/0: division by 0 (error token is \"0\")\nl4 1\n",
        0,
    );
}

#[test]
fn substring_errors() {
    check(
        "x=abc; echo ${x:1/0}; echo next\necho l2 $?\necho ${x:1:-5}; echo next\necho l3 $?",
        "NAME: line 1: x: 1/0: division by 0 (error token is \"0\")\nl2 1\nNAME: line 3: -5: substring expression < 0\nl3 1\n",
        (0, 0),
    );
}

#[test]
fn failglob() {
    check(
        "shopt -s failglob; echo *.zz; echo next\necho \"st=$?\"",
        "NAME: line 1: no match: *.zz\nst=1\n",
        (0, 0),
    );
}

#[test]
fn redirect_errors() {
    check(
        "cat < /nonexist; echo next $?\nf(){ echo f; }; f < /nonexist; echo $?\nx=1 < /nonexist; echo $?\nexport x < /nonexist; echo $?",
        "NAME: line 1: /nonexist: No such file or directory\nnext 1\nNAME: line 2: /nonexist: No such file or directory\n1\nNAME: line 3: /nonexist: No such file or directory\n1\nNAME: line 4: /nonexist: No such file or directory\n1\n",
        (0, 0),
    );
}

#[test]
fn posix_fatal_arith() {
    check(
        "set -o posix; echo $((1/0)); echo next\necho l2 $?",
        "NAME: line 1: 1/0: division by 0 (error token is \"0\")\n",
        (127, 1),
    );
}

#[test]
fn posix_fatal_readonly() {
    check(
        "set -o posix; readonly r=1; r=2; echo next $?\necho no",
        "NAME: line 1: r: readonly variable\n",
        (127, 1),
    );
}

#[test]
fn posix_readonly_temp() {
    check(
        "set -o posix; readonly r; f(){ :; }; r=1 f; echo no\necho l2 $?\nr=1 /bin/true; echo no\necho l3 $?\nr=1 export x; echo no\necho no",
        "NAME: line 1: r: readonly variable\nl2 1\nNAME: line 3: r: readonly variable\nl3 1\nNAME: line 5: r: readonly variable\n",
        (127, 1),
    );
}

#[test]
fn posix_readonly_for() {
    check(
        "set -o posix; readonly r; for r in 1; do :; done; echo no",
        "NAME: line 1: r: readonly variable\n",
        (127, 1),
    );
}

#[test]
fn posix_special_redirect() {
    check(
        "set -o posix; f() { :; }; f > /nonexist/a; echo next $?\n: > /nonexist/a; echo no",
        "NAME: line 1: /nonexist/a: No such file or directory\nnext 1\nNAME: line 2: /nonexist/a: No such file or directory\n",
        (1, 1),
    );
}

#[test]
fn posix_special_usage() {
    check(
        "set -o posix; shift 5; echo next $?\ntrap foo BAR; echo next $?\nset -Z; echo no",
        "NAME: line 1: shift: 5: shift count out of range\nnext 1\nNAME: line 2: trap: BAR: invalid signal specification\nnext 1\nNAME: line 3: set: -Z: invalid option\nset: usage: set [-abefhkmnptuvxBCEHPT] [-o option-name] [--] [-] [arg ...]\n",
        (2, 2),
    );
}

#[test]
fn posix_dot_missing() {
    check(
        "set -o posix; . /nonexist; echo no",
        "NAME: line 1: /nonexist: No such file or directory\n",
        (1, 1),
    );
}

#[test]
fn posix_return() {
    check(
        "return; echo $?\nset -o posix; return; echo no",
        "NAME: line 1: return: can only `return' from a function or sourced script\n2\nNAME: line 2: return: can only `return' from a function or sourced script\n",
        (2, 2),
    );
}

#[test]
fn posix_eval_syntax() {
    check(
        "set -o posix; eval \"(exit 2)\"; echo next $?\neval \"echo (\"; echo no",
        "next 2\nNAME: eval: line 2: syntax error near unexpected token `newline'\nNAME: eval: line 2: `echo ('\n",
        (2, 2),
    );
}

#[test]
fn onecmd_script() {
    check_each("set -t\necho a; echo b\necho c", "a\nb\nc\n", 0, "", 0);
}

#[test]
fn onecmd_line() {
    check_each("set -t; echo a\necho b", "a\nb\n", 0, "a\n", 0);
}

#[test]
fn braceexpand_off() {
    check(
        "set +B; echo {a,b} x{1..3}; set -B; echo {a,b}",
        "{a,b} x{1..3}\na b\n",
        (0, 0),
    );
}

#[test]
fn bare_param_braces() {
    check(
        "x=1 xa=A xb=B; echo $x{a,b} ${x}{a,b} {$x,y}z {a,$x}b $x-{a,b} \"$x\"{a,b} $x{a} $1{a,b}",
        "A B 1a 1b yz ab B 1-a 1-b 1a 1b 1{a} a b\n",
        (0, 0),
    );
}

#[test]
fn keyword() {
    check(
        "set -k; echo a x=1 b; f(){ echo \"[$x]\"; }; f x=5; echo \"[$x]\"; sh -c 'echo $q' q=7; set +k; echo q=1",
        "a b\n[5]\n[]\n7\nq=1\n",
        (0, 0),
    );
}

#[test]
fn hashall_off() {
    check(
        "set +h; ls >/dev/null; hash; echo $?; hash -r; echo $?",
        "NAME: line 1: hash: hashing disabled\n1\nNAME: line 1: hash: hashing disabled\n1\n",
        (0, 0),
    );
}

#[test]
fn cnf_handle() {
    check(
        "command_not_found_handle() { echo \"cnf: $*\"; return 42; }; foo a b; echo $?; ./nonexist x; echo $?\n(foo); echo $?; x=$(foo 1); echo \"$x\"\ncommand_not_found_handle(){ x=5; echo out; return 3; }; foo > o.txt; echo \"st $? x=$x\"; cat o.txt; foo | cat; command_not_found_handle(){ echo \"[$bar]\"; }; bar=1 foo; unset -f command_not_found_handle; foo",
        "cnf: foo a b\n42\nNAME: line 1: ./nonexist: No such file or directory\n127\ncnf: foo\n42\ncnf: foo 1\nst 3 x=cnf: foo 1\nout\nout\n[1]\nNAME: line 3: foo: command not found\n",
        (127, 127),
    );
}

#[test]
fn exec_errors() {
    check(
        "./d; echo $?; d; echo $?; ./np.sh; echo $?; ./ns.sh a; echo $?\n./bi.sh; echo $?; ./elf; echo $?; ./crlf.sh; echo $?; ./nonexist; echo $?",
        "NAME: line 1: ./d: Is a directory\n126\nNAME: line 1: d: command not found\n127\nNAME: line 1: ./np.sh: Permission denied\n126\nnoshebang a\n0\nNAME: ./bi.sh: /nonexistent: bad interpreter: No such file or directory\n126\nNAME: line 2: ./elf: cannot execute binary file: Exec format error\n126\nNAME: ./crlf.sh: /bin/sh^M: bad interpreter: No such file or directory\n126\nNAME: line 2: ./nonexist: No such file or directory\n127\n",
        (0, 0),
    );
}

#[test]
fn exec_dir() {
    check(
        "exec ./d; echo no",
        "NAME: line 1: CWD/d: Is a directory\n",
        (126, 126),
    );
}

#[test]
fn exec_missing() {
    check(
        "exec nosuchcmd; echo no",
        "NAME: line 1: exec: nosuchcmd: not found\n",
        (127, 127),
    );
}

#[test]
fn exec_execfail() {
    check(
        "shopt -s execfail; exec ./np.sh; echo after $?; exec nosuchcmd; echo after $?",
        "NAME: line 1: CWD/np.sh: Permission denied\nafter 126\nNAME: line 1: exec: nosuchcmd: not found\nafter 127\n",
        (0, 0),
    );
}

#[test]
fn errexit_report_error() {
    check(
        "set -e; readonly r; if r=2; then :; fi; echo no\necho l2",
        "NAME: line 1: r: readonly variable\n",
        (1, 1),
    );
}

#[test]
fn errexit_report_error_temp() {
    check(
        "set -e; readonly r; r=2 true; echo no",
        "NAME: line 1: r: readonly variable\n",
        (1, 1),
    );
}

#[test]
fn errexit_report_error_glob() {
    check(
        "set -e; shopt -s failglob; echo *.zz\necho l2",
        "NAME: line 1: no match: *.zz\n",
        (1, 1),
    );
}

#[test]
fn errexit_arith() {
    check(
        "set -e; echo $((1/0)); echo no\necho l2",
        "NAME: line 1: 1/0: division by 0 (error token is \"0\")\nl2\n",
        (0, 0),
    );
}

#[test]
fn errexit_bad_subscript() {
    check(
        "set -e; a=(1); echo ${a[-5]} || echo or; echo no",
        "NAME: line 1: a: bad array subscript\n",
        (1, 1),
    );
}

#[test]
fn posix_exec_redirect() {
    check(
        "set -o posix; exec 3< /nonexist; echo no",
        "NAME: line 1: /nonexist: No such file or directory\n",
        (1, 1),
    );
}

#[test]
fn exec_redirect() {
    check(
        "exec 3< /nonexist; echo next $?",
        "NAME: line 1: /nonexist: No such file or directory\nnext 1\n",
        (0, 0),
    );
}

#[test]
fn nounset_positional() {
    check(
        "set -u; echo $1; echo no\necho l2",
        "NAME: line 1: $1: unbound variable\n",
        (127, 1),
    );
}

#[test]
fn pipeline_discard() {
    check(
        "echo $((1/0)) | cat; echo next $?\nreadonly r; true | r=2; echo next $?",
        "NAME: line 1: 1/0: division by 0 (error token is \"0\")\nnext 0\nNAME: line 2: r: readonly variable\nnext 1\n",
        (0, 0),
    );
}

#[test]
fn special_builtin_assigns() {
    check(
        "x=1 :; echo \"[$x]\"; x=1 export x; echo \"[$x]\"; env | grep ^x=; z=3 eval \"echo \\$z\"; echo \"[$z]\"\nw=4 set -- a; echo \"[$w] $1\"; t=1 export t=2; echo \"[$t]\"; e=1 export -n e; echo \"[$e]\"\nPATH=/nonexistent exec 3>&1; echo \"$PATH\" | head -c 4; echo",
        "[]\n[1]\nx=1\n3\n[]\n[] a\n[2]\n[]\n/usr\n",
        (0, 0),
    );
}

#[test]
fn special_builtin_assigns_posix() {
    check(
        "set -o posix; y=1 :; echo \"[$y]\"; PATH=/nonexistent exec 3>&1; echo \"$PATH\"; a=5 shift; echo \"[$a]\"; shift 4; echo $?",
        "[1]\n/nonexistent\nNAME: line 1: shift: shift count out of range\n[5]\nNAME: line 1: shift: 4: shift count out of range\n1\n",
        (0, 0),
    );
}

#[test]
fn loop_control_outside() {
    check(
        "break; continue 2; f() { break; }; for i in 1; do f; echo in; done; echo $?",
        "NAME: line 1: break: only meaningful in a `for', `while', or `until' loop\nNAME: line 1: continue: only meaningful in a `for', `while', or `until' loop\nNAME: line 1: break: only meaningful in a `for', `while', or `until' loop\nin\n0\n",
        (0, 0),
    );
}

#[test]
fn posix_special_funcdef() {
    check(
        "set -o posix; f() { :; }; export() { :; }; echo no",
        "NAME: line 1: `export': is a special builtin\n",
        (2, 2),
    );
}

#[test]
fn nounset_names() {
    check(
        "set -u; a=(1); declare -A m; echo ${a[5]}; echo no\necho ${m[k]}; echo no\necho ${y:1}; echo no\necho ${y/a/b}; echo no",
        "NAME: line 1: a[5]: unbound variable\n",
        (127, 1),
    );
}

#[test]
fn underscore() {
    check(
        "echo a >/dev/null; x=1; echo \"[$_]\"; echo d > /dev/null; f(){ :; }; echo \"[$_]\"; echo e >/dev/null; [[ 1 ]]; echo \"[$_]\"; echo f g >/dev/null; < /dev/null; echo \"[$_]\"",
        "[]\n[d]\n[e]\n[]\n",
        (0, 0),
    );
}

#[test]
fn compound_lineno() {
    check(
        "r() {\n  [[ $1 =~ $2 ]]\n  echo $?\n}\nr 'a{' 'a{'\ncase x in\n  $((1/0))) ;;\nesac\necho done",
        "NAME: line 2: [[: invalid regular expression `a{': Unmatched \\{\n2\nNAME: line 6: 1/0: division by 0 (error token is \"0\")\ndone\n",
        (0, 0),
    );
}
