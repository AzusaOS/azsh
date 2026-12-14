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
fn ignoreeof_tracks_assignments_and_local_option_restoration() {
    check(
        r#"
IGNOREEOF=0
[[ -o ignoreeof ]] && echo enabled
f() { local -; set +o ignoreeof; echo "${IGNOREEOF-unset}"; }
f
echo "$IGNOREEOF"
unset IGNOREEOF
[[ ! -o ignoreeof ]] && echo disabled
set -o ignoreeof
echo "$IGNOREEOF"
"#,
        "enabled\nunset\n10\ndisabled\n10\n",
        0,
    );
}

#[test]
fn exit_trap_observes_terminating_function_once() {
    check(
        r#"
outer() { inner argument; }
inner() { local value=local; exit 4; }
trap 'echo "$? ${FUNCNAME[*]} $1 $value"; trap "echo again" EXIT; exit 6' EXIT
outer
"#,
        "4 inner outer argument local\n",
        6,
    );
    check(
        "f() { exit 2; }; trap 'echo hidden' EXIT; f >/dev/null",
        "",
        2,
    );
}

#[test]
fn printf_hex_float() {
    check(
        r#"printf "%a|%A|%.2a|%a\n" 1 255.5 1 0; printf "%c|%c|\n" x abc"#,
        r#"0x8p-3|0XF.F8P+4|0x8.00p-3|0x0p+0
x|a|
"#,
        0,
    );
}

#[test]
fn printf_invalid_number() {
    check(
        r#"printf "%d|\n" 12abc 2>/dev/null; echo rc=$?; printf "%d|\n" 99999999999999999999 2>/dev/null; echo rc=$?; printf "%d|%f|\n" abc "" 2>/dev/null; echo rc=$?"#,
        r#"12|
rc=1
9223372036854775807|
rc=1
0|0.000000|
rc=1
"#,
        0,
    );
}

#[test]
fn printf_unsigned_and_floats() {
    check(
        r#"printf "%u %x %o\n" -1 -1 -1; printf "%5.2f|%-8.3e|%+g|%g|%g|%#g|%G\n" 3.14159 1234.5 0.0001 1e-5 123456789 1 1e20"#,
        r#"18446744073709551615 ffffffffffffffff 1777777777777777777777
 3.14|1.234e+03|+0.0001|1e-05|1.23457e+08|1.00000|1E+20
"#,
        0,
    );
}

#[test]
fn printf_number_forms() {
    check(
        r#"printf "%i %d %d %d\n" 0x1f 010 "'A" " 12"; printf "a%zb\n"; echo rc=$?"#,
        r#"31 8 65 12
a
rc=0
"#,
        0,
    );
}

#[test]
fn printf_missing_conversion() {
    check(
        r#"printf "abc%" 2>/dev/null; echo " rc=$?"; printf "%5%|\n" 2>/dev/null; echo " rc=$?"; printf "x%y\n" 2>/dev/null; echo " rc=$?""#,
        r#"abc rc=1
 rc=1
x rc=1
"#,
        0,
    );
}

#[test]
fn printf_reuse_and_missing_args() {
    check(
        r#"printf "%s-%s\n" a b c; printf "%d %s|\n"; printf "%s\n""#,
        r#"a-b
c-
0 |

"#,
        0,
    );
}

#[test]
fn printf_int_flags() {
    check(
        r#"printf "%05d|%-5d|%+d|% d|%.3d|%#o|%#x|%#X|%x|%.0d|\n" 42 42 42 42 7 8 255 255 0 0"#,
        r#"00042|42   |+42| 42|007|010|0xff|0XFF|0||
"#,
        0,
    );
}

#[test]
fn printf_width_precision() {
    check(
        r#"printf "%10.4s|%-6s|\n" abcdefg ab; printf "%*d|%-*d|%.*f|%*s|\n" 5 1 4 2 2 3.14159 -4 x"#,
        r#"      abcd|ab    |
    1|2   |3.14|x   |
"#,
        0,
    );
}

#[test]
fn printf_time() {
    check(
        r#"printf "%(%Y-%m-%d %H:%M:%S %a %b %j)T|%(%s)T\n" 0 86400; TZ=Asia/Tokyo; printf "%(%F %T %Z %z)T\n" 0; TZ=EST5EDT,M3.2.0,M11.1.0; printf "%(%F %T %Z)T\n" 1719835200 1704067200; TZ=UTC0; printf "%(%c)T|%(%D %r)T\n" 1000000000 1000000000"#,
        r#"1970-01-01 00:00:00 Thu Jan 001|86400
1970-01-01 09:00:00 JST +0900
2024-07-01 08:00:00 EDT
2023-12-31 19:00:00 EST
Sun Sep  9 01:46:40 2001|09/09/01 01:46:40 AM
"#,
        0,
    );
}

