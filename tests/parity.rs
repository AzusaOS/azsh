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

/// `azsh -c script`: (stdout, stderr, status).
fn run_c(script: &str) -> (String, String, i32) {
    run_in(&[], &["-c", script], "")
}

#[test]
fn printf_long_double() {
    let (o, _, s) = run_c(
        r#"printf '%.20f|%.40g|%.25f\n' 0.1 0.1 1.1; printf '%e|%g|%a\n' 1e400 1e400 1e400
           printf '%a|%A|%a|%Lf\n' 1 3.75 0.1 1.5; printf '%.30f\n' 1e-10
           printf '%f\n' 123456789012345678901234567890; printf '%.0f %.0f %.3e\n' 2.5 3.5 9.9995
           printf '%a|%e|%f\n' 0x1p-16445 0x1p-16445 0x1p-16445; printf '%.3a\n' 0xf.fffffffffffffffp+16380
           printf '%a %a\n' 0x1.8p-16400 0x1p-16382; printf '%.15e|%a\n' 3.141592653589793238462643 3.141592653589793238462643
           printf '%f|%f|%f|%f\n' inf -nan -0 .5; printf '%#g|%.10g|%G|%.3g\n' 1 1.2345678901234567890 1e-300 9999
           printf '%.0e %#.0e %#.0f %.0g %#.0g\n' 5 5 5 5 5; printf '%f %e %g\n' "'a" 12 0x10"#,
    );
    assert_eq!(
        o,
        "0.10000000000000000000|0.1000000000000000000013552527156068805425|1.1000000000000000000216840
1.000000e+400|1e+400|0xd.a763fc8cb9ff9e6p+1325
0x8p-3|0XFP-2|0xc.ccccccccccccccdp-7|1.500000
0.000000000100000000000000000002
123456789012345678899921813504.000000
2 4 1.000e+01
0x0.000000000000001p-16385|3.645200e-4951|0.000000
0x1.000p+16384
0x0.0003p-16385 0x8p-16385
3.141592653589793e+00|0xc.90fdaa22168c235p-2
inf|-nan|-0.000000|0.500000
1.00000|1.23456789|1E-300|1e+04
5e+00 5.e+00 5. 5 5.
97.000000 1.200000e+01 16
"
    );
    assert_eq!(s, 0);
    let (o, e, s) =
        run_c("printf '%f|' 1e400 | cut -c1-20; printf '%f|%g|%f\\n' 1e5000 1e-4950 1e-5000");
    assert_eq!(o, "10000000000000000000\ninf|1.09356e-4950|0.000000\n");
    assert_eq!(e.lines().count(), 3, "{e}");
    assert!(e.contains("printf: 1e5000: Numerical result out of range"));
    assert_eq!(s, 1);
}

#[test]
fn printf_number_errors() {
    let (o, e, s) = run_c("printf '%d|' '1 ' ' 2' 0x1g 08 0X1g; printf '%f|' 0xg '1.5 '; echo");
    assert_eq!(o, "1|2|1|0|1|0.000000|1.500000|\n");
    let msgs: Vec<&str> = e
        .lines()
        .map(|l| l.split_once("printf: ").unwrap().1)
        .collect();
    assert_eq!(
        msgs,
        [
            "1 : invalid number",
            "0x1g: invalid hex number",
            "08: invalid octal number",
            "0X1g: invalid number",
            "0xg: invalid hex number",
            "1.5 : invalid number",
        ]
    );
    assert_eq!(s, 0);
}

#[test]
fn aliases_inside_command_substitutions() {
    check(
        "shopt -s expand_aliases; alias e='echo hi'
         x=`e`; echo \"[$x]\"; y=$(e); echo \"[$y]\"; z=`e;e`; echo $z; alias q='echo `e`'
         q; echo `echo \\`e\\``",
        "[hi]\n[hi]\nhi hi\nhi\nhi\n",
    );
}

#[test]
fn time_of_a_redirected_subshell() {
    // The report goes where the subshell's stderr goes; other commands
    // report to the shell's stderr.
    for (script, lines) in [
        ("time (sleep 0.01) 2>/dev/null", 0),
        ("time -p (:) 2>/dev/null", 0),
        ("time { :; } 2>/dev/null", 4),
        ("time : 2>/dev/null", 4),
        ("time (:) 2>/dev/null | cat", 4),
        ("time (:) >/dev/null", 4),
    ] {
        let (_, e, _) = run_c(script);
        assert_eq!(e.lines().count(), lines, "{script}: {e}");
    }
    let (o, e, s) = run_c("time (echo hi; exit 3) 2>t >&2; echo $?; wc -l < t");
    assert_eq!((o.as_str(), e.as_str(), s), ("3\n5\n", "", 0));
}

#[test]
fn pushd_rotation_after_failed_cd() {
    let (o, _, _) = run_c(
        "mkdir -p a b; pushd -n /nonexist >/dev/null; pushd -n \"$PWD/a\" >/dev/null
         pushd +1 >/dev/null; dirs | wc -w; pushd -1; echo $?; dirs | wc -w; [ \"$PWD\" = \"$(cd a; pwd)\" ] && echo in-a
         cd /; dirs -c; pushd -n /x >/dev/null; pushd; echo $?; dirs; pushd -n /y; pushd -n; echo $?; dirs
         pushd -n +1; echo $?; dirs; pushd +3; echo $?",
    );
    assert_eq!(o, "3\n1\n3\nin-a\n1\n/ /\n/ /y /\n0\n/ /y /\n0\n/ / /\n1\n");
}

#[test]
fn old_arith_printed_back() {
    check(
        "f() { echo $[1+2] \"$[x*2]\" $[ $[1] + 1 ]; echo $((3)); }; declare -f f; x=4; f",
        "f () \n{ \n    echo $[1+2] \"$[x*2]\" $[ $[1] + 1 ];\n    echo $((3))\n}\n3 8 2\n3\n",
    );
}

#[test]
fn alias_with_newline_keeps_line_numbers() {
    let files = [(
        "al.sh",
        "shopt -s expand_aliases\nalias two=\"echo \\$LINENO a\necho \\$LINENO b\"\ntwo\necho $LINENO\n\
         two; echo $LINENO\nf() {\n two\n echo $LINENO\n}\nf\necho $LINENO\n",
    )];
    let (o, _, _) = run_in(&files, &["al.sh"], "");
    assert_eq!(o, "4 a\n4 b\n5\n6 a\n6 b\n6\n8 a\n8 b\n9\n12\n");
}
