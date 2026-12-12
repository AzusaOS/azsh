//! Runs the azsh binary and compares with what bash prints (the expected
//! outputs were taken from bash 5.3 and are written here as literals).

use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static DIR: AtomicUsize = AtomicUsize::new(0);

/// A fresh empty directory to run in.
fn scratch() -> std::path::PathBuf {
    let n = DIR.fetch_add(1, Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!(
        "azsh-{}-{}-{n}",
        env!("CARGO_CRATE_NAME"),
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn run(args: &[&str], stdin: &str) -> (String, i32) {
    let (o, _, s) = run_full(args, stdin);
    (o, s)
}

/// Runs azsh; returns (stdout, stderr, status).
fn run_full(args: &[&str], stdin: &str) -> (String, String, i32) {
    use std::io::Write;
    let dir = scratch();
    let mut child = Command::new(env!("CARGO_BIN_EXE_azsh"))
        // `$0`, which error messages start with.
        .arg0("azsh")
        .arg("--system-path")
        .args(args)
        .current_dir(&dir)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", "/home/test")
        .env("TZ", "UTC")
        .env("LC_ALL", "C.UTF-8")
        .env("PS1", "")
        .env("PS2", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start azsh");
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    let out = child.wait_with_output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

/// `azsh -c script` prints `stdout` and exits with `status`.
fn check(script: &str, stdout: &str, status: i32) {
    let (o, s) = run(&["-c", script], "");
    assert_eq!(o, stdout, "script: {script}");
    assert_eq!(s, status, "status of: {script}");
}

/// As [`check`], with `stdin` as input.
#[allow(dead_code)]
fn check_stdin(script: &str, stdin: &str, stdout: &str, status: i32) {
    let (o, s) = run(&["-c", script], stdin);
    assert_eq!(o, stdout, "script: {script}");
    assert_eq!(s, status, "status of: {script}");
}

/// `script` fed to an interactive shell (where aliases are expanded)
/// prints `stdout`.
#[allow(dead_code)]
fn check_interactive(script: &str, stdout: &str) {
    let (o, _) = run(&["-i"], script);
    assert_eq!(o, stdout, "script: {script}");
}

#[test]
fn arith_for_basic() {
    check(
        r#"for ((i=0; i<3; i++)); do echo $i; done"#,
        r#"0
1
2
"#,
        0,
    );
}

#[test]
fn arith_for_empty_parts() {
    check(
        r#"for ((;;)); do echo x; break; done; for ((i=0;;i++)); { [ $i -ge 2 ] && break; echo $i; }"#,
        r#"x
0
1
"#,
        0,
    );
}

#[test]
fn arith_for_no_semicolon() {
    check(
        r#"for ((i=10; i>0; i-=4)) do echo $i; continue; echo no; done; echo $i"#,
        r#"10
6
2
-2
"#,
        0,
    );
}

#[test]
fn arith_for_nested_continue() {
    check(
        r#"for (( i = 0 ; i < 2 ; i++ ))
do
  for ((j=0;j<3;j++)); do [ $j = 1 ] && continue 2; echo $i$j; done
done"#,
        r#"00
10
"#,
        0,
    );
}

#[test]
fn arith_for_status() {
    check(
        r#"for ((i=0;i<0;i++)); do :; done; echo $?; for ((i=0;i<2;i++)); do false; done; echo $?"#,
        r#"0
1
"#,
        0,
    );
}

#[test]
fn legacy_arith() {
    check(
        r#"echo $[1+2] $[ 3 * (4+1) ] "$[2**3]""#,
        r#"3 15 8
"#,
        0,
    );
}

#[test]
fn select_basic() {
    check_stdin(
        r#"select x in a b; do echo "[$x][$REPLY]"; done; echo rc=$?"#,
        r#"1

3
foo
"#,
        r#"[a][1]
[][3]
[][foo]

rc=1
"#,
        0,
    );
}

#[test]
fn select_positional() {
    check_stdin(
        r#"set -- p q; select x; do echo "$x"; break; done"#,
        r#"2
"#,
        r#"q
"#,
        0,
    );
}

#[test]
fn select_brace_body() {
    check_stdin(
        r#"select v in a b; { echo "$v"; break; }"#,
        r#"2
"#,
        r#"b
"#,
        0,
    );
}

#[test]
fn time_keyword() {
    check(
        r#"TIMEFORMAT='%0R'; time true; time -p true 2>/dev/null; echo ok"#,
        r#"ok
"#,
        0,
    );
}

#[test]
fn time_negation() {
    check(
        r#"TIMEFORMAT=; time true; ! time false; echo $?; time ! true; echo $?; true | PATH=/nonexistent time -p false 2>/dev/null; echo $?"#,
        r#"0
1
127
"#,
        0,
    );
}

#[test]
fn time_pipeline_whole() {
    check(
        r#"TIMEFORMAT=x; { time echo a | tr a b; } 2>&1"#,
        r#"b
x
"#,
        0,
    );
}

#[test]
fn time_formats() {
    check(
        r#"TIMEFORMAT='%%|%0R|%1lR|x'; { time true; } 2>&1 | sed 's/[0-9]/N/g'"#,
        r#"%|N|NmN.Ns|x
"#,
        0,
    );
}

#[test]
fn coproc_basic() {
    check(
        r#"coproc cat; echo hello >&${COPROC[1]}; read line <&${COPROC[0]}; echo $line; [ -n "$COPROC_PID" ] && echo pid; kill $COPROC_PID"#,
        r#"hello
pid
"#,
        0,
    );
}

#[test]
fn coproc_named() {
    check(
        r#"coproc MY { echo from-coproc; }; read l <&${MY[0]}; echo "$l" ${#MY[@]}; wait"#,
        r#"from-coproc 2
"#,
        0,
    );
}

#[test]
fn function_redirect_at_call() {
    check(
        r#"f() { echo "in f: $1"; } >&2; f x 2>/dev/null; echo done; g() { echo g; } > out; g; cat out"#,
        r#"done
g
"#,
        0,
    );
}

#[test]
fn function_names() {
    check(
        r#"function g-h.i:j { echo ok; }; g-h.i:j; fn-name() { echo dash; }; fn-name; a.b() { echo dot; }; a.b; c:d() { echo colon; }; c:d"#,
        r#"ok
dash
dot
colon
"#,
        0,
    );
}

#[test]
fn function_keyword_forms() {
    check(
        r#"function k() { echo k; }; k; function x { echo nob; }; x; function y
{ echo nl; }; y"#,
        r#"k
nob
nl
"#,
        0,
    );
}

#[test]
fn function_compound_bodies() {
    check(
        r#"f() ( echo subshell-fn ); f; g() if true; then echo if-fn; fi; g; h() for i in 1; do echo for-fn; done; h; k() [[ 1 ]]; k; echo $?; m() ((1+1)); m; echo $?"#,
        r#"subshell-fn
if-fn
for-fn
0
0
"#,
        0,
    );
}

#[test]
fn case_leading_paren() {
    check(
        r#"case x in (x) echo paren;; (y|z) echo no;; esac; case x in (a) ;; (*) echo default;; esac; case y in y) ;; esac; echo $?"#,
        r#"paren
default
0
"#,
        0,
    );
}

#[test]
fn brace_and_subshell() {
    check(
        r#"{ echo a; echo b; } | cat; (echo c; echo d) | cat; { echo x; } 2>&1 >/dev/null; echo rc=$?; (echo sub; exit 3); echo $?"#,
        r#"a
b
c
d
rc=0
sub
3
"#,
        0,
    );
}

#[test]
fn negation() {
    check(
        r#"! true; echo $?; ! ! true; echo $?; if ! { false; }; then echo negated; fi; ! (exit 3); echo $?"#,
        r#"1
0
negated
0
"#,
        0,
    );
}

#[test]
fn comments() {
    check(
        r##"echo a; #comment
echo b # comment 'unbalanced
echo c#d '#e' "#f" \#g"##,
        r#"a
b
c#d #e #f #g
"#,
        0,
    );
}

#[test]
fn for_without_in() {
    check(
        r#"set -- 1 2; for x; do echo $x; done; for x
do echo "$x"; done"#,
        r#"1
2
1
2
"#,
        0,
    );
}

#[test]
fn for_brace_body() {
    check(
        r#"for i in 1 2; { echo $i; }"#,
        r#"1
2
"#,
        0,
    );
}

#[test]
fn syntax_error_status() {
    check(r#"echo a; fi"#, r#""#, 2);
}

#[test]
fn syntax_error_eof() {
    check(
        r#"echo before
if true; then"#,
        r#"before
"#,
        2,
    );
}

#[test]
fn set_verbose() {
    check(
        r#"set -v; echo one
echo two 2>/dev/null"#,
        r#"one
two
"#,
        0,
    );
}

#[test]
fn dollar_dash() {
    check(
        r#"echo $-; set -eu; echo $-; set +eu -o pipefail; echo $-"#,
        r#"hBc
ehuBc
hBc
"#,
        0,
    );
}

#[test]
fn aliases_interactive() {
    check_interactive(
        r#"alias a="echo A " b="echo B" c="b"
a b; a c; X=1 c; alias d="a"; d b
d c
alias ls='ls -d' x='x y' y='x'
x 2>/dev/null
echo $?
f() { a f; }; f
alias e=''; e echo empty
"#,
        r#"A echo B
A echo B
B
A echo B
127
A f
"#,
    );
}

#[test]
fn alias_reserved_word() {
    check_interactive(
        r#"alias br='{ echo in brace;'
br }
alias fi=echo
fi word
"#,
        r#"in brace
word
"#,
    );
}

#[test]
fn aliases_shopt_c() {
    check(
        r#"shopt -s expand_aliases
alias a="echo A " b="echo B" c="b"
a b; a c; X=1 c
alias ls='ls -d' x='x y' y='x'
x 2>/dev/null; echo $?
alias e=''; e echo empty
shopt -u expand_aliases
a b 2>/dev/null; echo $?"#,
        r#"A echo B
A echo B
B
127
127
"#,
        0,
    );
}

#[test]
fn print_new_compounds() {
    check(
        r#"f() { for ((i=0;i<2;i++)); do echo $i; done; for ((;;)); do break; done; select x in a b; do :; done; time -p true | cat; coproc N { :; }; wait; echo $[2+3]; }; declare -f f > def; unset -f f; . ./def; f 2>/dev/null </dev/null"#,
        r#"0
1

5
"#,
        0,
    );
}

#[test]
fn alias_not_in_c_by_default() {
    check(
        r#"alias e='echo hi'; e 2>/dev/null; echo $?"#,
        r#"127
"#,
        0,
    );
}

#[test]
fn syntax_error_messages() {
    // As bash: `bash: -c: line 1: ...`, then the line itself.
    let (_, e, s) = run_full(&["-c", "echo a; fi"], "");
    assert_eq!(s, 2);
    assert_eq!(
        e,
        "azsh: -c: line 1: syntax error near unexpected token `fi'\nazsh: -c: line 1: `echo a; fi'\n"
    );
    let (_, e, _) = run_full(&["-c", "echo hi\nif true; then\necho\n"], "");
    assert_eq!(
        e,
        "azsh: -c: line 4: syntax error: unexpected end of file from `if' command on line 2\n"
    );
    let (_, e, _) = run_full(&["-c", "echo \"a\nb"], "");
    assert_eq!(
        e,
        "azsh: -c: line 1: unexpected EOF while looking for matching `\"'\n"
    );
    let (_, e, _) = run_full(&["-c", "a |"], "");
    assert_eq!(
        e,
        "azsh: -c: line 2: syntax error: unexpected end of file\n"
    );
}

#[test]
fn time_reports_to_stderr() {
    let (o, e, s) = run_full(&["-c", "time -p true; time true"], "");
    assert_eq!((o.as_str(), s), ("", 0));
    let lines: Vec<&str> = e.lines().collect();
    assert_eq!(lines.len(), 7, "{e}");
    assert!(lines[0].starts_with("real 0.0"), "{e}");
    assert!(lines[1].starts_with("user "), "{e}");
    assert!(lines[2].starts_with("sys "), "{e}");
    assert_eq!(lines[3], "");
    assert!(lines[4].starts_with("real\t0m0.0"), "{e}");
}

#[test]
fn select_menu_columns() {
    let (_, e, _) = run_full(
        &["-c", "COLUMNS=40; select x in $(seq 1 25); do break; done"],
        "",
    );
    assert_eq!(
        e,
        "1) 1\t 6) 6\t11) 11\t16) 16\t21) 21\n2) 2\t 7) 7\t12) 12\t17) 17\t22) 22\n\
         3) 3\t 8) 8\t13) 13\t18) 18\t23) 23\n4) 4\t 9) 9\t14) 14\t19) 19\t24) 24\n\
         5) 5\t10) 10\t15) 15\t20) 20\t25) 25\n#? "
    );
}