#[test]
fn printf_v() {
    check(
        r#"printf -v v "%s=%d" x 5; echo "$v"; printf -v w "%b" "a\tb"; echo "$w""#,
        r#"x=5
a	b
"#,
        0,
    );
}

#[test]
fn printf_special_floats() {
    check(
        r#"printf "%f %f %e %F\n" inf nan -0 inf; printf "%.0f %.0f %.0f %.1f\n" 0.5 1.5 2.5 0.25"#,
        r#"inf nan -0.000000e+00 INF
0 2 2 0.2
"#,
        0,
    );
}

#[test]
fn printf_escapes_in_format() {
    check(
        r#"printf "%s\n" "\n"; printf "\x41\u263a\101\0101\n" | od -An -c; printf -- "-%s\n" x; printf "\q|\"|\'|\?|\c|x\n""#,
        r#"\n
   A 342 230 272   A  \b   1  \n
-x
\q|"|'|?|\c|x
"#,
        0,
    );
}

#[test]
fn printf_q() {
    check(
        r##"printf "%q|%q\n" "a
b" "it's"; printf "%q\n" "a b" "" "~x" "x~" "#a" "a#" "a=b" '!"$%&()*+,-./:;<=>?@[\]^_`{|}~' $'\t\x01'"##,
        r#"$'a\nb'|it\'s
a\ b
''
\~x
x~
\#a
a#
a=b
\!\"\$%\&\(\)\*+\,-./:\;\<=\>\?@\[\\\]\^_\`\{\|\}~
$'\t\001'
"#,
        0,
    );
}

#[test]
fn printf_upper_q() {
    check(
        r#"printf "%Q|\n" "a b"; printf "%.3Q|%.3q|\n" "a b c" "a b c""#,
        r#"a\ b|
a\ b|a\ |
"#,
        0,
    );
}

#[test]
fn printf_b() {
    check(
        r#"printf "%b|\n" "a\0101b" "\101" "\q" "\x41\u00e9"; printf "%b|\n" "a\cb" "x"; echo; printf "%s|%b|\n"; printf "%3c|%-3c|\n" a b"#,
        r#"aAb|
A|
\q|
Aé|
a
||
  a|b  |
"#,
        0,
    );
}

#[test]
fn echo_options() {
    check(
        r#"echo -n a; echo -e 'b\tc'; echo -E 'd\te'; echo -ne 'x\n'; echo -en 'y\n'; echo -e '\0101\101\c'; echo z; echo -- -n; echo -nx; echo - ; echo -e '\u00e9\x41'; echo -e 'a\cb'; echo -eE 'n\tm'; echo -Ee 'n\tm'"#,
        r#"ab	c
d\te
x
y
A\101z
-- -n
-nx
-
éA
an\tm
n	m
"#,
        0,
    );
}

#[test]
fn getopts_basic() {
    check(
        r#"set -- -a -xb val -cb; while getopts ab:c o 2>/dev/null; do echo "$o [$OPTARG] $OPTIND"; done; echo "end $o [$OPTARG] $OPTIND""#,
        r#"a [] 2
? [] 2
b [val] 4
c [] 4
? [] 5
end ? [] 5
"#,
        0,
    );
}

#[test]
fn getopts_silent() {
    check(
        r#"set -- -ab1 -x -b; while getopts :ab: o; do echo "$o [$OPTARG] $OPTIND"; done; echo "end $o [${OPTARG-unset}] $OPTIND""#,
        r#"a [] 1
b [1] 2
? [x] 3
: [b] 4
end ? [unset] 4
"#,
        0,
    );
}

#[test]
fn getopts_double_dash_and_reset() {
    check(
        r#"getopts a o -- -a; echo "$? $o $OPTIND"; OPTIND=1; getopts a o -a -- x; echo "$? $o $OPTIND"; getopts a o -a -- x; echo "$? $o $OPTIND""#,
        r#"1 ? 2
0 a 2
1 ? 3
"#,
        0,
    );
}

#[test]
fn getopts_opterr_and_usage() {
    check(
        r#"OPTERR=0; getopts a o -z; echo "$o ${OPTARG-u}"; getopts 2>/dev/null; echo $?"#,
        r#"? u
2
"#,
        0,
    );
}

#[test]
fn getopts_in_function() {
    check(
        r#"f() { local OPTIND; while getopts "n:v" opt; do echo "$opt=$OPTARG"; done; shift $((OPTIND-1)); echo "rest: $*"; }; f -v -n 3 a b; f -n4 c"#,
        r#"v=
n=3
rest: a b
n=4
rest: c
"#,
        0,
    );
}

