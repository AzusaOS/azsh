//! Runs the azsh binary on scripts and checks what it prints.

use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

/// Runs `azsh -c script` with a known `PATH`; returns (stdout, stderr, status).
fn run(script: &str) -> (String, String, i32) {
    run_with(&["-c", script], "")
}

fn run_with(args: &[&str], stdin: &str) -> (String, String, i32) {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_azsh"))
        // `$0`, which error messages start with.
        .arg0("azsh")
        .args(args)
        .env("PATH", "/usr/bin:/bin")
        .env_remove("AZSH_SYSTEM_PATH")
        .env("HOME", "/home/test")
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

fn out(script: &str) -> String {
    run(script).0
}

fn startup_path() -> &'static str {
    if std::path::Path::new("/pkg/main").is_dir()
        && azsh::apkg::Mount::open_default(None).is_some_and(|m| m.provides(b"bin/sh", b"").is_ok())
    {
        "@/bin:@/sbin\n"
    } else {
        "/usr/bin:/bin\n"
    }
}

#[test]
fn path_follows_the_system_mount() {
    assert_eq!(out("echo $PATH"), startup_path());
    if startup_path() == "/usr/bin:/bin\n" {
        let (o, e, st) = run(r#"command -v sh; sh -c 'echo "$PATH"'"#);
        assert_eq!(st, 0, "{e}");
        assert!(matches!(
            o.as_str(),
            "/usr/bin/sh\n/usr/bin:/bin\n" | "/bin/sh\n/usr/bin:/bin\n"
        ));
    }
    let (o, _, _) = run_with(&["--system-path", "-c", "echo $PATH"], "");
    assert_eq!(o, "/usr/bin:/bin\n");
}

#[test]
fn quoting_and_splitting() {
    assert_eq!(
        out(r#"x="a b  c"; for w in $x; do printf '[%s]' "$w"; done"#),
        "[a][b][c]"
    );
    assert_eq!(out(r#"x="a b"; printf '[%s]' "$x""#), "[a b]");
    assert_eq!(
        out(r#"echo 'single $x' "dq \$x" $'tab\there'"#),
        "single $x dq $x tab\there\n"
    );
    assert_eq!(
        out(r#"set -- 1 "2 3"; for a in "$@"; do echo "<$a>"; done"#),
        "<1>\n<2 3>\n"
    );
    assert_eq!(
        out(r#"set --; for a in "$@"; do echo x; done; echo $#"#),
        "0\n"
    );
    assert_eq!(
        out(r#"IFS=,; x="a,,b"; for f in $x; do echo "<$f>"; done"#),
        "<a>\n<>\n<b>\n"
    );
}

#[test]
fn parameter_expansion() {
    assert_eq!(
        out("x=file.tar.gz; echo ${x%.*} ${x%%.*} ${x#*.} ${x##*.} ${#x}"),
        "file.tar file tar.gz gz 11\n"
    );
    assert_eq!(
        out("echo ${u:-def} ${u-d2}; u=; echo [${u:-e}] [${u-f}]"),
        "def d2\n[e] []\n"
    );
    assert_eq!(out("echo ${v:=set}; echo $v"), "set\nset\n");
    assert_eq!(out("w=1; echo ${w:+alt} [${none:+alt}]"), "alt []\n");
    let (_, e, s) = run("echo ${q:?missing}; echo no");
    assert!(e.contains("q: missing"));
    // As bash: such an error ends a `-c` shell with 127.
    assert_eq!(s, 127);
}

#[test]
fn arithmetic() {
    assert_eq!(
        out("echo $((1 + 2 * 3)) $((2 ** 10)) $((7 % 3)) $((1 < 2 ? 5 : 6))"),
        "7 1024 1 5\n"
    );
    assert_eq!(
        out("i=0; while ((i < 5)); do ((i++)); done; echo $i"),
        "5\n"
    );
    assert_eq!(out("x=3; echo $((x *= 2)) $x"), "6 6\n");
}

#[test]
fn control_flow() {
    assert_eq!(
        out("if false; then echo a; elif true; then echo b; else echo c; fi"),
        "b\n"
    );
    assert_eq!(
        out("for i in 1 2 3 4; do [ $i = 2 ] && continue; [ $i = 4 ] && break; echo $i; done"),
        "1\n3\n"
    );
    assert_eq!(
        out("case abc in a*) echo one;& x) echo two;; *) echo three;; esac"),
        "one\ntwo\n"
    );
    assert_eq!(
        out("case z in a) echo a;; *) echo default;; esac"),
        "default\n"
    );
    assert_eq!(
        out("n=0; until [ $n -ge 2 ]; do n=$((n+1)); done; echo $n"),
        "2\n"
    );
    assert_eq!(
        out("[[ abc == a* && -n x ]] && echo yes; [[ ! a < b ]] || echo lt"),
        "yes\nlt\n"
    );
}

#[test]
fn functions_and_locals() {
    assert_eq!(
        out("f() { local x=in; echo \"$1 $x\"; return 4; }; x=out; f arg; echo \"$? $x\""),
        "arg in\n4 out\n"
    );
    assert_eq!(out("function g { echo $#; }; g a b c"), "3\n");
    assert_eq!(
        out("r() { if [ $1 -gt 0 ]; then r $(($1 - 1)); echo $1; fi; }; r 3"),
        "1\n2\n3\n"
    );
}

#[test]
fn pipelines_and_substitution() {
    assert_eq!(out("echo hello | cat | cat"), "hello\n");
    assert_eq!(out("echo \"[$(echo a; echo b)]\" `echo c`"), "[a\nb] c\n");
    assert_eq!(out("echo $(echo $(echo nested))"), "nested\n");
    assert_eq!(out("! false; echo $?; ! true; echo $?"), "0\n1\n");
    assert_eq!(
        out("false | true; echo $?; set -o pipefail; false | true; echo $?"),
        "0\n1\n"
    );
    assert_eq!(out("{ echo out; echo err >&2; } 2>&1 | cat"), "out\nerr\n");
}

#[test]
fn redirections_and_heredocs() {
    let dir = std::env::temp_dir().join(format!("azsh-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("f.txt");
    let f = f.to_str().unwrap();
    assert_eq!(
        out(&format!("echo one > {f}; echo two >> {f}; cat < {f}")),
        "one\ntwo\n"
    );
    assert_eq!(
        out(&format!(
            "set -C; echo x > {f} 2>/dev/null || echo clobber-refused"
        )),
        "clobber-refused\n"
    );
    assert_eq!(out("x=world; cat <<EOF\nhello $x\nEOF"), "hello world\n");
    assert_eq!(out("cat <<'EOF'\nhello $x\nEOF"), "hello $x\n");
    assert_eq!(out("cat <<-EOF\n\tindented\n\tEOF"), "indented\n");
    assert_eq!(out("cat <<< \"here string\""), "here string\n");
    assert_eq!(out("{ echo a >&3; } 3>&1"), "a\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn errors_and_status() {
    let (_, e, s) = run("nosuchcommand_xyz");
    assert_eq!(s, 127);
    assert!(e.contains("nosuchcommand_xyz: command not found"));
    let (_, e, _) = run("nosuchcommand_xyz 2>/dev/null");
    assert_eq!(e, "");
    assert_eq!(run("exit 3").2, 3);
    assert_eq!(run("(exit 300)").2, 44);
    let (o, _, s) = run("set -e; echo a; false; echo b");
    assert_eq!((o.as_str(), s), ("a\n", 1));
    assert_eq!(
        out("set -e; false || true; if false; then :; fi; echo survived"),
        "survived\n"
    );
    let (_, e, s) = run("if true; then");
    assert_eq!(s, 2);
    assert!(e.contains("unexpected end of file"));
}

#[test]
fn builtins() {
    assert_eq!(out("printf '%s=%d|%-3s|%03d\\n' a 5 b 7"), "a=5|b  |007\n");
    assert_eq!(out("echo -n a; echo -e 'b\\tc'"), "ab\tc\n");
    assert_eq!(
        out("echo 'x y z' | { read a b; echo \"$a/$b\"; }"),
        "x/y z\n"
    );
    assert_eq!(
        out("export E=1; sh_env() { :; }; type sh_env cd :"),
        "sh_env is a function\nsh_env () \n{ \n    :\n}\ncd is a shell builtin\n: is a shell builtin\n"
    );
    assert_eq!(out("set -- a b c; shift 2; echo $@"), "c\n");
    assert_eq!(out("eval 'x=5; echo $x'"), "5\n");
    assert_eq!(out("trap 'echo bye' EXIT; echo hi"), "hi\nbye\n");
    assert_eq!(
        out("cd /; pwd; cd - >/dev/null; [ \"$PWD\" != / ] && echo back"),
        "/\nback\n"
    );
}

#[test]
fn script_from_stdin_line_by_line() {
    let (o, _, s) = run_with(
        &[],
        "echo first\nfor i in 1 2\ndo\n  echo $i\ndone\nexit 5\necho never\n",
    );
    assert_eq!(o, "first\n1\n2\n");
    assert_eq!(s, 5);
}

#[test]
fn applets_as_fallback() {
    // An empty PATH: nothing is found, so the built-in applets run.
    let (o, _, s) =
        run("PATH=/nonexistent; type ls; echo abc | wc -c; basename /x/y.rs .rs; dirname /x/y");
    assert_eq!(s, 0);
    assert_eq!(o, "ls is an azsh applet\n4\ny\n/x\n");
    let (o, _, _) = run_with(&["--applet", "basename", "/a/b"], "");
    assert_eq!(o, "b\n");
}

#[test]
fn applets_change_files() {
    let dir = std::env::temp_dir().join(format!("azsh-applets-{}", std::process::id()));
    let d = dir.to_str().unwrap();
    let script = format!(
        "PATH=; mkdir -p {d}/a/b && touch {d}/a/b/f && cp -r {d}/a {d}/c && mv {d}/c {d}/e && ls {d}/e/b && rm -r {d} && ls {d} 2>/dev/null; echo $?"
    );
    assert_eq!(out(&script), "f\n2\n");
}

#[test]
fn posix_option() {
    // `--posix` turns POSIX mode on, and sets POSIXLY_CORRECT.
    let (o, _, _) = run_with(
        &[
            "--posix",
            "-c",
            "shopt -oq posix && echo on; echo $POSIXLY_CORRECT",
        ],
        "",
    );
    assert_eq!(o, "on\ny\n");
}

/// Runs `azsh -c script` with `$AZSH` naming the binary, for scripts that
/// start azsh again.
fn run_nested(script: &str, env: &[(&str, &str)]) -> (String, String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .arg0("azsh")
        .args(["-c", script])
        .env("PATH", "/usr/bin:/bin")
        .env("AZSH", env!("CARGO_BIN_EXE_azsh"))
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .output()
        .expect("start azsh");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

#[test]
fn exported_functions() {
    // bash's exportfunc.tests: `export -f` passes a function on as
    // `BASH_FUNC_name%%`, and the child shell defines it.
    let (o, e, _) = run_nested(
        r#"foo() { echo ok 1; }; export -f foo; "$AZSH" -c foo
foo-a() { echo ok 2; }; export -f foo-a; "$AZSH" -c foo-a
g() ( echo ok 3 ); export -f g; "$AZSH" -c 'g; declare -F g; declare -xF'
export -f nofunc; echo "status $?"
export -nf foo; "$AZSH" -c foo 2>/dev/null || echo "not exported"
declare -F"#,
        &[],
    );
    assert_eq!(
        o,
        "ok 1\nok 2\nok 3\ng\ndeclare -fx foo\ndeclare -fx foo-a\ndeclare -fx g\nstatus 1\nnot exported\n\
         declare -f foo\ndeclare -fx foo-a\ndeclare -fx g\n"
    );
    assert_eq!(e, "azsh: line 4: export: nofunc: not a function\n");
    // A value that is not exactly one definition of that name is refused.
    for bad in [
        "() { echo BAD; }; echo BAD",
        "() { (a)=>\\",
        "foo() { echo BAD; }",
    ] {
        let (o, _, _) = run_nested(r#""$AZSH" -c 'foo; echo $?'"#, &[("BASH_FUNC_foo%%", bad)]);
        assert_eq!(o, "127\n", "{bad}");
    }
    let (o, _, _) = run_nested("foo", &[("BASH_FUNC_foo%%", "() { echo imported; }")]);
    assert_eq!(o, "imported\n");
}

#[test]
fn system_path_from_the_environment() {
    let (o, _, _) = run_nested("echo $PATH", &[("AZSH_SYSTEM_PATH", "1")]);
    assert_eq!(o, "/usr/bin:/bin\n");
    let (o, _, _) = run_nested("echo $PATH", &[("AZSH_SYSTEM_PATH", "")]);
    assert_eq!(o, startup_path());
}

#[test]
fn binary_files_and_directories() {
    // bash's execscript: a binary file is neither run as a script nor
    // sourced.
    let (o, e, st) = run_nested(r#""$AZSH" "$AZSH"; echo $?"#, &[]);
    assert_eq!(o, "126\n");
    assert!(e.ends_with(": cannot execute binary file\n"), "{e}");
    let (o, e, _) = run_nested(r#". "$AZSH"; echo $?"#, &[]);
    assert_eq!(o, "126\n");
    assert!(
        e.contains("line 1: .: /") && e.ends_with(": cannot execute binary file\n"),
        "{e}"
    );
    assert_eq!(st, 0);
}

#[test]
fn options_and_argv0_from_the_environment() {
    // bash's invocation tests: exported SHELLOPTS and BASHOPTS turn those
    // options on in a shell started, before its own options.
    let (o, _, _) = run_nested(
        r#"set -f; shopt -s nullglob; export SHELLOPTS BASHOPTS
"$AZSH" -c 'echo $-; shopt -p nullglob'
"$AZSH" +f -c 'echo $-'"#,
        &[],
    );
    assert_eq!(o, "fhBc\nshopt -s nullglob\nhBc\n");
    let (o, _, _) = run_nested(
        r#""$AZSH" -c 'echo $0 $BASH_ARGV0'"#,
        &[("BASH_ARGV0", "this-azsh")],
    );
    assert_eq!(o, "this-azsh this-azsh\n");
    // A script not in the current directory is looked for in PATH.
    let dir = std::env::temp_dir().join(format!("azsh-script-path-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("myscript"), "echo from path $0\n").unwrap();
    let (o, _, _) = run_nested(
        &format!(r#"cd /; PATH={} "$AZSH" myscript"#, dir.display()),
        &[("AZSH_SYSTEM_PATH", "1")],
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(o, format!("from path {}/myscript\n", dir.display()));
}

#[test]
fn restricted_invocation() {
    // `-r` restricts once the startup files are read.
    let (o, e, s) = run_with(
        &[
            // `BASH_CMDS[x]=sh` needs `sh` in PATH: the host's, not apkg's.
            "--system-path",
            "-r",
            "-c",
            "shopt restricted_shell; echo $-; cd /; echo $?; BASH_CMDS[x]=sh; echo $?",
        ],
        "",
    );
    assert_eq!(o, "restricted_shell    \ton\nhrBc\n1\n0\n");
    assert_eq!(e, "azsh: line 1: cd: restricted\n");
    assert_eq!(s, 0);
    // Without restrictions, `BASH_CMDS` and `BASH_ALIASES` assignments
    // change the hash table and the aliases.
    assert_eq!(
        out("BASH_CMDS[q]=/bin/true; hash -t q; BASH_ALIASES[ll]='echo hi'; alias ll"),
        "/bin/true\nalias ll='echo hi'\n"
    );
}

#[test]
fn print_and_dump_options() {
    let script = "for i in 1 2\n{\n\techo $i; f() { :; }\n}\n\n\n# c\nx=1 # t\ncat <<E\n$x\nE\necho $\"hi\" \"$\"no\"\"\n";
    // bash 5.3's output.
    let (o, e, s) = run_with(&["--pretty-print"], script);
    assert_eq!(
        o,
        "for i in 1 2;\ndo\n    echo $i; f () \n    { \n        :\n    };\ndone\n\nx=1\ncat <<E\n$x\nE\n\necho \"hi\" \"$\"no\"\"\n\n"
    );
    assert_eq!((e.as_str(), s), ("", 0));
    assert_eq!(run_with(&["-D"], script).0, "\"hi\"\n");
    assert_eq!(
        run_with(&["--dump-po-strings", "-c", "echo $\"a\nb\\\"\""], "").0,
        "#: -c:1\nmsgid \"\"\n\"a\\n\"\n\"b\\\\\\\"\"\nmsgstr \"\"\n"
    );
    let (o, e, s) = run_with(&["--pretty-print"], "echo a\nif then\n");
    assert_eq!(o, "echo a\n");
    assert_eq!(
        e,
        "azsh: line 2: syntax error near unexpected token `then'\nazsh: line 2: `if then'\n"
    );
    assert_eq!(s, 1);
    // --verbose is -v, --restricted is -r; --debug is accepted.
    assert_eq!(
        run_with(
            &["--verbose", "--debug", "--restricted", "-c", "echo $-"],
            ""
        ),
        ("hrvBc\n".into(), "echo $-\n".into(), 0)
    );
    let (_, e, s) = run_with(&["--wordexp", "-c", ":"], "");
    assert!(e.starts_with("azsh: --wordexp: invalid option\n"));
    assert_eq!(s, 2);
}

#[test]
fn redirects_restore_closed_descriptors() {
    for redirect in ["3>/dev/null", "3<<<value"] {
        let (_, e, s) = run(&format!("exec 3>&-; : {redirect}; : <&3"));
        assert_eq!(s, 1, "{redirect} {e}");
        assert!(e.contains("Bad file descriptor"));
    }
    let (o, e, s) = run(
        "shopt -s varredir_close; : {fd}>/dev/null; : >&$fd; echo $?; exec {fd}>/dev/null; : >&$fd",
    );
    assert_eq!((o.as_str(), s), ("1\n", 0), "{e}");
}

#[test]
fn closed_stdin_in_pipelines() {
    for stages in ["", "/bin/cat | ", "/bin/cat | /bin/cat | "] {
        let (o, e, s) = run(&format!("exec 0<&-; echo hi | {stages}/bin/cat"));
        assert_eq!((o.as_str(), s), ("hi\n", 0), "{e}");
    }
    let (o, e, s) = run("shopt -s lastpipe; exec 0<&-; echo hi | read x; echo $x; : <&0");
    assert_eq!((o.as_str(), s), ("hi\n", 1), "{e}");
}

#[test]
fn redirection_expands_before_temporary_assignment() {
    let (o, e, s) =
        run(r#"x=1; f(){ echo "$x"; }; x=2 echo builtin >&"$x"; x=2 f >&"$x"; echo "$x""#);
    assert_eq!((o.as_str(), e.as_str(), s), ("builtin\n2\n1\n", "", 0));
}

#[test]
fn temporary_and_local_command_search_paths() {
    let script = r#"
d=$(/bin/mktemp -d) || exit 1
trap '/bin/rm -rf "$d"' EXIT
cd "$d" && /bin/mkdir a b || exit 1
for i in a b; do printf '#!/bin/sh\necho %s\n' "$i" >"$i/probe"; done
/bin/chmod +x a/probe b/probe || exit 1
PATH=a; probe; PATH=b probe; probe
f(){ local PATH=b; probe; }; f; probe
g(){ probe; }; PATH=b g; probe
result=${ local PATH=b; probe; }; echo "$result"; probe
hash -p b/probe probe; PATH=a probe; hash -t probe 2>/dev/null || echo cleared; probe
(PATH=a exec probe)
: >a/denied; denied; echo $?
: >a/second; /bin/cp b/probe b/second; PATH=a:b second
"#;
    let (o, e, s) = run(script);
    assert_eq!(
        (o.as_str(), s),
        ("a\nb\na\nb\na\nb\na\nb\na\na\ncleared\na\na\n126\nb\n", 0),
        "{e}"
    );
    assert!(e.contains("a/denied: Permission denied"), "{e}");
}

#[test]
fn functions_override_special_builtins_outside_posix_mode() {
    assert_eq!(
        out("eval(){ echo func; }; eval echo builtin; set -o posix; eval echo builtin"),
        "func\nbuiltin\n"
    );
}

#[test]
fn script_fallback_uses_exec_environment() {
    let script = r#"d=$(/bin/mktemp -d) || exit 1
trap '/bin/rm -rf "$d"' EXIT
printf '%s\n' 'echo "$hidden:$shown:$tmp:$1"; g' > "$d/script"
/bin/chmod +x "$d/script" || exit 1
hidden=secret; export shown=public; g(){ echo exported; }; export -f g
tmp=prefix "$d/script" first
(trap 'echo stale' EXIT; shopt -s execfail; tmp=exec exec "$d/script" last; echo stale)"#;
    let (o, e, s) = run(script);
    assert_eq!(
        (o.as_str(), e.as_str(), s),
        (
            ":public:prefix:first\nexported\n:public:exec:last\nexported\n",
            "",
            0
        )
    );
}

#[test]
fn fallback_which_respects_explicit_path() {
    let (o, e, s) = run_with(
        &[
            "--system-path",
            "-c",
            r#"PATH=/nonexistent
type ls; which ls; echo $?; which -a ls; echo $?
env PATH=/bin:/usr/bin /usr/bin/printenv PATH
env PATH=@/bin /usr/bin/printenv PATH"#,
        ],
        "",
    );
    assert_eq!(
        (o.as_str(), s),
        (
            "ls is an azsh applet\n1\n1\n/bin:/usr/bin\n/usr/bin:/bin\n",
            0
        ),
        "{e}"
    );
    assert_eq!(e.matches("no ls in (/nonexistent)").count(), 2, "{e}");
}

#[test]
fn invalid_function_names_are_diagnosed_without_expanding_or_ending_the_script() {
    let (o, e, st) = run(r#"function sys$read { echo bad; }
echo $?
'a b c' () { echo bad; }
echo $?
<(:) () { echo bad; }
echo $?
function a=2 { echo "$FUNCNAME"; }
a\=2"#);
    assert_eq!((o.as_str(), st), ("1\n1\n1\na=2\n", 0), "{e}");
    assert_eq!(e.matches("not a valid identifier").count(), 3, "{e}");
}

#[test]
fn posix_special_builtins_take_priority_over_functions_and_temporary_bindings() {
    let (o, e, st) = run(r#"break(){ echo user; }
set -o posix
type -at break
command -V break
v=0
f(){ v=20 return 5; }
v=30 f
echo "$? $v"
g(){ local v; v=40 return 6; }
v=50 g
echo "$? $v"
set +o posix
type -at break"#);
    assert_eq!(
        (o.as_str(), st),
        (
            "builtin\nfunction\nbreak is a special shell builtin\n5 20\n6 20\nfunction\nbuiltin\n",
            0
        ),
        "{e}"
    );
}

#[test]
fn execution_rechecks_cached_paths_in_posix_and_checkhash_modes() {
    let (out, err, status) = run_with(
        &[
            "--system-path",
            "-c",
            r#"
hash -p /no/such/command cat
cat </dev/null 2>/dev/null; echo "$?"
hash -t cat
shopt -s checkhash
cat </dev/null; echo "$?"
hash -t cat
shopt -u checkhash
set -o posix
hash -p /no/such/command cat
cat </dev/null; echo "$?"
hash -t cat"#,
        ],
        "",
    );
    assert_eq!(
        (out.as_str(), err.as_str(), status),
        (
            "127\n/no/such/command\n0\n/usr/bin/cat\n0\n/usr/bin/cat\n",
            "",
            0
        )
    );
}
