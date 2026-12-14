//! Patterns, brace expansion, regular expressions, process substitution
//! and `shopt`, against the azsh binary.
//!
//! Every expected output was taken from bash 5.3 running the same script.

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Runs `azsh -c script` in `dir`; returns (stdout, stderr, status).
fn run_in(dir: &Path, script: &str) -> (String, String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_azsh"))
        // `$0`, which error messages start with.
        .arg0("azsh")
        .args(["--system-path", "-c", script])
        .current_dir(dir)
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", "/home/test")
        .env("LC_ALL", "C.UTF-8")
        .env_remove("GLOBIGNORE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("start azsh");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

fn run(script: &str) -> (String, String, i32) {
    run_in(Path::new(env!("CARGO_TARGET_TMPDIR")), script)
}

fn out(script: &str) -> String {
    run(script).0
}

/// A fresh directory tree for globbing:
/// `a.c b.c B.C .x d/1.c d/e/2.c d/e/f/3.c .h/5.c .h/i/4.c sl -> d`.
fn tree(name: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);
    for d in ["d/e/f", ".h/i"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    for f in [
        "a.c",
        "b.c",
        "B.C",
        ".x",
        "d/1.c",
        "d/e/2.c",
        "d/e/f/3.c",
        ".h/5.c",
        ".h/i/4.c",
    ] {
        std::fs::write(root.join(f), "").unwrap();
    }
    std::os::unix::fs::symlink("d", root.join("sl")).unwrap();
    root
}

#[test]
fn brace_expansion() {
    assert_eq!(
        out("echo {a,b,c} x{1,2}y {a,{b,c}d}e {a} {a,} {,a} {} {,} a{,}b"),
        "a b c x1y x2y ae bde cde {a} a a {} ab ab\n"
    );
    assert_eq!(
        out(
            "echo {1..5} {01..10} {-3..3} {5..1} {1..10..3} {10..1..3} {1..10..-3} {a..e} {e..a} {a..e..2} {-05..5..5} {1..3..0}"
        ),
        "1 2 3 4 5 01 02 03 04 05 06 07 08 09 10 -3 -2 -1 0 1 2 3 5 4 3 2 1 1 4 7 10 10 7 4 1 1 4 7 10 a b c d e e d c b a a c e -05 000 005 1 2 3\n"
    );
    assert_eq!(
        out(
            r#"echo {1..a} {1.5..3} {a..ee} x{a}y{b,c} {a{b,c}} {a,b}{1,2} "{a,b}" '{a,b}' \{a,b} {a\,b,c} ${HOME:+{x,y}}"#
        ),
        "{1..a} {1.5..3} {a..ee} x{a}yb x{a}yc {ab} {ac} a1 a2 b1 b2 {a,b} {a,b} {a,b} a,b c {x,y}\n"
    );
    assert_eq!(
        out("echo {{a,b},c} {a,b}} {{a,b} }{a,b} {a,b {a,b,}"),
        "a b c a} b} {a {b }a }b {a,b a b\n"
    );
    assert_eq!(
        out(r#"x=1; echo {$x,y} {"a b",c}d {a,'b,c'} {a..'c'} {`echo a`,b}"#),
        "1 y a bd cd a b,c {a..c} a b\n"
    );
    assert_eq!(
        out(r#"printf '<%s>' {Z..a} \${a,b} {a,b}\ {c,d}"#),
        "<Z><[><><]><^><_><`><a><$a><$b><a c><a d><b c><b d>"
    );
    assert_eq!(
        out("echo ~{,x}/q; for i in {1..3}; do printf $i; done; echo; cat <<< {a,b}"),
        "/home/test/q ~x/q\n123\n{a,b}\n"
    );
    assert_eq!(
        out(r#"y='{a,b}'; echo $y "{a,b}" `echo {a,b}`"#),
        "{a,b} {a,b} a b\n"
    );
}

#[test]
fn bracket_edge_cases() {
    let script = r#"t() { if [[ $1 == $2 ]]; then printf 1; else printf 0; fi; }
t a '[z-a]'; t ']' '[]]'; t a '[]a]'; t '-' '[a-]'; t b '[!a]'; t b '[^a]'; t '!' '[!]'
t a '[[:foo:]]'; t a '[[:alpha:]'; t x '[\]]'; t '\' '[\]'; t 'é' '?'; t 'é' '[é]'
t ab '[[.a.]]b'; t a '[[=a=]]'; t '[' '['; t '[a' '[a'; t ab 'a['; t 'a]' 'a]'; t a- '[]-]-'
echo"#;
    assert_eq!(out(script), "01111100000111111010\n");
}

#[test]
fn extended_patterns() {
    let script = r#"t() { if [[ $1 == $2 ]]; then printf 1; else printf 0; fi; }
shopt -s extglob
t abc '@(abc|x)'; t abab '+(ab)'; t '' '*(ab)'; t x '!(a)'; t a '!(a)'; t abc '!(a)*'
t foo.c '!(*.h)'; t foo.h '!(*.h)'; t aaab '*(a|aa)b'; t ab '?(a)b'; t b '?(a)b'; t aab '?(a)b'
t 'a(b' 'a(b'; t abcd '@(a|ab)@(c|bcd)'; t foo '+(f|o)'; t foo '!(foo)'; t fo '@(f@(o|x))'; t 'a|b' 'a\|b'
echo
case foo.c in *.@(c|h)) echo ch;; esac
case foo in !(bar)) echo notbar;; esac
case "a b" in @(a b)) echo spc;; esac
x=foo.tar.gz; echo ${x%%.@(tar|gz)*} ${x#+([a-z]).} ${x%.+([a-z])}
[[ x == !(a) ]] && echo z; [[ ! (a == b) ]] && echo w; [[ !(a == b) ]] && echo v
shopt -u extglob
case "a(b)" in 'a(b)') echo lit;; esac
x='@(a|b)'; case a in $x) echo m1;; esac
[[ a == @(a|b) ]] && echo always-in-cond"#;
    assert_eq!(
        out(script),
        "111101101110111011\nch\nnotbar\nspc\nfoo tar.gz foo.tar\nz\nw\nv\nlit\nalways-in-cond\n"
    );
}

#[test]
fn nocasematch() {
    assert_eq!(
        out(
            r#"shopt -s nocasematch; [[ ABC == abc ]] && echo 1; [[ ABC == [a-c]* ]] && echo 2
case FOO in foo) echo 3;; esac; [[ ABC =~ ^abc$ ]] && echo 4; [[ É =~ é ]] && echo 5
shopt -u nocasematch; [[ ABC == abc ]] || echo 6; [[ É =~ é ]] || echo 7"#
        ),
        "1\n2\n3\n4\n5\n6\n7\n"
    );
}