#[test]
fn cd_logical_physical() {
    check(
        r#"mkdir -p d1/d2 d3; ln -s d1/d2 lnk; b=$PWD; cd lnk; basename "$(pwd)"; basename "$(pwd -P)"; cd ..; echo "${PWD#$b}"; cd - >/dev/null; basename "$PWD"; cd -P lnk; basename "$PWD"; echo "${OLDPWD#$b}""#,
        r#"lnk
d2

lnk
lnk

"#,
        0,
    );
}

#[test]
fn cd_cdpath() {
    check(
        r#"mkdir -p d1/d2; base=$PWD; CDPATH=$base/d1 cd d2 | sed "s|$base|B|"; CDPATH=$base/d1 cd d2 >/dev/null; echo $?; CDPATH=:/tmp cd /; cd "$base"; CDPATH=:/x cd d1; echo $PWD | sed "s|$base|B|""#,
        r#"B/d1/d2
0
B/d1
"#,
        0,
    );
}

#[test]
fn cd_errors() {
    check(
        r#"HOME=$PWD; cd; OLDPWD= ; cd -; echo $?; cd /nonexist 2>/dev/null; echo $?; unset OLDPWD; cd - 2>/dev/null; echo $?; cd a b 2>/dev/null; echo $?; unset HOME; cd 2>/dev/null; echo $?"#,
        r#"
0
1
1
2
1
"#,
        0,
    );
}

#[test]
fn cd_dotdot() {
    check(
        r#"mkdir -p d1/d2 d3; base=$PWD; cd d1/../d3; echo ${PWD#$base}; cd ./../d1/./d2//..; echo ${PWD#$base}; cd /; pwd; cd //; pwd; cd ///tmp; pwd"#,
        r#"/d3
/d1
/
//
/tmp
"#,
        0,
    );
}

#[test]
fn pushd_popd_dirs() {
    check(
        r#"mkdir -p d1 d3; HOME=$PWD; pushd d1; pushd ../d3; dirs; dirs -v; dirs -p; dirs +1; pushd; popd; popd; popd 2>/dev/null; echo $?"#,
        r#"~/d1 ~
~/d3 ~/d1 ~
~/d3 ~/d1 ~
 0  ~/d3
 1  ~/d1
 2  ~
~/d3
~/d1
~
~/d1
~/d1 ~/d3 ~
~/d3 ~
~
1
"#,
        0,
    );
}

#[test]
fn pushd_errors() {
    check(
        r#"popd 2>/dev/null; echo $?; pushd 2>/dev/null; echo $?; pushd nonexist 2>/dev/null; echo $?; dirs -c; dirs | sed "s|$PWD|X|""#,
        r#"1
1
1
X
"#,
        0,
    );
}

#[test]
fn type_forms() {
    check(
        r#"f(){ :; }; type -t f if echo cat nosuch; echo "rc=$?"; type -p cat echo f; echo "rc=$?"; type -P echo; type if echo; type -a echo | head -2; type -f f 2>/dev/null; echo $?; type nosuch 2>/dev/null; echo $?"#,
        r#"function
keyword
builtin
file
rc=1
/usr/bin/cat
rc=0
/usr/bin/echo
if is a shell keyword
echo is a shell builtin
echo is a shell builtin
echo is /usr/bin/echo
1
1
"#,
        0,
    );
}

#[test]
fn command_forms() {
    check(
        r#"f(){ echo func; }; command -v f if echo cat nosuch; echo "rc=$?"; command -V if echo cat; echo "rc=$?"; command -v nosuch; echo $?; command -p printf "%s\n" hi; command f 2>/dev/null; echo $?; command echo builtin"#,
        r#"f
if
echo
/usr/bin/cat
rc=0
if is a shell keyword
echo is a shell builtin
cat is /usr/bin/cat
rc=0
1
hi
127
builtin
"#,
        0,
    );
}

#[test]
fn unset_path_clears_the_hash_and_does_not_restore_apkg() {
    check(
        r#"hash -p /bin/sh sh
unset PATH
command -v sh || echo missing
printf '#!/bin/sh\necho local\n' > local-command
/bin/chmod +x local-command
local-command
hash -r
hash local-command && echo found
compgen -c local-comm"#,
        "missing\nlocal\nfound\nlocal-command\n",
        0,
    );
}

#[test]
fn hash_forms() {
    check(
        r#"hash -t cat 2>/dev/null; echo $?; hash cat; hash -t cat; hash -l; hash -p /bin/foo bar; hash -t bar; hash -d bar; hash -t bar 2>/dev/null; echo $?; hash; hash -r; hash"#,
        r#"1
/usr/bin/cat
builtin hash -p /usr/bin/cat cat
/bin/foo
1
hits	command
   1	/usr/bin/cat
hash: hash table empty
"#,
        0,
    );
}

