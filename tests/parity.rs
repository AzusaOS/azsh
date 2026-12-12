//! Remaining bash parity: variables, scoping, the call stack, patterns,
//! grammar leftovers. Expected outputs come from bash 5.3 (`LC_ALL=C`,
//! `TZ=UTC`).

use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static DIR: AtomicUsize = AtomicUsize::new(0);

/// A fresh directory holding `files` (name, contents).
fn scratch(files: &[(&str, &str)]) -> std::path::PathBuf {
    let n = DIR.fetch_add(1, Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!(
        "azsh-{}-{}-{n}",
        env!("CARGO_CRATE_NAME"),
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    for (name, text) in files {
        std::fs::write(d.join(name), text).unwrap();
    }
    d
}

/// Runs azsh with `args` in a directory holding `files`; returns
/// (stdout, stderr, status).
fn run_in(files: &[(&str, &str)], args: &[&str], stdin: &str) -> (String, String, i32) {
    use std::io::Write;
    let dir = scratch(files);
    let mut child = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .arg("--system-path")
        .args(args)
        .current_dir(&dir)
        .env_clear()
        .env("PATH", "/nonexistent")
        .env("HOME", "/home/test")
        .env("TZ", "UTC")
        .env("LC_ALL", "C")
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

/// `azsh -c script` prints `stdout`.
fn check(script: &str, stdout: &str) {
    let (o, e, _) = run_in(&[], &["-c", script], "");
    assert_eq!(o, stdout, "script: {script}\nstderr: {e}");
}

#[test]
fn declare_array_without_value() {
    check(
        "declare -a e; declare -p e; declare -A f; declare -p f; declare -a g=(); declare -p g
         [[ -v e ]]; echo $? ${#e[@]} ${e-u}; e+=(); declare -p e
         declare -a h; h[0]=1; unset 'h[0]'; declare -p h
         f() { local -a x; declare -p x; local y; declare -p y; }; f
         declare -ai k; declare -p k",
        "declare -a e\ndeclare -A f\ndeclare -a g=()\n1 0 u\ndeclare -a e=()\n\
         declare -a h=()\ndeclare -a x\ndeclare -- y\ndeclare -ai k\n",
    );
}

#[test]
fn declare_capitalize() {
    check(
        r#"declare -c x=hELLO; echo $x; declare -p x; x="foo bar"; echo $x; echo ${x@a}
           declare -c v; v=" hello"; declare -p v; v=ABC; v+=dE; echo $v
           declare -c a; a[1]=abc; a+=(xY); declare -p a
           declare -irxtc n=1; declare -p n
           f() { local -c q=abc; declare -p q; }; f"#,
        "Hello\ndeclare -c x=\"Hello\"\nFoo bar\nc\ndeclare -c v=\" hello\"\nAbcde\n\
         declare -ac a=([1]=\"Abc\" [2]=\"Xy\")\ndeclare -irtxc n=\"1\"\ndeclare -c q=\"Abc\"\n",
    );
}

#[test]
fn case_attributes_exclude_each_other() {
    check(
        "for f in -ul -lu -cl -lc -uc -cu; do declare $f y=aBc; declare -p y; unset y; done
         declare -l y; declare -u y; declare -p y; declare -c y; declare -p y
         declare -c z=1; declare +u z; declare -p z",
        "declare -- y=\"aBc\"\ndeclare -- y=\"aBc\"\ndeclare -- y=\"aBc\"\n\
         declare -- y=\"aBc\"\ndeclare -- y=\"aBc\"\ndeclare -- y=\"aBc\"\n\
         declare -u y\ndeclare -c y\ndeclare -c z=\"1\"\n",
    );
}

#[test]
fn groups_assignments_ignored() {
    check(
        "g=$GROUPS; GROUPS=5; [ $GROUPS = $g ] && echo same; GROUPS[0]=3; GROUPS=(1 2)
         [ $GROUPS = $g ] && echo same; unset GROUPS; echo ${GROUPS-un}; GROUPS=7; echo $GROUPS",
        "same\nsame\nun\n7\n",
    );
}

#[test]
fn dirstack_assignments() {
    check(
        "cd /; pushd -n /a >/dev/null; pushd -n /b >/dev/null
         DIRSTACK[-1]=/z; dirs; DIRSTACK[-3]=/q; dirs; DIRSTACK=([2]=/w x); dirs
         DIRSTACK+=([1]=/k); dirs; DIRSTACK[1]+=/a; dirs; DIRSTACK[5]=/y; echo $?; dirs
         DIRSTACK[0]=/q; pwd; DIRSTACK=(a b); dirs; unset 'DIRSTACK[1]'; dirs
         unset DIRSTACK; dirs; echo \"${DIRSTACK[@]}\"",
        "/ /b /z\n/ /b /z\n/ /b /w\n/ /k /w\n/ /k/a /w\n0\n/ /k/a /w\n/\n/ b /w\n/ b /w\n\
         / b /w\n\n",
    );
}

#[test]
fn test_v_in_compound_expressions() {
    check(
        "x=1; test -v x -a -v y; echo $?; test -v x -o -v y; echo $?; [ ! -v y ]; echo $?
         [ -v x -a ! -v y ]; echo $?; [ \\( -v x \\) ]; echo $?",
        "1\n0\n0\n0\n0\n",
    );
}

#[test]
fn extglob_in_parameter_patterns_needs_the_option() {
    check(
        r#"shopt -u extglob; v="aaa+(a)b"
           echo "${v#+(a)}" "${v%@(b)}" "${v/+(a)/X}" "${v//?(a)/Y}" "${v^^+(a)}"
           shopt -s extglob; echo "${v#+(a)}" "${v%@(b)}" "${v/+(a)/X}" "${v^^+(a)}"
           shopt -s nocasematch; v=ABCabc; echo ${v/b/X} ${v//b/X} ${v#a} ${v%C} ${v^^b} ${v,,B}"#,
        "aaa+(a)b aaa+(a)b aaaXb aaaYb AAA+(A)b\naa+(a)b aaa+(a) X+(a)b AAA+(A)b\n\
         AXCabc AXCaXc ABCabc ABCabc ABCaBc AbCabc\n",
    );
}

#[test]
fn unset_follows_dynamic_scoping() {
    check(
        r#"x=g; f() { local x=1; unset x; echo "f1 ${x-unset}"; x=2; echo "f2 $x"; }; f; echo "top $x"
           inner() { unset x; echo "inner ${x-unset}"; }
           f() { local x=1; inner; echo "f ${x-unset}"; x=3; }; f; echo "top $x"
           x=g; mid() { local x=m; inner; echo "mid ${x-unset}"; }
           f() { local x=1; mid; echo "f ${x-unset}"; }; f; echo "top $x"
           shopt -s localvar_unset
           f() { local x=1; inner; echo "f ${x-unset}"; x=3; }; f; echo "top $x""#,
        "f1 unset\nf2 2\ntop g\ninner g\nf g\ntop 3\ninner 1\nmid 1\nf 1\ntop g\n\
         inner unset\nf unset\ntop g\n",
    );
}

#[test]
fn localvar_inherit() {
    check(
        r#"shopt -s localvar_inherit; declare -i n=5; x=g; declare -a a=(1 2); declare -n r=a
           f() { local x; echo "f ${x-unset}"; local n; n=2+3; echo $n; declare -p n x
                 local a; declare -p a; local r; declare -p r; a+=(3); }
           f; echo "top $x"; declare -p a"#,
        "f g\n5\ndeclare -i n=\"5\"\ndeclare -- x=\"g\"\ndeclare -a a=([0]=\"1\" [1]=\"2\")\n\
         declare -- r=\"a\"\ntop g\ndeclare -a a=([0]=\"1\" [1]=\"2\")\n",
    );
}

const SRC1: &str = r#"echo "in src1: ${FUNCNAME[*]} | ${BASH_SOURCE[*]} | ${BASH_LINENO[*]}"
g() { echo "g: ${FUNCNAME[*]} | ${BASH_SOURCE[*]} | ${BASH_LINENO[*]}"; caller 0; caller 1; }
g
"#;
const MAIN1: &str = r#"f() { source ./src1.sh; }
echo "top: ${FUNCNAME[*]} | ${BASH_SOURCE[*]}"
f
. ./src1.sh
"#;
const LIB: &str = r#"lib() { echo "lib: ${BASH_SOURCE[*]} ${FUNCNAME[*]} ${BASH_LINENO[*]}"; caller 0; inner; }
"#;
const MAIN3: &str = r#". ./lib.sh
inner() { echo "inner: ${BASH_SOURCE[*]} ${FUNCNAME[*]} ${BASH_LINENO[*]}"; caller; caller 1; caller 2; }
lib
"#;

#[test]
fn source_frames_in_a_script() {
    let files = [("src1.sh", SRC1), ("main1.sh", MAIN1)];
    let (o, _, _) = run_in(&files, &["main1.sh"], "");
    assert_eq!(
        o,
        "top:  | main1.sh
in src1: source f main | ./src1.sh main1.sh main1.sh | 1 3 0
g: g source f main | ./src1.sh ./src1.sh main1.sh main1.sh | 3 1 3 0
3 source ./src1.sh
1 f main1.sh
in src1:  | ./src1.sh main1.sh | 4 0
g: g source main | ./src1.sh ./src1.sh main1.sh | 3 4 0
3 source ./src1.sh
4 main main1.sh
"
    );
}

#[test]
fn source_frames_under_c() {
    let files = [("src1.sh", SRC1)];
    let (o, _, _) = run_in(
        &files,
        &["-c", "source ./src1.sh; echo \"[${FUNCNAME[*]}]\""],
        "",
    );
    assert_eq!(
        o,
        "in src1:  | ./src1.sh | 1
g: g source | ./src1.sh ./src1.sh | 3 1
3 source ./src1.sh
[]
"
    );
}

#[test]
fn bash_source_is_where_a_function_was_defined() {
    let files = [("lib.sh", LIB), ("m3.sh", MAIN3)];
    let (o, _, _) = run_in(&files, &["m3.sh"], "");
    assert_eq!(
        o,
        "lib: ./lib.sh m3.sh lib main 3 0
3 main m3.sh
inner: m3.sh ./lib.sh m3.sh inner lib main 1 3 0
1 ./lib.sh
3 main m3.sh
"
    );
    let (o, _, _) = run_in(&files, &["-c", ". ./m3.sh"], "");
    assert_eq!(
        o,
        "lib: ./lib.sh ./m3.sh lib source 3 1
3 source ./m3.sh
inner: ./m3.sh ./lib.sh ./m3.sh inner lib source 1 3 1
1 ./lib.sh
3 source ./m3.sh
"
    );
}

#[test]
fn call_stack_at_top_level_of_a_script() {
    let files = [
        (
            "m2.sh",
            "echo \"[${BASH_LINENO[*]}] [${BASH_SOURCE[*]}] [${FUNCNAME[*]}] ${#FUNCNAME[@]}\"
declare -p FUNCNAME BASH_LINENO BASH_SOURCE
f(){ declare -p FUNCNAME; }; f
. ./s2.sh
",
        ),
        (
            "s2.sh",
            "echo \"s2 [${BASH_LINENO[*]}] [${BASH_SOURCE[*]}] [${FUNCNAME[*]}]\"\n",
        ),
    ];
    let (o, _, _) = run_in(&files, &["m2.sh"], "");
    assert_eq!(
        o,
        "[0] [m2.sh] [] 0
declare -a FUNCNAME
declare -a BASH_LINENO=([0]=\"0\")
declare -a BASH_SOURCE=([0]=\"m2.sh\")
declare -a FUNCNAME=([0]=\"f\" [1]=\"main\")
s2 [4 0] [./s2.sh m2.sh] []
"
    );
}