#[test]
fn pathname_expansion() {
    let dir = tree("glob-tree");
    let script = r#"echo *
echo */
shopt -s dotglob; echo *; shopt -u dotglob
shopt -s globstar; echo **; echo **/*.c; echo **/; echo d/**; echo d/**/; echo a**; shopt -u globstar
echo **/*.c
shopt -s nullglob; echo x *.zz y; shopt -u nullglob
shopt -s nocaseglob; echo *.c; echo [a-b]*; shopt -u nocaseglob
GLOBIGNORE='*.c'; echo *; unset GLOBIGNORE
GLOBIGNORE=a.c:d; echo *; unset GLOBIGNORE
shopt -s extglob
echo !(*.c); echo @(a|b).c; echo *(?).c; echo +([a-z]).c; echo !(a).c; echo ?(.)x ; echo @(.x|a.c)
shopt -u globskipdots; echo .*; shopt -s globskipdots; echo .*
echo d/*/; echo */*.c; echo "*".c '*'.c *".c"
echo [ab].c [!a].c [[:upper:]]*
echo nomatch* "$(echo *.c)""#;
    let (o, e, st) = run_in(&dir, script);
    assert_eq!(e, "");
    assert_eq!(st, 0);
    assert_eq!(
        o,
        "B.C a.c b.c d sl
d/ sl/
.h .x B.C a.c b.c d sl
B.C a.c b.c d d/1.c d/e d/e/2.c d/e/f d/e/f/3.c sl
a.c b.c d/1.c d/e/2.c d/e/f/3.c
d/ d/e/ d/e/f/ sl/
d/ d/1.c d/e d/e/2.c d/e/f d/e/f/3.c
d/ d/e/ d/e/f/
a.c
d/1.c sl/1.c
x y
B.C a.c b.c
B.C a.c b.c
.h .x B.C d sl
.h .x B.C b.c sl
B.C d sl
a.c b.c
a.c b.c
a.c b.c
b.c
.x
.x a.c
. .. .h .x
.h .x
d/e/
d/1.c sl/1.c
*.c *.c a.c b.c
a.c b.c b.c B.C
nomatch* a.c b.c
"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn failglob() {
    let dir = tree("glob-fail");
    let (o, e, st) = run_in(&dir, "shopt -s failglob; echo *.zz; echo after");
    assert_eq!(
        (o.as_str(), e.as_str(), st),
        ("", "azsh: line 1: no match: *.zz\n", 1)
    );
    let (o, _, _) = run_in(&dir, "shopt -s failglob; echo *.c");
    assert_eq!(o, "a.c b.c\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn regex_match() {
    let script = r#"r() { [[ $1 =~ $2 ]]; printf '%s|%s\n' $? "$BASH_REMATCH"; }
r abcd '(a|ab)(c|bcd)(d*)'
r xyz 'y*'
r aaa 'a{2}'
r 'a{' 'a{'
r '*a' '*a'
r 'a)' 'a)'
r a '('
r a '[a'
r 'foo bar' '\w+ \w+'
r 'a.b' 'a\.b'
r 'aXb' 'a\.b'
r abc '^b'
r abc 'c$'
r ']' '[]]'
r 'é' '^.$'
r aa '(a)\1'
r a '[[:foo:]]'
r a '[z-a]'
r a 'a\'"#;
    let (o, e, _) = run(script);
    assert_eq!(
        o,
        "0|abcd\n0|\n0|aa\n2|aa\n2|aa\n0|a)\n2|a)\n2|a)\n0|foo bar\n0|a.b\n1|\n1|\n0|c\n0|]\n0|é\n0|aa\n2|aa\n2|aa\n2|aa\n"
    );
    assert_eq!(
        e,
        "azsh: line 1: [[: invalid regular expression `a{': Unmatched \\{
azsh: line 1: [[: invalid regular expression `*a': Invalid preceding regular expression
azsh: line 1: [[: invalid regular expression `(': Unmatched ( or \\(
azsh: line 1: [[: invalid regular expression `[a': Unmatched [, [^, [:, [., or [=
azsh: line 1: [[: invalid regular expression `[[:foo:]]': Invalid character class name
azsh: line 1: [[: invalid regular expression `[z-a]': Invalid range end
azsh: line 1: [[: invalid regular expression `a\\': Trailing backslash
"
    );
}

#[test]
fn regex_quoting_and_syntax() {
    let script = r#"[[ "a b" =~ (a b) ]] && echo sp
[[ ab =~ a|b ]] && echo bar
[[ a =~ "a|b" ]] || echo qbar
x='a|b'; [[ b =~ $x ]] && echo var
[[ 'a.b' =~ a"."b ]] && echo q1
[[ 'axb' =~ a"."b ]] || echo q2
[[ 'a.b' =~ a\.b ]] && echo q3
[[ 'axb' =~ a\.b ]] || echo q4
[[ ( a =~ a ) ]] && echo paren
[[ x =~ ^(x|y)$ && y == y ]] && echo and
[[ 'a\b' =~ 'a\b' ]] && echo bs
[[ a =~ [[:alpha:]] ]] && echo cls
re='('; [[ x =~ $re ]] 2>/dev/null; echo "status $?"
[[ abc =~ b ]]; echo "$BASH_REMATCH"; [[ abc =~ z ]]; echo "[${BASH_REMATCH-unset}]""#;
    let (o, _, _) = run(script);
    assert_eq!(
        o,
        "sp\nbar\nqbar\nvar\nq1\nq2\nq3\nq4\nparen\nand\nbs\ncls\nstatus 2\nb\n[unset]\n"
    );
}

#[test]
fn process_substitution() {
    let script = r#"echo <(true) <(true)
cat <(echo hi) <(echo there)
while read l; do echo "got $l"; done < <(printf 'a\nb\n')
echo a<(true)
f() { cat; }; f < <(echo infunc)
echo "<(true)"
paste <(printf '1\n2\n') <(printf 'a\nb\n')
diff <(echo x) <(echo x) && echo same
read line < <(echo fromps); echo $line
{ read a; read b; } < <(printf 'p\nq\n'); echo $a$b
echo $(cat <(echo nested))
g() { cat "$1"; }; g <(echo viaarg)
head -1 <(yes)
exec 3< <(echo late); cat <&3
echo tee | tee >(cat > /dev/null)"#;
    let start = Instant::now();
    let (o, e, st) = run(script);
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_eq!(e, "");
    assert_eq!(st, 0);
    assert_eq!(
        o,
        "/dev/fd/63 /dev/fd/62\nhi\nthere\ngot a\ngot b\na/dev/fd/63\ninfunc\n<(true)\n1\ta\n2\tb\nsame\nfromps\npq\nnested\nviaarg\ny\nlate\ntee\n"
    );
    // The descriptors are closed once the command is done.
    assert_eq!(
        out("for i in 1 2 3; do cat <(echo $i) >/dev/null; done; ls /proc/$$/fd | grep -c '^6'"),
        "0\n"
    );
}

#[test]
fn shopt_builtin() {
    let (o, _, _) = run("shopt");
    assert!(o.starts_with("array_expand_once   \toff\nassoc_expand_once   \toff\n"));
    assert!(o.contains("\nsourcepath          \ton\n"));
    assert!(o.contains("\ninteractive_comments\ton\n"));
    assert_eq!(o.lines().count(), 59);
    assert_eq!(
        out(
            "shopt -s nullglob extglob; shopt -p extglob nullglob globstar; shopt -q extglob && echo q; shopt extglob globstar; echo $?"
        ),
        "shopt -s extglob\nshopt -s nullglob\nshopt -u globstar\nq\nextglob             \ton\nglobstar            \toff\n1\n"
    );
    assert_eq!(
        out("shopt -s | head -3; shopt -pu | head -2"),
        "checkwinsize        \ton\ncmdhist             \ton\ncomplete_fullquote  \ton\nshopt -u array_expand_once\nshopt -u assoc_expand_once\n"
    );
    let (o, e, st) = run("shopt -s nope; shopt -su extglob; shopt -x");
    assert_eq!(o, "");
    assert_eq!(st, 2);
    assert_eq!(
        e,
        "azsh: line 1: shopt: nope: invalid shell option name
azsh: line 1: shopt: cannot set and unset shell options simultaneously
azsh: line 1: shopt: -x: invalid option
shopt: usage: shopt [-pqsu] [-o] [optname ...]
"
    );
    assert_eq!(
        out(
            "shopt -o errexit; shopt -po errexit; shopt -so pipefail; shopt -oq pipefail && echo on; shopt -o | head -2"
        ),
        "errexit             \toff\nset +o errexit\non\nallexport      \toff\nbraceexpand    \ton\n"
    );
}

#[test]
fn pathological_patterns_are_fast() {
    let start = Instant::now();
    let (o, _, _) = run(
        r#"s=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
s=$s$s$s$s$s$s$s$s
[[ $s == *a*a*a*a*a*a*a*a*a*a*a*b ]] || echo 1
[[ $s == @(a|aa|aaa)*b ]] || echo 2
[[ $s == +(a|aa) ]] && echo 3
[[ $s =~ ^(a|aa)*(a*)*b$ ]] || echo 4
[[ $s =~ ^(a+)+$ ]] && echo 5"#,
    );
    assert_eq!(o, "1\n2\n3\n4\n5\n");
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn globstar_after_patterns() {
    // As bash: `**/**` is `**`; a final `**` after a pattern gives its
    // directory without the `/`; a name reached twice is kept twice.
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("globstar-after");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("a/a/a")).unwrap();
    std::fs::create_dir_all(root.join("b")).unwrap();
    let script = "shopt -s globstar; echo a/**; echo a/**/**; echo **/a/**; echo */**; \
                  echo **/**/**; echo **/**; echo a/**/**/; echo */a/a";
    let (o, e, st) = run_in(&root, script);
    assert_eq!(e, "");
    assert_eq!(st, 0);
    assert_eq!(
        o,
        "a/ a/a a/a/a\na a/a a/a/a\na a/a a/a a/a/a a/a/a a/a/a\na a/a a/a/a b\n\
         a a/a a/a/a b\na a/a a/a/a b\na/ a/a/ a/a/a/\na/a/a\n"
    );
}

#[test]
fn extglob_dots_brackets_globignore() {
    // As bash: `.` and `..` only for group alternatives starting with
    // `.`; `!(...)` never matches a leading `.`; a `[` without `]` leaves
    // a group unclosed; GLOBIGNORE keeps the colons of `[[:alnum:]]`.
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("extglob-dots");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    for f in [".foo", "bar", ".a", "abcx", ";", "++"] {
        std::fs::write(root.join(f), "").unwrap();
    }
    let script = "shopt -s extglob dotglob; shopt -u globskipdots
echo @(.?) !(.foo) @(.foo|*) @(?|.?) @(?|.*)
shopt -u dotglob
echo .? @(.?) !(.?) !(bar).foo *(bar).foo ?(bar).foo @(?|.?) @(?|.*)
shopt -s globskipdots
echo !([*)* +(a|b[)*
GLOBIGNORE='+([^[:alnum:]]):@([-.,:; _]):[![:alnum:]]'; echo *";
    let (o, e, st) = run_in(&root, script);
    assert_eq!(e, "");
    assert_eq!(st, 0);
    assert_eq!(
        o,
        ".. .a ++ .a ; abcx bar ++ .a .foo ; abcx bar .. .a ; . .. .a .foo ;\n\
         .. .a .. .a ++ ; abcx bar !(bar).foo .foo .foo .. .a ; . .. .a .foo ;\n\
         !([*)* +(a|b[)*\n.a .foo abcx bar\n"
    );
}

#[test]
fn globsort() {
    // `GLOBSORT` (bash 5.3): size and numeric keys, `-` reverses (ties
    // too), an unknown key is by name.
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("globsort");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    for (f, text) in [
        ("mksyntax", "123\n"),
        ("mksignames", "123456\n"),
        ("make_cmd.o", "1234567879\n"),
        ("aa", ""),
        ("ab", ""),
        ("ac", ""),
        ("10", ""),
        ("9", ""),
        ("100", ""),
    ] {
        std::fs::write(root.join(f), text).unwrap();
    }
    let script = "echo m*; GLOBSORT=-name; echo m*; GLOBSORT=-nonsense; echo m*; \
                  GLOBSORT=size; echo m* a*; GLOBSORT=-size; echo m* a*; \
                  GLOBSORT=numeric; echo [0-9]* a*; GLOBSORT=-numeric; echo [0-9]*; \
                  GLOBSORT=; echo [0-9]*";
    let (o, e, st) = run_in(&root, script);
    assert_eq!(e, "");
    assert_eq!(st, 0);
    assert_eq!(
        o,
        "make_cmd.o mksignames mksyntax\nmksyntax mksignames make_cmd.o\n\
         make_cmd.o mksignames mksyntax\nmksyntax mksignames make_cmd.o aa ab ac\n\
         make_cmd.o mksignames mksyntax ac ab aa\n9 10 100 aa ab ac\n100 10 9\n10 100 9\n"
    );
}

#[test]
fn slash_after_a_backslash_in_a_glob_component() {
    let dir = tree("slash-in-component");
    let (stdout, stderr, status) = run_in(
        &dir,
        r#"bs=\\
echo d${bs}/e/f/*.c
echo [d]${bs}/e/f/*.c"#,
    );
    assert_eq!(status, 0, "{stderr}");
    assert_eq!(stdout, "d/e/f/3.c\n[d]\\/e/f/*.c\n");
    let _ = std::fs::remove_dir_all(dir);
}