#[test]
fn set_o_listing() {
    check(
        r#"set -o; set +o"#,
        r#"allexport      	off
braceexpand    	on
emacs          	off
errexit        	off
errtrace       	off
functrace      	off
hashall        	on
histexpand     	off
history        	off
ignoreeof      	off
interactive-comments	on
keyword        	off
monitor        	off
noclobber      	off
noexec         	off
noglob         	off
nolog          	off
notify         	off
nounset        	off
onecmd         	off
physical       	off
pipefail       	off
posix          	off
privileged     	off
verbose        	off
vi             	off
xtrace         	off
set +o allexport
set -o braceexpand
set +o emacs
set +o errexit
set +o errtrace
set +o functrace
set -o hashall
set +o histexpand
set +o history
set +o ignoreeof
set -o interactive-comments
set +o keyword
set +o monitor
set +o noclobber
set +o noexec
set +o noglob
set +o nolog
set +o notify
set +o nounset
set +o onecmd
set +o physical
set +o pipefail
set +o posix
set +o privileged
set +o verbose
set +o vi
set +o xtrace
"#,
        0,
    );
}

#[test]
fn set_options() {
    check(
        r#"set -o pipefail -o noglob; set +o | grep -E "pipefail|noglob"; echo $-; set -eu; echo $-; set +eu; set -vx -; echo $-; set -o nosuch 2>/dev/null; echo $?; set -Q 2>/dev/null; echo $?; set -o emacs; set -o vi; set -o | grep -E "^(emacs|vi) ""#,
        r#"set -o noglob
set -o pipefail
fhBc
efhuBc
fhBc
2
2
emacs          	off
vi             	on
"#,
        0,
    );
}

#[test]
fn set_allexport() {
    check(
        r#"set -a; X=1; env | grep "^X="; set +a; Y=2; env | grep "^Y="; echo done"#,
        r#"X=1
done
"#,
        0,
    );
}

#[test]
fn set_positional() {
    check(
        r#"set -- a b c; set -- ; echo $#; set x y; echo $1$2; set - z; echo $1"#,
        r#"0
xy
z
"#,
        0,
    );
}

#[test]
fn test_v_o() {
    check(
        r#"test -v HOME; echo $?; test -v NOPE; echo $?; X=; [ -v X ]; echo $?; set -- a; [ -v 1 ]; echo $?; [ -v 2 ]; echo $?; set -o pipefail; [ -o pipefail ]; echo $?; [ -o noglob ]; echo $?; [ -o nosuch ]; echo $?"#,
        r#"0
1
0
0
1
0
1
1
"#,
        0,
    );
}

#[test]
fn test_files() {
    check(
        r#"touch f1; [ f1 -ef f1 ]; echo $?; [ f1 -ef . ]; echo $?; [ -O f1 ]; echo $?; [ -G f1 ]; echo $?; [ -R HOME ]; echo $?"#,
        r#"0
1
0
0
1
"#,
        0,
    );
}

#[test]
fn test_argument_counts() {
    check(
        r#"[ a \< b ]; echo $?; [ 1 -eq 1 -a 2 -gt 1 ]; echo $?; [ ! -z a ]; echo $?; [ \( a = a \) -o b ]; echo $?; [ -e ]; echo $?; [ = ]; echo $?; [ -z ]; echo $?; [ ! ]; echo $?; [ \( a \) ]; echo $?; [ ! a = b ]; echo $?; [ a -a b ]; echo $?; [ "" -o "" ]; echo $?; [ \( ]; echo $?"#,
        r#"0
0
0
0
0
0
0
0
0
0
0
1
0
"#,
        0,
    );
}

#[test]
fn test_errors() {
    check(
        r#"[ a b ] 2>/dev/null; echo $?; [ a b c ] 2>/dev/null; echo $?; [ 1 -eq x ] 2>/dev/null; echo $?; [ a b c d e ] 2>/dev/null; echo $?; [ a 2>/dev/null; echo $?"#,
        r#"2
2
2
2
2
"#,
        0,
    );
}

#[test]
fn enable_disable() {
    check(
        r#"enable -n echo; echo hi 2>/dev/null; type -t echo; enable echo; echo back; enable -n test; enable -n; enable -a | head -3; enable nosuch 2>/dev/null; echo $?"#,
        r#"hi
file
back
enable -n test
enable .
enable :
enable [
1
"#,
        0,
    );
}

/// `help` prints azsh's own texts, from `azsh::help`.
#[test]
fn help_texts() {
    use azsh::help::{TOPICS, find, manual, page};
    let (o, s) = run(&["-c", "help cd; help -m 'comp*'; help -d bg fg"], "");
    let mut want = page(find("cd").unwrap());
    // Topics of one call are separated by a blank line.
    for (i, n) in ["compgen", "complete", "compopt"].iter().enumerate() {
        if i > 0 {
            want.push('\n');
        }
        want.push_str(&manual(find(n).unwrap()));
    }
    want.push_str("bg - Resume stopped jobs in the background.\n");
    want.push_str("fg - Bring a job to the foreground.\n");
    assert_eq!(o, want);
    assert_eq!(s, 0);
    // With no pattern: every topic, with its summary.
    let (o, s) = run(&["-c", "help"], "");
    assert_eq!(s, 0);
    for t in TOPICS {
        assert!(
            o.lines()
                .any(|l| l.trim_start().starts_with(t.name) && l.ends_with(t.summary)),
            "{} missing from `help`",
            t.name
        );
    }
    let (o, s) = run(&["-c", "help -s readarray"], "");
    assert_eq!(
        o,
        format!("readarray: {}\n", find("readarray").unwrap().synopsis)
    );
    assert_eq!(s, 0);
}

#[test]
fn help_lines() {
    check(
        r#"help -s cd pwd; help nosuchxyz >/dev/null 2>&1; echo $?"#,
        r#"cd: cd [-L|[-P [-e]]] [-@] [dir]
pwd: pwd [-LP]
1
"#,
        0,
    );
}

#[test]
fn caller_logout() {
    check(
        r#"caller; echo $?; logout 2>/dev/null; echo $?; f(){ caller; caller 0; g; }; g(){ caller 0; caller 1; caller 2; echo $?; }; f | sed "s|$0\$|ZERO|""#,
        r#"1
1
1 NULL
1 f ZERO
1
"#,
        0,
    );
}

#[test]
fn dirstack_array() {
    check(
        r#"mkdir d1; b=$PWD; echo ${DIRSTACK[@]} | sed "s|$b|B|g"; pushd d1 >/dev/null; echo ${DIRSTACK[@]} ${#DIRSTACK[@]} | sed "s|$b|B|g"; popd >/dev/null; echo ${#DIRSTACK[@]}"#,
        r#"B
B/d1 B 2
1
"#,
        0,
    );
}

#[test]
fn hash_hits() {
    check(
        r#"hash cat; hash; cat </dev/null; cat </dev/null; hash; hash -p /bin/true t; hash | grep true"#,
        r#"hits	command
   0	/usr/bin/cat
hits	command
   2	/usr/bin/cat
   0	/bin/true
"#,
        0,
    );
}

#[test]
fn source_forms() {
    check(
        r#"source nosuchfile 2>/dev/null; echo $?; echo 'echo sourced $# $1' > sf; . ./sf arg; source sf; PATH=.:$PATH source sf; source -- sf x"#,
        r#"1
sourced 1 arg
sourced 0
sourced 0
sourced 1 x
"#,
        0,
    );
}

#[test]
fn read_options() {
    check(
        r#"read -N 5 a b <<< "ab cd ef"; echo "[$a][$b]"; read -n 4 a b <<< "a b c d"; echo "[$a][$b]"; read -d : a b <<< "x y:z"; echo "[$a][$b] $?""#,
        r#"[ab cd][]
[a][b]
[x][y] 0
"#,
        0,
    );
}

#[test]
fn read_eof_timeout() {
    check(
        r#"printf "abc" | { read x; echo "$? [$x]"; }; read -t 0 x < /dev/null; echo "t0 $?"; sleep 1 | { read -t 0.2 x; echo "to $? [$x]"; }"#,
        r#"1 [abc]
t0 0
to 142 []
"#,
        0,
    );
}

#[test]
fn read_n_and_backslash() {
    check(
        r#"printf "ab" | { read -N 5 x; echo "$? [$x]"; }; read -n 0 x <<< "abc"; echo "n0 $? [$x]"; read -r x <<< "a\\b"; echo "[$x]"; read x <<< "a\\b"; echo "[$x]""#,
        r#"1 [ab]
n0 0 []
[a\b]
[ab]
"#,
        0,
    );
}

#[test]
fn read_fd_prompt_delim() {
    check(
        r#"read -u 3 x 3<<< "fd3"; echo "[$x]"; read -p "prompt> " x <<< "y"; echo "[$x]"; IFS=: read -N 5 a b <<< "a:b:cd"; echo "[$a][$b]"; read -n 2 -d b x <<< abc; echo "[$x]"; read -t -1 x <<< a 2>/dev/null; echo $?; read -rn1 c <<< "xyz"; echo $c; read -u 9 x 2>/dev/null; echo $?"#,
        r#"[fd3]
[y]
[a:b:c][]
[a]
1
x
1
"#,
        0,
    );
}

#[test]
fn alias_builtin() {
    check(
        r#"alias ls='ls -d' x="it's"; alias; alias ls x; unalias ls; alias ls 2>/dev/null; echo $?; unalias nosuch 2>/dev/null; echo $?; unalias -a; alias; echo end"#,
        r#"alias ls='ls -d'
alias x='it'\''s'
alias ls='ls -d'
alias x='it'\''s'
1
1
end
"#,
        0,
    );
}

#[test]
fn caller_in_script() {
    let dir = scratch();
    let script = dir.join("c.sh");
    std::fs::write(&script, "f(){ caller; caller 0; }\nf\n").unwrap();
    let script = script.to_str().unwrap().to_string();
    let (o, s) = run(&[&script], "");
    assert_eq!(o, format!("2 {script}\n2 main {script}\n"));
    assert_eq!(s, 0);
}

#[test]
fn read_character_counts_and_implicit_reply() {
    for opt in ["-n", "-N"] {
        let cmd = format!("read {opt} 1 x; read {opt} 1 y; read z; echo \"$x:$y:$z\"");
        assert_eq!(
            run(&["-c", &cmd], "あ😀AB\n"),
            ("あ:😀:AB\n".to_string(), 0)
        );
        let cmd = format!("LC_ALL=C read {opt} 1 x; read y; printf %s \"$x\" | /usr/bin/wc -c");
        assert_eq!(run(&["-c", &cmd], "あAB\n"), ("1\n".to_string(), 0));
    }
    assert_eq!(
        run(
            &[
                "-c",
                r#"read -r; echo "[$REPLY]"; read -r x; echo "[$x]"; read -rd '' x; echo "[$x]"; read y; echo "[$y]""#
            ],
            "  abc  \n a\0b \nc\0d\n"
        ),
        ("[  abc  ]\n[ab]\n[c]\n[d]\n".to_string(), 0)
    );
}

#[test]
fn builtin_io_errors() {
    let (o, e, s) = run_full(
        &[
            "-c",
            "x=old; read x < .; echo \"$?:$x\"; echo test >/dev/full",
        ],
        "",
    );
    assert_eq!((o.as_str(), s), ("1:old\n", 1));
    assert!(e.contains("read error") && e.contains("write error"), "{e}");
}

#[test]
fn source_explicit_path_and_eval_terminator() {
    check(
        r#"mkdir inc; echo 'echo path "$1"' >inc/rc; echo 'echo local' >rc
source -p missing:inc rc hello; . -pinc rc world
source -p missing rc 2>/dev/null; echo $?
eval -- echo evaluated"#,
        "path hello\npath world\n1\nevaluated\n",
        0,
    );
}

#[test]
fn posix_startup_and_source_search() {
    let (o, e, s) = run_full(
        &[
            "--posix",
            "-c",
            r#"alias a='echo expanded'
a
shopt -q expand_aliases inherit_errexit shift_verbose && echo enabled
echo 'echo local' >localrc; . localrc; echo unreachable"#,
        ],
        "",
    );
    assert_eq!((o.as_str(), s), ("expanded\nenabled\n", 1), "{e}");
    assert!(e.contains("localrc"));
}

#[test]
fn cd_checks_components_and_obeys_shopt() {
    let (o, e, s) = run_full(
        &[
            "-c",
            r#": >regular
cd regular/..; echo $?
cd missing/..; echo $?
mkdir target; project=target; shopt -s cdable_vars shift_verbose
cd project && echo "${PWD##*/}"; shift 3"#,
        ],
        "",
    );
    assert_eq!((o.as_str(), s), ("1\n1\ntarget\ntarget\n", 1), "{e}");
    assert!(e.contains("shift count out of range"), "{e}");
}

#[test]
fn wait_checks_the_destination_before_consuming_a_child() {
    let (out, err, status) = run_full(
        &[
            "-c",
            r#"readonly v; (exit 3) & pid=$!; wait -n -p v; echo "$?"; wait "$pid""#,
        ],
        "",
    );
    assert_eq!(out, "1\n");
    assert_eq!(
        err,
        "azsh: line 1: wait: v: cannot unset: readonly variable\n"
    );
    assert_eq!(status, 3);
}

#[test]
fn control_builtins_accept_end_of_options_before_a_count() {
    check(
        r#"for i in a b; do echo "$i"; break --; done
for i in a b; do for j in 1 2; do echo "$i$j"; continue -- 2; done; done
for i in a b; do for j in 1 2; do echo "$i$j"; break -- 2; done; done
f() { return -- 7; }; f; echo $?"#,
        "a\na1\nb1\na1\n7\n",
        0,
    );
}

#[test]
fn explicit_posix_mode_keeps_an_existing_variable_value() {
    check(
        r#"POSIXLY_CORRECT=custom; set -o posix; echo "$POSIXLY_CORRECT"
set +o posix; echo "${POSIXLY_CORRECT-unset}"; set -o posix; echo "$POSIXLY_CORRECT""#,
        "custom\nunset\ny\n",
        0,
    );
}

#[test]
fn printf_n_counts_bytes_per_format_pass() {
    check(
        r#"printf 'abc%n' len; echo "<$len>"
printf -v out '%s:%n' abc x é y; echo "$x $y <$out>"
printf 'a%n%%b%nc' first last; echo " <$first><$last>"
printf '%n_'; printf '%n_' ''; echo"#,
        "abc<3>\n4 3 <abc:é:>\na%bc <1><3>\n__\n",
        0,
    );
    let (out, err, status) = run_full(
        &[
            "-c",
            r#"printf 'ab\n%d%n' bad n; echo ":$? $n"; printf 'abc%nmore' 'bad-name'"#,
        ],
        "",
    );
    assert_eq!(out, "ab\n0:1 4\nabc");
    assert!(err.contains("bad: invalid number"), "{err}");
    assert!(
        err.contains("bad-name") && err.contains("not a valid identifier"),
        "{err}"
    );
    assert_eq!(status, 1);
}

#[test]
fn read_assigns_array_destinations_in_order_once() {
    check(
        r#"v=(one two); i=0
read -r 'v[i++]' 'v[i++]' <<< 'new last field'
echo "$? $i <${v[0]}> <${v[1]}>"
read -r i 'v[$i+1]' <<< '2 third'; echo "$? ${v[3]}"
read -r 'v[-1]' <<< changed; echo "${v[3]}"
declare -A m; k='two words'
read -r 'm[$k]' <<< value; printf -v 'm[$k]' '%s!' "${m[$k]}"; echo "${m[$k]}""#,
        "0 2 <new> <last field>\n0 third\nchanged\nvalue!\n",
        0,
    );
}

#[test]
fn read_exact_and_zero_counts_use_the_requested_destination() {
    check(
        r#"i=0; read -r -N3 'a[i++]' 'a[i++]' <<< 'x y z'
echo "$? $i <${a[0]}> <${a[1]-unset}>"
read -r -n0 'a[0]' <<< ignored; echo "<${a[0]-unset}>"
read -r -a a -N4 <<< 'a bc'; echo "${#a[@]} <${a[0]}>"
read -r -a a -n0 <<< ignored; echo "${#a[@]}""#,
        "0 2 <x y> <>\n<>\n1 <a bc>\n0\n",
        0,
    );
}

#[test]
fn read_rejects_invalid_destinations_without_evaluating_them() {
    let (out, err, status) = run_full(
        &[
            "-c",
            r#"read 'v[]'; echo $?; read -r a 'v[1][2]'; echo "$? <$a>"
v=(old); read 'v[@]' <<< new; echo "$? ${v[0]}""#,
        ],
        "first second\n",
    );
    assert_eq!(out, "1\n1 <first>\n1 old\n");
    assert!(
        err.contains("not a valid identifier") && err.contains("bad array subscript"),
        "{err}"
    );
    assert_eq!(status, 0);
}

#[test]
fn printf_wide_text_counts_characters_for_padding_and_bytes_for_n() {
    check(
        r#"printf '%4.2S%n|%-4.2ls|%C|%3lc\n' éüx n 世界x abc éü; echo "$n"
LC_ALL=C; printf '<%4S><%C>\n' abc xyz"#,
        "  éü|世界  |a|  é\n6\n< abc><x>\n",
        0,
    );
}

#[test]
fn printf_nested_time_templates_and_invalid_time_suffixes() {
    let (out, err, status) = run_full(
        &[
            "-c",
            r#"printf '%(%Y (test) %H:%M)T\n' 0; printf '%(text)Z %s' arg"#,
        ],
        "",
    );
    assert_eq!(out, "1970 (test) 00:00\n%(text)Z arg");
    assert!(err.contains("invalid time format specification"), "{err}");
    assert_eq!(status, 0);
}

#[test]
fn hash_rejects_directories_and_refreshes_named_entries() {
    let (out, err, status) = run_full(
        &[
            "-c",
            r#"hash -r; hash -l
hash -p /no/such/command cat
hash -p . cat; echo $?; hash -t cat
hash -l cat; hash -t cat
hash -d; echo $?; hash -t; echo $?; hash -p ."#,
        ],
        "",
    );
    assert_eq!(out, "1\n/no/such/command\n/usr/bin/cat\n1\n1\n");
    assert!(err.contains("hash: .: Is a directory"), "{err}");
    assert!(
        err.contains("hash: -d: option requires an argument"),
        "{err}"
    );
    assert!(
        err.contains("hash: -t: option requires an argument"),
        "{err}"
    );
    assert_eq!(status, 2);
}

#[test]
fn umask_conditional_execute_uses_the_initial_permissions() {
    check(
        "umask 077; umask g+X; umask; umask 111; umask u+x,g+X; umask; umask 000; umask a-x,g+X; umask",
        "0067\n0011\n0101\n",
        0,
    );
}

#[test]
fn directory_stack_options_end_at_double_dash() {
    let (out, err, status) = run_full(
        &[
            "-c",
            r#"HOME=$PWD
mkdir -- -n +1
pushd -- -n
dirs -- -c
popd --
pushd -- +1
popd -- +1
pushd -x
echo "status=$?"
popd -x"#,
        ],
        "",
    );
    assert_eq!(out, "~/-n ~\n~/-n ~\n~\n~/+1 ~\n~\nstatus=2\n");
    assert!(err.contains("pushd: -x: invalid number"), "{err}");
    assert!(err.contains("popd: -x: invalid number"), "{err}");
    assert_eq!(status, 2);
}

#[test]
fn enable_special_listing_and_option_terminator() {
    let (out, err, status) = run_full(&["-c", "enable -- echo; enable -s"], "");
    assert!(out.lines().any(|s| s == "enable source"));
    assert!(out.lines().any(|s| s == "enable times"));
    assert!(!out.lines().any(|s| s == "enable echo"));
    assert_eq!(err, "");
    assert_eq!(status, 0);
}

#[test]
fn invalid_loop_counts_unwind_instead_of_running_the_rest_of_the_body() {
    for cmd in ["break", "continue"] {
        check(
            &format!(
                "for i in a b; do while :; do echo $i; {cmd} 0; echo bad; break; done; echo bad; done; echo status $?"
            ),
            "a\nstatus 1\n",
            0,
        );
        check(
            &format!("for i in a b; do {cmd} bad; done; echo bad"),
            "",
            2,
        );
        check(
            &format!("for i in a b; do {cmd} 1 2; done; echo bad"),
            "",
            1,
        );
    }
}

#[test]
fn command_hash_respects_current_directory_after_cd() {
    check(
        r#"mkdir fallback elsewhere
for file in fallback/probe elsewhere/probe; do
  printf '#!/bin/sh\necho %s\n' "$file" > "$file"
  chmod +x "$file"
done
PATH=.:$PWD/fallback
probe
cd elsewhere
probe
cd ..
probe
hash -p "$PWD/fallback/probe" probe
cd elsewhere
probe"#,
        "fallback/probe\nelsewhere/probe\nfallback/probe\nfallback/probe\n",
        0,
    );
}

#[test]
fn getopts_discards_its_result_binding_without_unsetting_the_target() {
    check(
        r#"readonly OPTARG
getopts x name
declare -n OPTARG=opt
opt=kept
getopts x name
echo "$opt ${OPTARG-none}""#,
        "kept none\n",
        0,
    );
}

#[test]
fn caller_distinguishes_options_and_out_of_range_frames() {
    let (out, err, status) = run_full(
        &[
            "-c",
            r#"f(){
caller -z; echo $?
caller -- -1; echo $?
caller 18446744073709551615; echo $?
}; f"#,
        ],
        "",
    );
    assert_eq!((out.as_str(), status), ("2\n1\n2\n", 0));
    assert!(err.contains("caller: -z: invalid option"), "{err}");
    assert!(err.contains("invalid number"), "{err}");
}

#[test]
fn posix_reserved_words_precede_aliases() {
    check(
        "set -o posix\nalias lead=' '\nalias for=echo\nlead for word in ok; do echo \"$word\"; done",
        "ok\n",
        0,
    );
}

#[test]
fn command_hash_listing_follows_bucket_order() {
    check(
        "hash -p /first sh; hash -p /second bash; hash -p /third foo; hash -l",
        "builtin hash -p /third foo\nbuiltin hash -p /first sh\nbuiltin hash -p /second bash\n",
        0,
    );
}

#[test]
fn disabling_the_inactive_editor_preserves_the_current_mode() {
    check(
        "set -o vi; set +o emacs; test -o vi && echo vi
set -o emacs; set +o vi; test -o emacs && echo emacs
set +o emacs; test -o emacs || echo off",
        "vi\nemacs\noff\n",
        0,
    );
}

#[test]
fn temporary_posix_mode_restores_caller_shopt_flags() {
    check(
        r#"show() {
    for name in expand_aliases shift_verbose inherit_errexit nullglob; do
        shopt -q "$name"; printf %s "$?"
    done
    echo
}
f() { show; shopt -s nullglob; }
shopt -s expand_aliases
POSIXLY_CORRECT=1 true; show
POSIXLY_CORRECT=1 f; show"#,
        "0111\n0001\n0110\n",
        0,
    );
}

#[test]
fn repeated_time_keywords_measure_one_pipeline() {
    let (out, err, status) = run_full(
        &[
            "-c",
            "TIMEFORMAT=elapsed; time time echo once; time ! time ! false; echo $?; f() { ! time time -p true; }; type f",
        ],
        "",
    );
    assert_eq!(status, 0);
    assert_eq!(err, "elapsed\nelapsed\n");
    assert_eq!(
        out,
        "once\n1\nf is a function\nf () \n{ \n    time -p ! true\n}\n"
    );
}
