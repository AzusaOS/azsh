//! The fallback applets, run with `PATH=/nonexistent` so that azsh uses
//! its own. Expected outputs come from GNU coreutils 9 (and GNU sed 4.10,
//! GNU grep, findutils) with `LC_ALL=C`.

use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static DIR: AtomicUsize = AtomicUsize::new(0);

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

/// Runs `azsh -c script` in `dir` with only the applets for commands;
/// returns (stdout, stderr, status).
fn run_in(dir: &std::path::Path, script: &str, stdin: &str, tz: &str) -> (String, String, i32) {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .args(["--system-path", "-c", script])
        .current_dir(dir)
        .env_clear()
        .env("PATH", "/nonexistent")
        .env("HOME", "/home/test")
        .env("TZ", tz)
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start azsh");
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    let out = child.wait_with_output().unwrap();
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

/// `script` (with `setup` run first, its output dropped) prints `stdout`.
fn check(setup: &str, script: &str, stdout: &str) {
    let d = scratch();
    if !setup.is_empty() {
        run_in(&d, setup, "", "UTC");
    }
    let (o, e, _) = run_in(&d, script, "", "UTC");
    let _ = std::fs::remove_dir_all(&d);
    assert_eq!(o, stdout, "script: {script}\nstderr: {e}");
}

const SORT_INPUT: &str = "printf 'b 2\\na 10\\nc 1\\na 10\\nB 3\\n' > s.txt";
const LINES: &str = "printf 'one\\ntwo\\nthree\\nfour\\nfive\\n' > n.txt";
const GREP_INPUT: &str =
    "printf 'foo bar\\nBaz qux\\nfoo\\nline4 x\\n' > g.txt; echo nothing > g2.txt";

#[test]
fn listed_and_sorted() {
    let (o, _, _) = run_in(&scratch(), "true", "", "UTC");
    assert_eq!(o, "");
    let out = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .arg("--applets")
        .output()
        .unwrap();
    let list = String::from_utf8(out.stdout).unwrap();
    for name in [
        "[", "chmod", "cut", "date", "echo", "env", "false", "find", "grep", "id", "kill",
        "mktemp", "printf", "pwd", "readlink", "realpath", "sed", "seq", "sort", "stat", "tail",
        "tee", "test", "tr", "true", "uname", "uniq", "which", "xargs", "yes", "clear",
    ] {
        assert!(list.lines().any(|l| l == name), "missing applet {name}");
    }
}

#[test]
fn tr() {
    check(
        "",
        r#"printf 'a\tb\n' | tr '\t' ,; echo hello | tr a-y b-z; echo hello | tr -d l
           echo heLLo | tr -s l; echo hello | tr -s 'a-z'; echo Hello | tr '[:lower:]' '[:upper:]'
           echo hello | tr -c 'a-z' X; echo; echo hello | tr -cd l; echo; echo abc | tr abc x
           echo a1b2 | tr -d '[:digit:]'"#,
        "a,b\nifmmp\nheo\nheLLo\nhelo\nHELLO\nhelloX\nll\nxxx\nab\n",
    );
}

#[test]
fn cut() {
    check(
        "",
        r#"echo a:b:c | cut -d: -f2; echo a:b:c | cut -d: -f2-; echo a:b:c | cut -d: -f1,3
           echo abcdef | cut -c2-4; echo abcdef | cut -c-2,5-; echo 'a b' | cut -f1
           printf 'x\ty\n' | cut -f2; echo nodelim | cut -d: -f2; echo nodelim | cut -s -d: -f2
           echo a:b | cut -d: --complement -f1; echo a:b:c | cut -d: -f2- --output-delimiter=X"#,
        "b\nb:c\na:c\nbcd\nabef\na b\ny\nnodelim\nb\nbXc\n",
    );
}

#[test]
fn sort() {
    check(
        SORT_INPUT,
        "sort s.txt; echo -; sort -r s.txt; echo -; sort -u s.txt; echo -; sort -n -k2 s.txt; echo -
         sort -k2nr s.txt; echo -; sort -f s.txt; echo -; sort -t' ' -k2 s.txt; echo -
         sort -nu -k2 s.txt; echo -; printf '10\\n9\\n-1\\n1.5\\nx\\n\\n' | sort -n; echo -
         printf '3\\n1\\n2' | sort",
        "B 3\na 10\na 10\nb 2\nc 1\n-\nc 1\nb 2\na 10\na 10\nB 3\n-\nB 3\na 10\nb 2\nc 1\n-\n\
         c 1\nb 2\nB 3\na 10\na 10\n-\na 10\na 10\nB 3\nb 2\nc 1\n-\na 10\na 10\nb 2\nB 3\nc 1\n-\n\
         c 1\na 10\na 10\nb 2\nB 3\n-\nc 1\nb 2\nB 3\na 10\n-\n-1\n\nx\n1.5\n9\n10\n-\n1\n2\n3\n",
    );
}

#[test]
fn uniq() {
    check(
        SORT_INPUT,
        "uniq s.txt; sort s.txt | uniq -c; sort s.txt | uniq -d; sort s.txt | uniq -u
         printf 'a\\nA\\n' | uniq -i",
        "b 2\na 10\nc 1\na 10\nB 3\n      1 B 3\n      2 a 10\n      1 b 2\n      1 c 1\n\
         a 10\nB 3\nb 2\nc 1\na\n",
    );
}

#[test]
fn seq() {
    check(
        "",
        "seq 3; seq 2 4; seq 1 2 7; seq 5 -2 1; seq -s, 3; seq -w 8 10; seq 0.5 0.5 2
         seq -f '%03g' 3; seq 1 0",
        "1\n2\n3\n2\n3\n4\n1\n3\n5\n7\n5\n3\n1\n1,2,3\n08\n09\n10\n0.5\n1.0\n1.5\n2.0\n\
         001\n002\n003\n",
    );
}

#[test]
fn tail_tee_yes() {
    check(
        SORT_INPUT,
        "tail -n 2 s.txt; tail -n +4 s.txt; tail -c 5 s.txt; tail -2 s.txt
         printf 'a\\nb' | tail -n1; echo; tail -n 1 s.txt s.txt
         echo x | tee a.out b.out; cat a.out b.out; yes | head -2; yes a b | head -1",
        "a 10\nB 3\na 10\nB 3\n\nB 3\na 10\nB 3\nb\n==> s.txt <==\nB 3\n\n==> s.txt <==\nB 3\n\
         x\nx\nx\ny\ny\na b\n",
    );
}

#[test]
fn sed() {
    check(
        LINES,
        r#"sed 's/o/0/g' n.txt; sed -n '2p;$p' n.txt; sed '2,4d' n.txt; sed '/two/,/four/d' n.txt
           sed 's/\(o\)\(n\)/\2\1/;s/e/[&]/g' n.txt | head -1; sed -E 's/(o)(n)/\2\1/' n.txt | head -1
           sed -e 's/o/O/' -e 's/t/T/' n.txt | head -2; sed '3q' n.txt; sed 'y/abc/xyz/' <<< aabbcc
           sed '1i\header' n.txt | head -2; sed '1a\after' n.txt | head -3; sed '2,3c\changed' n.txt
           sed = n.txt | head -4; sed -n '1~2p' n.txt; sed '$!N;s/\n/ /' n.txt; sed -n 'h;n;G;p' n.txt
           sed 's/x*/-/g' <<< abc; sed 0,/o/d n.txt | head -1; sed -n '/two/,+2p' n.txt
           sed ':a;N;$!ba;s/\n/,/g' n.txt; sed 's/.*/\U&/' n.txt | head -1; sed -n '2{p;q}' n.txt
           sed '/three/Q' n.txt; printf 'a\nb' | sed 's/b/c/'; echo; printf 'a\tb\\c\001\n' | sed -n l
           cp n.txt m.txt; sed -i 's/one/ONE/' m.txt; head -1 m.txt; echo aaa | sed 's/a/b/2g'"#,
        "0ne\ntw0\nthree\nf0ur\nfive\ntwo\nfive\none\nfive\none\nfive\nno[e]\nnoe\nOne\nTwO\n\
         one\ntwo\nthree\nxxyyzz\nheader\none\none\nafter\ntwo\none\nchanged\nfour\nfive\n\
         1\none\n2\ntwo\none\nthree\nfive\none two\nthree four\nfive\ntwo\none\nfour\nthree\n\
         -a-b-c-\ntwo\ntwo\nthree\nfour\none,two,three,four,five\nONE\ntwo\none\ntwo\na\nc\n\
         a\\tb\\\\c\\001$\nONE\nabb\n",
    );
}

#[test]
fn grep() {
    check(
        GREP_INPUT,
        r#"grep foo g.txt; grep -i baz g.txt; grep -v foo g.txt; grep -c foo g.txt g2.txt
           grep -n foo g.txt; grep -l foo g.txt g2.txt; grep -L foo g.txt g2.txt; grep foo g.txt g2.txt
           grep -q foo g.txt; echo $?; grep zzz g.txt; echo $?; grep -E 'fo+|qux' g.txt
           grep 'fo\+' g.txt; grep 'a\|q' g.txt; grep -w foo g.txt; grep -x foo g.txt
           grep -o 'o*' g.txt; grep -F 'o b' g.txt; grep -e foo -e Baz g.txt
           grep -s nope missing.txt; echo $?; grep -m1 foo g.txt; grep -A1 -n o g.txt
           printf '1\n2\nm\n3\n4\n5\nm\n' | grep -C1 m; echo 'foo foobar' | grep -ow 'foo\w*'
           echo 'a{1}b' | grep 'a{1}b'; grep '\<foo\>' g.txt; grep -r qux ."#,
        "foo bar\nfoo\nBaz qux\nBaz qux\nline4 x\ng.txt:2\ng2.txt:0\n1:foo bar\n3:foo\ng.txt\n\
         g2.txt\ng.txt:foo bar\ng.txt:foo\n0\n1\nfoo bar\nBaz qux\nfoo\nfoo bar\nfoo\n\
         foo bar\nBaz qux\nfoo bar\nfoo\nfoo\noo\noo\nfoo bar\nfoo bar\nBaz qux\nfoo\n2\n\
         foo bar\n1:foo bar\n2-Baz qux\n3:foo\n4-line4 x\n2\nm\n3\n--\n5\nm\nfoo\nfoobar\n\
         a{1}b\nfoo bar\nfoo\n./g.txt:Baz qux\n",
    );
}

const TREE: &str = "mkdir -p a/b d; touch x.txt a/y.txt a/b/z.c f; ln -s x.txt lnk";

#[test]
fn find() {
    check(
        TREE,
        r#"find . | sort; find . -name '*.txt' | sort; find . -type d | sort
           find . -maxdepth 1 -type f | sort; find . -mindepth 2 | sort; find . -type l
           find . -name '*.txt' -o -name '*.c' | sort; find . ! -name '*.txt' -type f | sort
           find . -path './a/*' | sort; find . -iname 'X*'; find . -name y.txt -exec echo got {} \;
           find . -name 'z*' -exec echo {} +; find . -name b -prune -o -name '*.c' -print
           find . -empty -type d; find nope; find . -bogus"#,
        ".\n./a\n./a/b\n./a/b/z.c\n./a/y.txt\n./d\n./f\n./lnk\n./x.txt\n./a/y.txt\n./x.txt\n\
         .\n./a\n./a/b\n./d\n./f\n./x.txt\n./a/b\n./a/b/z.c\n./a/y.txt\n./lnk\n./a/b/z.c\n\
         ./a/y.txt\n./x.txt\n./a/b/z.c\n./f\n./a/b\n./a/b/z.c\n./a/y.txt\n./x.txt\n\
         got ./a/y.txt\n./a/b/z.c\n./d\n",
    );
}

#[test]
fn xargs() {
    check(
        "",
        r#"printf 'a b\nc\n' | xargs echo; printf 'a b\nc\n' | xargs -n1 echo
           printf 'a\nb\n' | xargs -I{} echo x{}y; printf '' | xargs echo hi; printf '' | xargs -r echo hi
           echo a b c | xargs -n 2; printf 'a\0b\0' | xargs -0 -n1 echo; echo "'a b' c" | xargs -n1
           echo a | xargs false; echo $?; printf '1 2\n3\n' | xargs -L1 echo; printf 'a:b' | xargs -d: -n1"#,
        "a b c\na\nb\nc\nxay\nxby\nhi\na b\nc\na\nb\na b\nc\n123\n1 2\n3\na\nb\n",
    );
}

#[test]
fn chmod_and_stat() {
    check(
        "touch f; mkdir d",
        "chmod 640 f; stat -c '%a %A %F' f; chmod u+x,g-r f; stat -c %a f; chmod a=r f
         stat -c %a f; umask 022; chmod +x f; stat -c %a f; chmod go= f; stat -c %a f
         chmod u=rwx,g=u f; stat -c %a f; chmod u+s,o+t f; stat -c '%a %A' f
         chmod -R 700 d; stat -c '%a %F %n' d; chmod 999 f; echo $?; stat -c %s nope; echo $?",
        "640 -rw-r----- regular empty file\n700\n444\n555\n500\n770\n5770 -rwsrwx--T\n\
         700 directory d\n1\n1\n",
    );
}

#[test]
fn readlink_realpath() {
    let d = scratch();
    let (o, _, _) = run_in(
        &d,
        "touch f; mkdir d; ln -s f l; ln -s nowhere dangling
         readlink l; readlink f; echo $?; readlink -f l; readlink -f dangling; readlink -f d/../l
         readlink -e dangling; echo $?; readlink -m nope/x/../y; realpath l d/..; realpath nope/x
         echo $?; realpath -m nope/x; realpath -s l; stat -c %N l",
        "",
        "UTC",
    );
    let p = std::fs::canonicalize(&d).unwrap();
    let p = p.to_str().unwrap();
    let _ = std::fs::remove_dir_all(&d);
    assert_eq!(
        o,
        format!(
            "f\n1\n{p}/f\n{p}/nowhere\n{p}/f\n1\n{p}/nope/y\n{p}/f\n{p}\n1\n{p}/nope/x\n{p}/l\n\
             'l' -> 'f'\n"
        )
    );
}

#[test]
fn env_and_friends() {
    check(
        "",
        r#"env -i A=1 B=2 env; env -u HOME -i X=y env; X=1 env | grep '^X='
           env nonexistent_cmd; echo $?; env -i PATH=/nonexistent echo hi
           echo -e 'a\tb'; printf '%s-%d\n' a 1 b 2; test 1 -lt 2; echo $?; [ -d / ]; echo $?
           true; echo $?; false; echo $?; cd / && pwd"#,
        "A=1\nB=2\nX=y\nX=1\n127\nhi\na\tb\na-1\nb-2\n0\n0\n0\n1\n/\n",
    );
}

#[test]
fn applet_flag_runs_builtins() {
    let out = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .args(["--applet", "printf", "%05.1f|%s\n", "3.14159", "x"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "003.1|x\n");
    let st = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .args(["--applet", "[", "a", "=", "a", "]"])
        .status()
        .unwrap();
    assert_eq!(st.code(), Some(0));
}

#[test]
fn date() {
    let d = scratch();
    let script = "date -d @0; date -u -d @86400 +%F; date +%s -d @5
                  date -d '2024-02-29 12:34:56' '+%A %j %U %V'; date -d @1700000000 -R
                  date -d @1700000000 -Iseconds; date -u -d '2024-01-01T00:00:00Z' +%s
                  date -d bogus; echo $?";
    let (o, e, _) = run_in(&d, script, "", "UTC0");
    assert_eq!(
        o,
        "Thu Jan  1 00:00:00 UTC 1970\n1970-01-02\n5\nThursday 060 08 09\n\
         Tue, 14 Nov 2023 22:13:20 +0000\n2023-11-14T22:13:20+00:00\n1704067200\n1\n"
    );
    assert_eq!(e, "date: invalid date 'bogus'\n");
    // A zone east of UTC, as a POSIX TZ string.
    let (o, _, _) = run_in(
        &d,
        "date -d @0; date -d '1970-01-01 09:00' +%s; date -d @1700000000 -Iminutes",
        "",
        "JST-9",
    );
    let _ = std::fs::remove_dir_all(&d);
    assert_eq!(
        o,
        "Thu Jan  1 09:00:00 JST 1970\n0\n2023-11-15T07:13+09:00\n"
    );
}

/// Sets the modification time of `path` to `secs` since the epoch.
fn set_mtime(path: &std::path::Path, secs: u64) {
    let f = std::fs::File::options().write(true).open(path).unwrap();
    f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
        .unwrap();
}

#[test]
fn ls() {
    use std::os::unix::fs::MetadataExt;
    let d = scratch();
    for (name, size) in [("a", 1536u64), ("b", 10000), ("c", 1_048_577)] {
        let f = std::fs::File::create(d.join(name)).unwrap();
        f.set_len(size).unwrap();
    }
    std::fs::create_dir(d.join("dir")).unwrap();
    std::os::unix::fs::symlink("a", d.join("l")).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    // Recent (10 days ago), older than six months, in the future.
    set_mtime(&d.join("a"), now - 10 * 86400);
    set_mtime(&d.join("b"), 1_577_934_240); // 2020-01-02 03:04 UTC
    set_mtime(&d.join("c"), 1_893_456_000); // 2030-01-01 00:00 UTC
    let meta = std::fs::metadata(d.join("a")).unwrap();
    let (uid, gid) = (meta.uid(), meta.gid());
    let (o, e, _) = run_in(
        &d,
        "ls; ls -C; ls -x; ls -F; ls -p; ls -r; ls -S a b c l; ls -t a b c; ls -1 --color=never; ls -d dir; ls b c nope",
        "",
        "UTC",
    );
    assert_eq!(
        o,
        "a\nb\nc\ndir\nl\na  b  c  dir  l\na  b  c  dir  l\na\nb\nc\ndir/\nl@\na\nb\nc\ndir/\nl\n\
         l\ndir\nc\nb\na\nc\nb\na\nl\nc\na\nb\na\nb\nc\ndir\nl\ndir\nb\nc\n"
    );
    assert_eq!(e, "ls: cannot access 'nope': No such file or directory\n");
    let (o, _, _) = run_in(
        &d,
        "ls -ln b c; ls -lnh c; ls -lno --full-time b",
        "",
        "UTC",
    );
    assert_eq!(
        o,
        format!(
            "-rw-r--r-- 1 {uid} {gid}   10000 Jan  2  2020 b\n\
             -rw-r--r-- 1 {uid} {gid} 1048577 Jan  1  2030 c\n\
             -rw-r--r-- 1 {uid} {gid} 1.1M Jan  1  2030 c\n\
             -rw-r--r-- 1 {uid} 10000 2020-01-02 03:04:00.000000000 +0000 b\n"
        )
    );
    // Local time: the date column follows TZ.
    let (o, _, _) = run_in(&d, "ls -ln b", "", "JST-9");
    assert_eq!(
        o,
        format!("-rw-r--r-- 1 {uid} {gid} 10000 Jan  2  2020 b\n")
    );
    let (o, _, _) = run_in(
        &d,
        "ls -l l | cut -c1-10; ls -l l | sed 's/.* l ->/l ->/'",
        "",
        "UTC",
    );
    assert_eq!(o, "lrwxrwxrwx\nl -> a\n");
    // A recent file shows the time of day.
    let (o, _, _) = run_in(&d, "ls -ln a | cut -d' ' -f6-", "", "UTC");
    let (want, _, _) = run_in(
        &d,
        &format!("date -d @{} '+%b %e %H:%M'", now - 10 * 86400),
        "",
        "UTC",
    );
    assert_eq!(o, format!("{} a\n", want.trim_end()));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn ls_columns_use_tabs() {
    let d = scratch();
    for i in 1..=25 {
        let long = if i % 3 == 0 { "_long_name" } else { "" };
        std::fs::File::create(d.join(format!("file_{i}{long}"))).unwrap();
    }
    let (o, _, _) = run_in(
        &d,
        "ls -C | head -2; ls -x | head -2; COLUMNS=40 ls -C | head -1",
        "",
        "UTC",
    );
    let _ = std::fs::remove_dir_all(&d);
    assert_eq!(
        o,
        "file_1\t\t   file_16\t      file_22\t\t file_6_long_name\n\
         file_10\t\t   file_17\t      file_23\t\t file_7\n\
         file_1\t file_10\t    file_11  file_12_long_name\tfile_13\n\
         file_14  file_15_long_name  file_16  file_17\t\tfile_18_long_name\n\
         file_1\t\t   file_21_long_name\n"
    );
}

#[test]
fn file_ops_gnu_messages() {
    check(
        "mkdir -p d/e; echo hi > f; echo ho > g; umask 022",
        "(mkdir d; mkdir -p d/e/f; mkdir -v x; mkdir -pv a/b; mkdir -m 700 m; stat -c %a m; mkdir q/r; mkdir -p f/x; mkdir; mkdir -m 999 z; echo $?) 2>&1",
        "mkdir: cannot create directory 'd': File exists\nmkdir: created directory 'x'\nmkdir: created directory 'a'\nmkdir: created directory 'a/b'\n700\nmkdir: cannot create directory 'q/r': No such file or directory\nmkdir: cannot create directory 'f': Not a directory\nmkdir: missing operand\nTry 'mkdir --help' for more information.\nmkdir: invalid mode '999'\n1\n",
    );
    check(
        "mkdir -p d/e; echo hi > f; echo ho > g; umask 022",
        "(rmdir nonex; rmdir f; rmdir d; rmdir -v d/e; mkdir -p a/b/c; rmdir -pv a/b/c; rmdir; echo $?) 2>&1",
        "rmdir: failed to remove 'nonex': No such file or directory\nrmdir: failed to remove 'f': Not a directory\nrmdir: failed to remove 'd': Directory not empty\nrmdir: removing directory, 'd/e'\nrmdir: removing directory, 'a/b/c'\nrmdir: removing directory, 'a/b'\nrmdir: removing directory, 'a'\nrmdir: missing operand\nTry 'rmdir --help' for more information.\n1\n",
    );
    check(
        "mkdir -p d/e; echo hi > f; echo ho > g; umask 022",
        "(rm nonex; rm d; rm -f nonex; echo $?; rm; rm -v f; rm -r .; rm -r /; rm f/ g/; rm -rv d; echo $?) 2>&1",
        "rm: cannot remove 'nonex': No such file or directory\nrm: cannot remove 'd': Is a directory\n0\nrm: missing operand\nTry 'rm --help' for more information.\nremoved 'f'\nrm: refusing to remove '.' or '..' directory: skipping '.'\nrm: it is dangerous to operate recursively on '/'\nrm: use --no-preserve-root to override this failsafe\nrm: cannot remove 'f/': No such file or directory\nrm: cannot remove 'g/': Not a directory\nremoved directory 'd/e'\nremoved directory 'd'\n0\n",
    );
    check(
        "mkdir -p d/e; echo hi > f; echo ho > g; umask 022",
        "(cp f; cp nonex g; cp d g; cp -r d g; cp f f; cp -v f g; cp f g h; cp -r d d; cp -rv d n; ls n; echo $?) 2>&1",
        "cp: missing destination file operand after 'f'\nTry 'cp --help' for more information.\ncp: cannot stat 'nonex': No such file or directory\ncp: -r not specified; omitting directory 'd'\ncp: cannot overwrite non-directory 'g' with directory 'd'\ncp: 'f' and 'f' are the same file\n'f' -> 'g'\ncp: target 'h': No such file or directory\ncp: cannot copy a directory, 'd', into itself, 'd/d'\n'd' -> 'n'\n'd/e' -> 'n/e'\n'd/d' -> 'n/d'\n'd/d/e' -> 'n/d/e'\nd\ne\n0\n",
    );
    check(
        "mkdir -p d/e; echo hi > f; echo ho > g; umask 022",
        "(mv nonex x; mv f; mv d d/e; mv -v g h; mv h d; ls d; mv; echo $?) 2>&1",
        "mv: cannot stat 'nonex': No such file or directory\nmv: missing destination file operand after 'f'\nTry 'mv --help' for more information.\nmv: cannot move 'd' to a subdirectory of itself, 'd/e/d'\nrenamed 'g' -> 'h'\ne\nh\nmv: missing file operand\nTry 'mv --help' for more information.\n1\n",
    );
    check(
        "mkdir -p d/e; echo hi > f; echo ho > g; umask 022",
        "(ln -s f s; ln -s f s; ln nonex z; ln d dd; ln -sv f t; ln -v f hv; ln -sf g s; readlink s; ln f g h; ln -sr f d/e/rel; readlink d/e/rel; echo $?) 2>&1",
        "ln: failed to create symbolic link 's': File exists\nln: failed to access 'nonex': No such file or directory\nln: d: hard link not allowed for directory\n't' -> 'f'\n'hv' => 'f'\ng\nln: target 'h': No such file or directory\n../../f\n0\n",
    );
    check(
        "mkdir -p d/e; echo hi > f; echo ho > g; umask 022",
        "(touch x/y; touch -c nofile; ls nofile; touch -d \"2020-01-02 03:04:05\" f; stat -c %y f; touch -t 202001020304.05 g; stat -c %y g; touch -m -d @0 f; stat -c %Y f; touch -d foo f; touch; echo $?) 2>&1",
        "touch: cannot touch 'x/y': No such file or directory\nls: cannot access 'nofile': No such file or directory\n2020-01-02 03:04:05.000000000 +0000\n2020-01-02 03:04:05.000000000 +0000\n0\ntouch: invalid date format 'foo'\ntouch: missing file operand\nTry 'touch --help' for more information.\n1\n",
    );
    check(
        "mkdir -p d/e; echo hi > f; echo ho > g; umask 022",
        "(chmod 644 nonex; chmod 644; chmod -v 600 f; chmod -c 600 f; chmod -c 644 f; chmod -R go-rwx d; stat -c %A d d/e; chmod -w f; stat -c %a f; chmod 999 f; echo $?) 2>&1",
        "chmod: cannot access 'nonex': No such file or directory\nchmod: missing operand after '644'\nTry 'chmod --help' for more information.\nmode of 'f' changed from 0644 (rw-r--r--) to 0600 (rw-------)\nmode of 'f' changed from 0600 (rw-------) to 0644 (rw-r--r--)\ndrwx------\ndrwx------\n444\nchmod: invalid mode: '999'\nTry 'chmod --help' for more information.\n1\n",
    );
}

#[test]
fn env_options_and_lookup() {
    check(
        "",
        "(env -i A=1 B=2; env - A=1; env -u; env -i C=3 -u C; env -0 -i A=1 | tr \"\\0\" \"#\"; echo; env -C / pwd; env -i nosuch; echo $?; touch ne; env ./ne; echo $?; env -i sh -c \"echo ok \\$#\" x y) 2>&1",
        "A=1\nB=2\nA=1\nenv: option requires an argument -- 'u'\nTry 'env --help' for more information.\nenv: '-u': No such file or directory\nA=1#\n/\nenv: 'nosuch': No such file or directory\n127\nenv: './ne': Permission denied\n126\nok 1\n",
    );
}

#[test]
fn head_tail_cat_gnu() {
    check(
        "seq 1 20 > n.txt; printf \"x\\ny\\n\" > s.txt; mkdir d",
        "(tail -n 2 n.txt s.txt; tail -n1 nonex s.txt; echo $?; tail -n x n.txt; tail -c 1k n.txt | wc -c; tail +19 n.txt; tail -c +48 n.txt; tail -2l n.txt; printf \"a\\0b\\0c\\0\" | tail -z -n 2 | tr \"\\0\" \"#\"; echo) 2>&1",
        "==> n.txt <==\n19\n20\n\n==> s.txt <==\nx\ny\ntail: cannot open 'nonex' for reading: No such file or directory\n==> s.txt <==\ny\n1\ntail: invalid number of lines: 'x'\n51\n19\n20\n\n20\n19\n20\nb#c#\n",
    );
    check(
        "seq 1 20 > n.txt; printf \"x\\ny\\n\" > s.txt; mkdir d",
        "(head -n -17 n.txt; head -c -45 n.txt; head -q -n1 n.txt s.txt; head -n1 nonex s.txt; head -5c n.txt; echo; head -x; { head -n 2; cat; } < s.txt; head -n1 d; echo $?) 2>&1",
        "1\n2\n3\n1\n2\n3\n1\nx\nhead: cannot open 'nonex' for reading: No such file or directory\n==> s.txt <==\nx\n1\n2\n3\nhead: invalid option -- 'x'\nTry 'head --help' for more information.\nx\ny\nhead: error reading 'd': Is a directory\n1\n",
    );
    check(
        "printf \"a\\n\\n\\n\\tb\\x01\\x7f\\xc3\\xa9\\n\\nc\" > f; printf \"x\\ty\\n\" > g",
        "(cat -n f; cat -b f; cat -s f; cat -A f; cat -e f g; cat -ns f g; cat -x) 2>&1",
        "     1	a\n     2	\n     3	\n     4		bé\n     5	\n     6	c     1	a\n\n\n     2		bé\n\n     3	ca\n\n	bé\n\nca$\n$\n$\n^Ib^A^?M-CM-)$\n$\nca$\n$\n$\n	b^A^?M-CM-)$\n$\ncx	y$\n     1	a\n     2	\n     3		bé\n     4	\n     5	cx	y\ncat: invalid option -- 'x'\nTry 'cat --help' for more information.\n",
    );
    check(
        "",
        "(uname -s -o; uname -x; uname a; uname --sysn; echo $?) 2>&1",
        "Linux GNU/Linux\nuname: invalid option -- 'x'\nTry 'uname --help' for more information.\nuname: extra operand 'a'\nTry 'uname --help' for more information.\nLinux\n0\n",
    );
}

#[test]
fn tail_follows() {
    check(
        "",
        "echo a > f; echo x > g; tail -f f > out & sleep 0.5; echo b >> f; sleep 0.6; kill $!; tail -f g h 2>&1 > out2 & sleep 0.5; echo y >> g; sleep 0.6; kill $!; cat out out2",
        "tail: cannot open 'h' for reading: No such file or directory\na\nb\n==> g <==\nx\n\n==> g <==\ny\n",
    );
}

#[test]
fn xargs_gnu() {
    check(
        "",
        "(echo a b c | xargs -s 10 echo; echo aaaaaaaaaaaaa | xargs -s 12 echo; echo \"rc=$?\"; echo a | xargs -n 0 echo; echo \"a 'b\" | xargs echo; echo rc=$?; echo a | xargs nosuch; echo rc=$?; echo a b | xargs -n1 false; echo rc=$?) 2>&1",
        "a b\nc\nxargs: argument line too long\nrc=1\nxargs: value 0 for -n option should be >= 1\nTry 'xargs --help' for more information.\nxargs: unmatched single quote; by default quotes are special to xargs unless you use the -0 option\na\nrc=1\nxargs: failed to run command 'nosuch': No such file or directory\nrc=127\nrc=123\n",
    );
    check(
        "",
        "(printf \"a b\\nc\\n\" | xargs -t -n1 echo; printf \"a\\n\\n b \\n\" | xargs -I{} echo \"[{}]\"; printf \"a b \\nc\\nd\\n\" | xargs -L1 echo; printf \"x\\nEND\\ny\\n\" | xargs -E END echo; printf \"a:b:c\" | xargs -d: -n1 echo; echo | xargs -r echo x; printf \"a\\0b c\\0\" | xargs -0 -n1 echo; seq 4 | xargs -P 2 -n1 echo | sort) 2>&1",
        "echo a\na\necho b\nb\necho c\nc\n[a]\n[b ]\na b c\nd\nx\na\nb\nc\na\nb c\n1\n2\n3\n4\n",
    );
}

#[test]
fn ls_gnu() {
    check(
        "umask 022; mkdir -p d/sub e; echo hello > d/x; printf \"%3000s\" > big; ln -s f l; ln -s nonex dangling; ln -s d ld; touch .hid B a_ Z _u \"sp ace\" f; chmod +x B; for i in 1 2 3 4 5 6 7 8 9 10 11 12; do touch \"file$i\"; done; touch -h -d @1000000000 * .hid d/* d .",
        "(ls; ls -a; ls -A | head -3; ls -d d e; ls -R d; ls -S big dangling f; ls -r | head -3; ls -C; COLUMNS=40 ls -x; ls -w 30 -C; ls -F; ls -1F d ld l B; ls -m; ls -Q | head -2; ls -v | head -6; ls -X | head -3) 2>&1",
        "B\nZ\n_u\na_\nbig\nd\ndangling\ne\nf\nfile1\nfile10\nfile11\nfile12\nfile2\nfile3\nfile4\nfile5\nfile6\nfile7\nfile8\nfile9\nl\nld\nsp ace\n.\n..\n.hid\nB\nZ\n_u\na_\nbig\nd\ndangling\ne\nf\nfile1\nfile10\nfile11\nfile12\nfile2\nfile3\nfile4\nfile5\nfile6\nfile7\nfile8\nfile9\nl\nld\nsp ace\n.hid\nB\nZ\nd\ne\nd:\nsub\nx\n\nd/sub:\nbig\ndangling\nf\nsp ace\nld\nl\nB  _u  big  dangling  f      file10  file12  file3  file5  file7  file9  ld\nZ  a_  d    e	      file1  file11  file2   file4  file6  file8  l	 sp ace\nB	Z	  _u	  a_	  big\nd	dangling  e	  f	  file1\nfile10	file11	  file12  file2   file3\nfile4	file5	  file6   file7   file8\nfile9	l	  ld	  sp ace\nB    dangling  file12  file7\nZ    e	       file2   file8\n_u   f	       file3   file9\na_   file1     file4   l\nbig  file10    file5   ld\nd    file11    file6   sp ace\nB*\nZ\n_u\na_\nbig\nd/\ndangling@\ne/\nf\nfile1\nfile10\nfile11\nfile12\nfile2\nfile3\nfile4\nfile5\nfile6\nfile7\nfile8\nfile9\nl@\nld@\nsp ace\nB*\nl@\nld@\n\nd:\nsub/\nx\nB, Z, _u, a_, big, d, dangling, e, f, file1, file10, file11, file12, file2,\nfile3, file4, file5, file6, file7, file8, file9, l, ld, sp ace\n\"B\"\n\"Z\"\nB\nZ\na_\nbig\nd\ndangling\nB\nZ\n_u\n",
    );
    check(
        "umask 022; mkdir -p d/sub e; echo hello > d/x; printf \"%3000s\" > big; ln -s f l; ln -s nonex dangling; ln -s d ld; touch .hid B a_ Z _u \"sp ace\" f; chmod +x B; for i in 1 2 3 4 5 6 7 8 9 10 11 12; do touch \"file$i\"; done; touch -h -d @1000000000 * .hid d/* d .",
        "(ls -lL dangling; echo rc=$?; ls -goL | grep -v '^[dt]'; echo rc=${PIPESTATUS[0]}; ls -L dangling l; ls -go --time-style=long-iso f big; ls -go --full-time f; ls -gos d/x; ls -goh big; ls -s --block-size=1 big; ls -go --block-size=K big; ls nonex; echo rc=$?; ls -z; ls --sort=foo; echo rc=$?) 2>&1",
        "ls: cannot access 'dangling': No such file or directory\nrc=2\nls: cannot access 'dangling': No such file or directory\n-rwxr-xr-x 1    0 Sep  9  2001 B\n-rw-r--r-- 1    0 Sep  9  2001 Z\n-rw-r--r-- 1    0 Sep  9  2001 _u\n-rw-r--r-- 1    0 Sep  9  2001 a_\n-rw-r--r-- 1 3000 Sep  9  2001 big\nl????????? ?    ?            ? dangling\n-rw-r--r-- 1    0 Sep  9  2001 f\n-rw-r--r-- 1    0 Sep  9  2001 file1\n-rw-r--r-- 1    0 Sep  9  2001 file10\n-rw-r--r-- 1    0 Sep  9  2001 file11\n-rw-r--r-- 1    0 Sep  9  2001 file12\n-rw-r--r-- 1    0 Sep  9  2001 file2\n-rw-r--r-- 1    0 Sep  9  2001 file3\n-rw-r--r-- 1    0 Sep  9  2001 file4\n-rw-r--r-- 1    0 Sep  9  2001 file5\n-rw-r--r-- 1    0 Sep  9  2001 file6\n-rw-r--r-- 1    0 Sep  9  2001 file7\n-rw-r--r-- 1    0 Sep  9  2001 file8\n-rw-r--r-- 1    0 Sep  9  2001 file9\n-rw-r--r-- 1    0 Sep  9  2001 l\n-rw-r--r-- 1    0 Sep  9  2001 sp ace\nrc=1\nls: cannot access 'dangling': No such file or directory\nl\n-rw-r--r-- 1 3000 2001-09-09 01:46 big\n-rw-r--r-- 1    0 2001-09-09 01:46 f\n-rw-r--r-- 1 0 2001-09-09 01:46:40.000000000 +0000 f\n4 -rw-r--r-- 1 6 Sep  9  2001 d/x\n-rw-r--r-- 1 3.0K Sep  9  2001 big\n4096 big\n-rw-r--r-- 1 3K Sep  9  2001 big\nls: cannot access 'nonex': No such file or directory\nrc=2\nls: invalid option -- 'z'\nTry 'ls --help' for more information.\nls: invalid argument 'foo' for '--sort'\nValid arguments are:\n  - 'none'\n  - 'size'\n  - 'time'\n  - 'version'\n  - 'extension'\n  - 'name'\n  - 'width'\nTry 'ls --help' for more information.\nrc=1\n",
    );
}

#[test]
fn date_gnu() {
    check(
        "",
        "(date -d @1000000000; date -R -d @1000000000; date -Ins -d @1000000000.5; date --rfc-3339=seconds -d @1000000000; date -d @1000000000 \"+%a %A %b %B %c %C %d %D %e %F %g %G %h %H %I %j %k %l %m %M %N %p %P %q %r %R %s %S %T %u %U %V %w %W %x %X %y %Y %z %:z %::z %:::z %Z %%\"; date -d @1000000000 \"+%-d %_H %^a %#Z %05d %10A %-10A %3N %+6Y %Ek %\"; TZ=Asia/Kolkata date -d @0 \"+%z %:z %:::z %-:z\"; date -d 2020-02-30; date -x; date 1 2; echo rc=$?) 2>&1",
        "Sun Sep  9 01:46:40 UTC 2001\nSun, 09 Sep 2001 01:46:40 +0000\n2001-09-09T01:46:40,500000000+00:00\n2001-09-09 01:46:40+00:00\nSun Sunday Sep September Sun Sep  9 01:46:40 2001 20 09 09/09/01  9 2001-09-09 01 2001 Sep 01 01 252  1  1 09 46 000000000 AM am 3 01:46:40 AM 01:46 1000000000 40 01:46:40 7 36 36 0 36 09/09/01 01:46:40 01 2001 +0000 +00:00 +00:00:00 +00 UTC %\n9  1 SUN utc 00009     Sunday Sunday 000 +02001 %Ek %\n+0530 +05:30 +05:30 +5:30\ndate: invalid date '2020-02-30'\ndate: invalid option -- 'x'\nTry 'date --help' for more information.\ndate: extra operand '2'\nTry 'date --help' for more information.\nrc=1\n",
    );
    check(
        "",
        "(for d in \"2001-09-09 01:46:40 +0200\" \"2020-01-15 12:00 +1 day\" \"2020-01-31 +1 month\" \"Jan 5 2020 10:30pm\" \"1/5/2020\" \"5 Jan 2020\" \"1-jan-2020\" \"Sun, 29 Feb 2004 16:21:42 -0800\" \"2020-01-01 + 1 week 2 days\" \"2020-06-01 12:00 EST\" \"TZ=\\\"Asia/Tokyo\\\" 2020-06-01 12:00\" \"20010909 0146\" \"1970-01-01 UTC 1234 seconds\" \"Jan 1 100\" \"1/2/3\" \"2020-01-15 3 hours ago\"; do date -u -d \"$d\" \"+%F %T\"; done; date -d \"2020-01-01 noon\"; echo rc=$?) 2>&1",
        "2001-09-08 23:46:40\n2020-01-16 11:00:00\n2020-03-02 00:00:00\n2020-01-05 22:30:00\n2020-01-05 00:00:00\n2020-01-05 00:00:00\n2020-01-01 00:00:00\n2004-03-01 00:21:42\n2020-01-10 00:00:00\n2020-06-01 17:00:00\n2020-06-01 03:00:00\n2001-09-09 01:46:00\n1970-01-01 00:20:34\n0100-01-01 00:00:00\n0003-01-02 00:00:00\n2020-01-14 21:00:00\ndate: invalid date '2020-01-01 noon'\nrc=1\n",
    );
}

#[test]
fn sed_gnu() {
    check(
        "printf \"one\\ntwo\\nthree\\nfour\\nfive\\n\" > n.txt; printf \"x\\ny\\n\" > s.txt; printf \"a\\necho FROM_CMD\\nb\\n\" > cmd.txt; printf '%080d\\001\\t\\\\\\n' 0 > w.txt",
        "(sed -n '2{p;w out\n}' n.txt; cat out; sed 's/o/0/w out2' n.txt >/dev/null; cat out2; sed -n '/t/W out3' n.txt; cat out3; sed -n 'w /dev/stdout' s.txt; sed '1d;w never' s.txt; ls never; sed F n.txt s.txt | head -4; sed -s '1F' n.txt s.txt; sed -s -n '$=' n.txt s.txt; sed 'R s.txt' n.txt; sed -n 'l 20' w.txt) 2>&1",
        "two\ntwo\n0ne\ntw0\nf0ur\ntwo\nthree\nx\ny\ny\nnever\nn.txt\none\nn.txt\ntwo\nn.txt\none\ntwo\nthree\nfour\nfive\ns.txt\nx\ny\n5\n2\none\nx\ntwo\ny\nthree\nfour\nfive\n0000000000000000000\\\n0000000000000000000\\\n0000000000000000000\\\n0000000000000000000\\\n0000\\001\\t\\\\$\n",
    );
    check(
        "printf \"one\\ntwo\\nthree\\nfour\\nfive\\n\" > n.txt; printf \"x\\ny\\n\" > s.txt; printf \"a\\necho FROM_CMD\\nb\\n\" > cmd.txt; printf '%080d\\001\\t\\\\\\n' 0 > w.txt",
        "(sed '1e echo hi' s.txt; sed '2e' cmd.txt; sed 's/.*/echo X&/e' s.txt; cp n.txt i1; sed -i.bak 's/one/ONE/' i1; cat i1 i1.bak | head -2; cp n.txt i3; mkdir bk; sed -i'bk/*.orig' 's/two/2/' i3; ls bk; cp n.txt i4; sed --in-place=_x '1q' i4; cat i4; ls i4*; sed -i 1d; echo rc=$?) 2>&1",
        "hi\nx\ny\na\nFROM_CMD\nb\nXx\nXy\nONE\ntwo\ni3.orig\none\ni4\ni4_x\nsed: no input files\nrc=4\n",
    );
    check(
        "printf \"one\\ntwo\\nthree\\nfour\\nfive\\n\" > n.txt; printf \"x\\ny\\n\" > s.txt; printf \"a\\necho FROM_CMD\\nb\\n\" > cmd.txt; printf '%080d\\001\\t\\\\\\n' 0 > w.txt",
        "(sed '1a\\\n  multi\\\nline' s.txt; sed '1a foo\\tbar' s.txt; sed '1a\\ttab' s.txt; sed -e '1a hello' -e '2i\\' -e 'world' s.txt; sed '1c\\' s.txt; sed '$a end' s.txt; printf a | sed '$a\\'; echo 'hello' | sed 'y/abcdefghij/ABCDEFGHIJ/'; echo abc | sed 'y/abc/\\x41\\o102\\d067/'; echo 'a b' | sed 'y/ /\\n/'; echo abc | sed 'y/ab/x/'; echo rc=$?) 2>&1",
        "x\n  multi\nline\ny\nx\nfoo	bar\ny\nx\nttab\ny\nx\nhello\nworld\ny\ny\nx\ny\nend\na\nHEllo\nABC\na\nb\nsed: -e expression #1, char 7: 'y' command strings have different lengths\nrc=1\n",
    );
    check(
        "printf \"one\\ntwo\\nthree\\nfour\\nfive\\n\" > n.txt; printf \"x\\ny\\n\" > s.txt; printf \"a\\necho FROM_CMD\\nb\\n\" > cmd.txt; printf '%080d\\001\\t\\\\\\n' 0 > w.txt",
        "(printf 'ab\\ncd\\n' | sed 'N;s/^c/X/M'; printf 'ab\\ncd\\n' | sed 'N;s/b$/X/M'; printf 'ab\\ncd\\n' | sed 'N;s/a.*/X/M'; printf 'Ab\\nab\\n' | sed -n '/A/Ip'; sed '0,/o/s//0/' n.txt; sed '1,/o/s//0/' n.txt; echo rc=$?; sed -n '0~2p' n.txt; sed '/two/,+1d' n.txt; sed '2,~4d' n.txt; sed '0,5d' n.txt; sed -n '2,/o/p' n.txt; yes | sed 3q; printf 'a\\nb' | sed p; echo; printf 'x\\n' | sed '#n') 2>&1",
        "ab\nXd\naX\ncd\nX\ncd\nAb\nab\n0ne\ntwo\nthree\nfour\nfive\nsed: -e expression #1, char 0: no previous regular expression\nrc=1\ntwo\nfour\none\nfour\nfive\none\nfive\nsed: -e expression #1, char 4: invalid usage of line address 0\ntwo\nthree\nfour\ny\ny\ny\na\na\nb\nb\n",
    );
    check(
        "printf \"one\\ntwo\\nthree\\nfour\\nfive\\n\" > n.txt; printf \"x\\ny\\n\" > s.txt; printf \"a\\necho FROM_CMD\\nb\\n\" > cmd.txt; printf '%080d\\001\\t\\\\\\n' 0 > w.txt",
        "(for s in k s/a 'b foo' '}' '{p' s/x/y/q y/a/ 0p 2!!p s/a/b/gg a ': ' /x 's/\\(/x/' 's/x/\\1/' 'q 5 6' r dp 1#x 'v 9.0' 1,p; do echo x | sed \"$s\"; echo \"rc=$?\"; done) 2>&1",
        "sed: -e expression #1, char 1: unknown command: 'k'\nrc=1\nsed: -e expression #1, char 3: unterminated 's' command\nrc=1\nsed: can't find label for jump to 'foo'\nrc=4\nsed: -e expression #1, char 1: unexpected '}'\nrc=1\nsed: -e expression #1, char 0: unmatched '{'\nrc=1\nsed: -e expression #1, char 7: unknown option to 's'\nrc=1\nsed: -e expression #1, char 4: unterminated 'y' command\nrc=1\nsed: -e expression #1, char 2: invalid usage of line address 0\nrc=1\nsed: -e expression #1, char 3: multiple '!'s\nrc=1\nsed: -e expression #1, char 8: multiple 'g' options to 's' command\nrc=1\nsed: -e expression #1, char 1: expected \\ after 'a', 'c' or 'i'\nrc=1\nsed: -e expression #1, char 2: \":\" lacks a label\nrc=1\nsed: -e expression #1, char 2: unterminated address regex\nrc=1\nsed: -e expression #1, char 7: Unmatched ( or \\(\nrc=1\nsed: -e expression #1, char 7: invalid reference \\1 on 's' command's RHS\nrc=1\nsed: -e expression #1, char 5: extra characters after command\nrc=1\nsed: -e expression #1, char 1: missing filename in r/R/w/W commands\nrc=1\nsed: -e expression #1, char 2: extra characters after command\nrc=1\nsed: -e expression #1, char 2: comments don't accept any addresses\nrc=1\nsed: -e expression #1, char 5: expected newer version of sed\nrc=1\nsed: -e expression #1, char 3: unexpected ','\nrc=1\n",
    );
}

#[test]
fn grep_gnu() {
    check(
        "printf 'foo bar\\nBaz qux\\nfoo\\nline4 x\\nfoobar\\n' > g.txt; echo nothing > g2.txt; mkdir -p d/sub d/a .hd; printf 'foo\\n' > d/f1.c; printf 'foo\\n' > d/sub/f2.h; printf 'xfoo\\n' > d/a/z.c; printf 'foo\\n' > d/b.txt; printf 'foo\\0bin\\n' > bin.dat; printf 'foo\\n' > .hd/h; for i in 1 2 3 4 5 6 7 8 9 10; do echo \"l$i\" >> c.txt; done; echo foo > d/sub/foo.c; ln -s ../g.txt d/link; ln -s sub d/dlink",
        "(grep -n foo g.txt g2.txt; grep -c foo g.txt g2.txt; grep -L foo g.txt g2.txt; echo rc=$?; grep -on \"o\\+\" g.txt; grep -w foo g.txt; grep -x foo g.txt; grep foo nonex; echo rc=$?; grep -qs foo nonex g.txt; echo rc=$?; grep -r foo d | sort; grep -rl foo d | sort; grep -r --include=\"*.c\" foo d | sort; grep -r --exclude-dir=sub foo d | sort; grep foo d; echo rc=$?) 2>&1",
        "g.txt:1:foo bar\ng.txt:3:foo\ng.txt:5:foobar\ng.txt:3\ng2.txt:0\ng2.txt\nrc=0\n1:oo\n3:oo\n5:oo\nfoo bar\nfoo\nfoo\ngrep: nonex: No such file or directory\nrc=2\nrc=0\nd/a/z.c:xfoo\nd/b.txt:foo\nd/f1.c:foo\nd/sub/f2.h:foo\nd/sub/foo.c:foo\nd/a/z.c\nd/b.txt\nd/f1.c\nd/sub/f2.h\nd/sub/foo.c\nd/a/z.c:xfoo\nd/f1.c:foo\nd/sub/foo.c:foo\nd/a/z.c:xfoo\nd/b.txt:foo\nd/f1.c:foo\ngrep: d: Is a directory\nrc=2\n",
    );
    check(
        "printf 'foo bar\\nBaz qux\\nfoo\\nline4 x\\nfoobar\\n' > g.txt; echo nothing > g2.txt; mkdir -p d/sub d/a .hd; printf 'foo\\n' > d/f1.c; printf 'foo\\n' > d/sub/f2.h; printf 'xfoo\\n' > d/a/z.c; printf 'foo\\n' > d/b.txt; printf 'foo\\0bin\\n' > bin.dat; printf 'foo\\n' > .hd/h; for i in 1 2 3 4 5 6 7 8 9 10; do echo \"l$i\" >> c.txt; done; echo foo > d/sub/foo.c; ln -s ../g.txt d/link; ln -s sub d/dlink",
        "(grep -A1 l c.txt; grep -n -C1 -e l3 -e l8 c.txt; grep -A0 -e l3 -e l5 c.txt; grep -m1 -A2 foo g.txt; grep --group-separator=XX -A0 -e l3 -e l5 c.txt; grep -2 l5 c.txt; grep foo bin.dat; echo rc=$?; grep -c foo bin.dat; grep -I foo bin.dat g.txt; grep -b foo g.txt; grep -E \"(\" g.txt; echo rc=$?; grep; echo rc=$?; echo foo | grep --label=X -H foo; grep -P \"o\\d*b\" g.txt) 2>&1",
        "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\n2-l2\n3:l3\n4-l4\n--\n7-l7\n8:l8\n9-l9\nl3\n--\nl5\nfoo bar\nBaz qux\nfoo\nl3\nXX\nl5\nl3\nl4\nl5\nl6\nl7\ngrep: bin.dat: binary file matches\nrc=0\n1\ng.txt:foo bar\ng.txt:foo\ng.txt:foobar\n0:foo bar\n16:foo\n28:foobar\ngrep: Unmatched ( or \\(\nrc=2\nUsage: grep [OPTION]... PATTERNS [FILE]...\nTry 'grep --help' for more information.\nrc=2\nX:foo\nfoobar\n",
    );
}

#[test]
fn text_utils_gnu() {
    check(
        "printf 'b 2\\na 10\\nc 1\\na 10\\nB 3\\n\\n' > s.txt; printf 'one two\\nthree  four five\\n\\tsix\\n' > w.txt; printf 'a:b:c\\nd:e\\nfgh\\n' > c.txt; printf 'x\\nx\\ny\\nX\\nx\\n' > u.txt; printf 'no newline' > nn.txt; mkdir d; ln -s s.txt l; ln -s nonex dang",
        "(wc s.txt; wc -l s.txt w.txt; wc -m w.txt; wc -L w.txt; wc < w.txt; wc -lw w.txt nonex; echo rc=$?; wc --total=only w.txt s.txt; sort -c s.txt; echo rc=$?; sort -V <<< \"a10\na2\na1.5\"; sort -M <<< \"Mar\nJan\nfeb\"; sort -m s.txt s.txt | head -3; sort -k0 s.txt; sort nonex; sort -t \"\" s.txt; echo rc=$?) 2>&1",
        " 6 10 23 s.txt\n 6 s.txt\n 3 w.txt\n 9 total\n30 w.txt\n16 w.txt\n 3  6 30\n 3  6 w.txt\nwc: nonex: No such file or directory\n 3  6 total\nrc=1\n9 16 53\nsort: s.txt:2: disorder: a 10\nrc=1\na1.5\na2\na10\nJan\nfeb\nMar\nb 2\na 10\nb 2\nsort: field number is zero: invalid field specification '0'\nsort: cannot read: nonex: No such file or directory\nsort: empty tab\nrc=2\n",
    );
    check(
        "printf 'b 2\\na 10\\nc 1\\na 10\\nB 3\\n\\n' > s.txt; printf 'one two\\nthree  four five\\n\\tsix\\n' > w.txt; printf 'a:b:c\\nd:e\\nfgh\\n' > c.txt; printf 'x\\nx\\ny\\nX\\nx\\n' > u.txt; printf 'no newline' > nn.txt; mkdir d; ln -s s.txt l; ln -s nonex dang",
        "(uniq -c u.txt; uniq -D u.txt; uniq --group=both u.txt; uniq -w1 u.txt; uniq a b c; cut -d: -f2 --complement c.txt; cut --output-delimiter=- -d: -f1,2 c.txt; cut -f0 c.txt; cut -c3-1 c.txt; cut -f1,,2 c.txt; cut -d: -c1 c.txt; echo rc=$?) 2>&1",
        "      2 x\n      1 y\n      1 X\n      1 x\nx\nx\n\nx\nx\n\ny\n\nX\n\nx\n\nx\ny\nX\nx\nuniq: extra operand 'c'\nTry 'uniq --help' for more information.\na:c\nd\nfgh\na-b\nd-e\nfgh\ncut: fields are numbered from 1\nTry 'cut --help' for more information.\ncut: invalid decreasing range\nTry 'cut --help' for more information.\ncut: fields are numbered from 1\nTry 'cut --help' for more information.\ncut: an input delimiter makes sense\n	only when operating on fields\nTry 'cut --help' for more information.\nrc=1\n",
    );
    check(
        "printf 'b 2\\na 10\\nc 1\\na 10\\nB 3\\n\\n' > s.txt; printf 'one two\\nthree  four five\\n\\tsix\\n' > w.txt; printf 'a:b:c\\nd:e\\nfgh\\n' > c.txt; printf 'x\\nx\\ny\\nX\\nx\\n' > u.txt; printf 'no newline' > nn.txt; mkdir d; ln -s s.txt l; ln -s nonex dang",
        "(echo abc | tr -t abc x; tr a; echo abc | tr -d a b; echo abc | tr \"[a*]\" x; echo abc | tr \"[:lower:]\" \"[:digit:]\"; echo abc | tr -d \"[=b=]\"; seq -f %x 3; seq a; seq 1 0 3; seq inf | head -2; seq -w 0.5 1 3; echo q | tee -p t3; basename -s .txt a.txt b.txt; basename -a x/y z/w; basename a b c; dirname a/b/ x/y; dirname; echo rc=$?) 2>&1",
        "xbc\ntr: missing operand after 'a'\nTwo strings must be given when translating.\nTry 'tr --help' for more information.\ntr: extra operand 'b'\nOnly one string may be given when deleting without squeezing repeats.\nTry 'tr --help' for more information.\ntr: the [c*] repeat construct may not appear in string1\ntr: when translating, the only character classes that may appear in\nstring2 are 'upper' and 'lower'\nac\nseq: format '%x' has unknown %x directive\nseq: invalid floating point argument: 'a'\nTry 'seq --help' for more information.\nseq: invalid Zero increment value: '0'\nTry 'seq --help' for more information.\n1\n2\n0.5\n1.5\n2.5\nq\na\nb\ny\nw\nbasename: extra operand 'c'\nTry 'basename --help' for more information.\na\nx\ndirname: missing operand\nTry 'dirname --help' for more information.\nrc=1\n",
    );
    check(
        "printf 'b 2\\na 10\\nc 1\\na 10\\nB 3\\n\\n' > s.txt; printf 'one two\\nthree  four five\\n\\tsix\\n' > w.txt; printf 'a:b:c\\nd:e\\nfgh\\n' > c.txt; printf 'x\\nx\\ny\\nX\\nx\\n' > u.txt; printf 'no newline' > nn.txt; mkdir d; ln -s s.txt l; ln -s nonex dang",
        "(readlink -f dang | sed \"s|.*/||\"; readlink -e dang; echo rc=$?; readlink -v s.txt; realpath --relative-to=d s.txt; realpath --relative-base=. s.txt /etc; realpath -e dang; stat -c \"%n %s %F %a %h\" s.txt l; stat -c \"%n %F %a\" d; stat -c \"%10.3n|%.2s|%-5s|%05s|%#a\" s.txt; stat nonex; stat -t s.txt | wc -w; echo rc=$?) 2>&1",
        "nonex\nrc=1\nreadlink: s.txt: Invalid argument\n../s.txt\ns.txt\n/etc\nrealpath: dang: No such file or directory\ns.txt 23 regular file 644 1\nl 5 symbolic link 777 1\nd directory 755\n       s.t|23|23   |00023|0644\nstat: cannot statx 'nonex': No such file or directory\n16\nrc=0\n",
    );
}

#[test]
fn find_and_misc_gnu() {
    check(
        "mkdir -p d/sub/deep e; touch d/a.c d/b.h d/sub/c.c d/sub/deep/x .h; ln -s a.c d/l; echo data > d/sz; chmod 755 d/b.h; touch -d @1000 d/old",
        "(find d -name \"*.c\" | sort; find d -type l; find d -empty | sort; find d -perm 755 | sort; find nonex; echo rc=$?; find d -foo; find d -name; find d -type d -printf \"%p %f %h %d %y %m\\n\" -o -printf \"%p %s %f %h %d %y %m\\n\" | sort; find d -regex \".*\\.c\" | sort; find d -regextype posix-extended -regex \"d/(a|b)\\..*\" | sort; find d -quit; find d -samefile d/a.c; find d/sub -print -quit; find d -name \"*.c\" -exec echo X {} \\; | sort; find d -type f -newermt 2000-01-01 | wc -l) 2>&1",
        "d/a.c\nd/sub/c.c\nd/l\nd/a.c\nd/b.h\nd/old\nd/sub/c.c\nd/sub/deep/x\nd\nd/b.h\nd/sub\nd/sub/deep\nfind: 'nonex': No such file or directory\nrc=1\nfind: unknown predicate `-foo'\nfind: missing argument to `-name'\nd d . 0 d 755\nd/a.c 0 a.c d 1 f 644\nd/b.h 0 b.h d 1 f 755\nd/l 3 l d 1 l 777\nd/old 0 old d 1 f 644\nd/sub sub d 1 d 755\nd/sub/c.c 0 c.c d/sub 2 f 644\nd/sub/deep deep d/sub 2 d 755\nd/sub/deep/x 0 x d/sub/deep 3 f 644\nd/sz 5 sz d 1 f 644\nd/a.c\nd/sub/c.c\nd/a.c\nd/b.h\nd/a.c\nd/sub\nX d/a.c\nX d/sub/c.c\n5\n",
    );
    check(
        "",
        "(mktemp XXX | wc -c; echo rc=$?; mktemp -t a/bXXX; mktemp --suffix=x aXX; mktemp a b; sleep; sleep x; echo rc=$?; sleep 0.1s 0; id nosuchuser) 2>&1",
        "4\nrc=0\nmktemp: invalid template, 'a/bXXX', contains directory separator\nmktemp: too few X's in template 'aXX'\nmktemp: too many templates\nTry 'mktemp --help' for more information.\nsleep: missing operand\nTry 'sleep --help' for more information.\nsleep: invalid time interval 'x'\nTry 'sleep --help' for more information.\nrc=1\nid: 'nosuchuser': no such user\n",
    );
}

#[test]
fn du_df_expr_od_gnu() {
    check(
        "mkdir -p du/a/b; printf \"%5000s\" > du/a/f; ln du/a/f du/h",
        "(du -b du/a/f; du --apparent-size -sb du/a; du -s -a du; du nonex; echo rc=$?; df nonex; echo rc=$?; df / | head -1 | tr -s ' '; df -P / | head -1 | tr -s ' '; df -h / | head -1 | tr -s ' '; df -i / | head -1 | tr -s ' ') 2>&1",
        "5000	du/a/f\n5000	du/a\ndu: cannot both summarize and show all entries\nTry 'du --help' for more information.\ndu: cannot access 'nonex': No such file or directory\nrc=1\ndf: nonex: No such file or directory\nrc=1\nFilesystem 1K-blocks Used Available Use% Mounted on\nFilesystem 1024-blocks Used Available Capacity Mounted on\nFilesystem Size Used Avail Use% Mounted on\nFilesystem Inodes IUsed IFree IUse% Mounted on\n",
    );
    check(
        "",
        "for e in \"1 + 2\" \"5 / 0\" \"a + 1\" \"abc : 'a\\(.\\)'\" \"abc : 'b'\" \"abc : '.*'\" \"length abc\" \"substr hello 2 3\" \"index hello l\" \"match abc 'a.'\" \"3 \\< 10\" \"a \\< b\" \"10 \\> 9\" \"'' \\| 0\" \"0 \\& 1\" \"1 \\| 2\" \"\\( 1 + 2 \\) \\* 3\" \"+ length\" \"1 +\" \"1 2\" \"\" \"-5 % 3\" \"99999999999999999999 + 1\" \"x = x\" \"1 = 01\" \"abc : 'x*'\" \"a : '\\(b\\)'\" \"1 - - 1\" \"--  -1\" \"1 / 2\" \"7 % -3\" \"substr abc 0 1\" \"length\" \"\\( 1\" \"1 \\)\" \"length length\" \"substr abc 2 99\" \"match a\" \"X\\$foo : 'X\\(.*\\)'\" \"'' = ''\" \"00\" \"-0 \\| 1\" \"a : 'a\\|b'\" \"ab : 'a\\{2\\}'\"; do printf '%s => ' \"$e\"; eval \"expr $e\" 2>&1 | tr '\\n' ' '; echo \"rc=${PIPESTATUS[0]}\"; done",
        "1 + 2 => 3 rc=0\n5 / 0 => expr: division by zero rc=2\na + 1 => expr: non-integer argument rc=2\nabc : 'a\\(.\\)' => b rc=0\nabc : 'b' => 0 rc=1\nabc : '.*' => 3 rc=0\nlength abc => 3 rc=0\nsubstr hello 2 3 => ell rc=0\nindex hello l => 3 rc=0\nmatch abc 'a.' => 2 rc=0\n3 \\< 10 => 1 rc=0\na \\< b => 1 rc=0\n10 \\> 9 => 1 rc=0\n'' \\| 0 => 0 rc=1\n0 \\& 1 => 0 rc=1\n1 \\| 2 => 1 rc=0\n\\( 1 + 2 \\) \\* 3 => 9 rc=0\n+ length => length rc=0\n1 + => expr: syntax error: missing argument after '+' rc=2\n1 2 => expr: syntax error: unexpected argument '2' rc=2\n => expr: missing operand Try 'expr --help' for more information. rc=2\n-5 % 3 => -2 rc=0\n99999999999999999999 + 1 => 100000000000000000000 rc=0\nx = x => 1 rc=0\n1 = 01 => 1 rc=0\nabc : 'x*' => 0 rc=1\na : '\\(b\\)' =>  rc=1\n1 - - 1 => expr: non-integer argument rc=2\n--  -1 => -1 rc=0\n1 / 2 => 0 rc=1\n7 % -3 => 1 rc=0\nsubstr abc 0 1 =>  rc=1\nlength => expr: syntax error: missing argument after 'length' rc=2\n\\( 1 => expr: syntax error: expecting ')' after '1' rc=2\n1 \\) => expr: syntax error: unexpected argument ')' rc=2\nlength length => expr: syntax error: missing argument after 'length' rc=2\nsubstr abc 2 99 => bc rc=0\nmatch a => expr: syntax error: missing argument after 'a' rc=2\nX$foo : 'X\\(.*\\)' =>  rc=1\n'' = '' => 1 rc=0\n00 => 00 rc=1\n-0 \\| 1 => 1 rc=0\na : 'a\\|b' => 1 rc=0\nab : 'a\\{2\\}' => 0 rc=1\n",
    );
    check(
        "printf 'hello\\n\\0\\001\\377world' > od.dat",
        "(od od.dat; od -c od.dat; od -An -tx1 od.dat; od -tx1z od.dat; od -a od.dat; od -t d2 od.dat; od -t u4 -A x od.dat; od -b -N 4 od.dat; od -j 3 -c od.dat; head -c 64 /dev/zero | od; od -t x8 od.dat; od -c -tx1 od.dat; od -t q od.dat; echo rc=$?) 2>&1",
        "0000000 062550 066154 005157 000400 073777 071157 062154\n0000016\n0000000   h   e   l   l   o  \\n  \\0 001 377   w   o   r   l   d\n0000016\n 68 65 6c 6c 6f 0a 00 01 ff 77 6f 72 6c 64\n0000000 68 65 6c 6c 6f 0a 00 01 ff 77 6f 72 6c 64        >hello....world<\n0000016\n0000000   h   e   l   l   o  nl nul soh del   w   o   r   l   d\n0000016\n0000000  25960  27756   2671    256  30719  29295  25708\n0000016\n000000 1819043176   16779887 1919907839      25708\n00000e\n0000000 150 145 154 154\n0000004\n0000003   l   o  \\n  \\0 001 377   w   o   r   l   d\n0000016\n0000000 000000 000000 000000 000000 000000 000000 000000 000000\n*\n0000100\n0000000 01000a6f6c6c6568 0000646c726f77ff\n0000016\n0000000   h   e   l   l   o  \\n  \\0 001 377   w   o   r   l   d\n         68  65  6c  6c  6f  0a  00  01  ff  77  6f  72  6c  64\n0000016\nod: invalid character 'q' in type string 'q'\nrc=1\n",
    );
}

/// `ls --color`: GNU's defaults (with a color `TERM` or `COLORTERM`),
/// `LS_COLORS` (suffixes, escapes, `lc`/`rc`/`ec`/`no`, `ln=target`,
/// `or`/`mi`, errors), the layouts and the clear to end of line
/// (expected from GNU ls 9.11).
#[test]
fn ls_color() {
    check(
        "umask 022; mkdir d sticky ow; chmod 1777 sticky; chmod 777 ow; touch plain exe a.tar a.TAR suid \"sp ace\"; chmod +x exe; chmod u+s suid; ln -s plain lnk; ln -s nowhere dangling; touch -h -d @1000000000 * d",
        "(export TERM=xterm; ls --color=always; ls --color -F; ls --color=always -C -w 30; ls --color=always -x -w 30; ls --color=always -m -w 20; ls --color=always -1 -w 3 -d sticky; ls --color=auto exe; ls --color=never exe; LS_COLORS=\"*.tar=01;31:*.TAR=01;32:ex=00:no=01:or=31:rs=1:lc=<:rc=>\" ls --color=always -1; LS_COLORS=\"ec=E:di=\\e[^[\\x41\\101\" ls --color=always -d d plain; LS_COLORS=\"ln=target:ex=32\" ls --color=always lnk dangling exe; LS_COLORS=\"or=31:mi=35\" ls --color=always -go lnk dangling exe; ls --color=always -go -w 40 lnk; LS_COLORS=\"xx=1\" ls --color=always -d d; LS_COLORS=\"di=1:bogus\" ls --color=always -d d; TERM=dumb ls --color=always -d d; TERM=vt220 ls --color=always -d d; TERM= COLORTERM=1 ls --color=always -d d) 2>&1",
        "a.TAR\na.tar\n\x1b[0m\x1b[01;34md\x1b[0m\n\x1b[01;36mdangling\x1b[0m\n\x1b[01;32mexe\x1b[0m\n\x1b[01;36mlnk\x1b[0m\n\x1b[34;42mow\x1b[0m\nplain\nsp ace\n\x1b[30;42msticky\x1b[0m\n\x1b[37;41msuid\x1b[0m\na.TAR\na.tar\n\x1b[0m\x1b[01;34md\x1b[0m/\n\x1b[01;36mdangling\x1b[0m@\n\x1b[01;32mexe\x1b[0m*\n\x1b[01;36mlnk\x1b[0m@\n\x1b[34;42mow\x1b[0m/\nplain\nsp ace\n\x1b[30;42msticky\x1b[0m/\n\x1b[37;41msuid\x1b[0m\na.TAR     \x1b[0m\x1b[01;32mexe\x1b[0m    sp ace\na.tar     \x1b[01;36mlnk\x1b[0m    \x1b[30;42msticky\x1b[0m\n\x1b[01;34md\x1b[0m         \x1b[34;42mow\x1b[0m     \x1b[37;41msuid\x1b[0m\n\x1b[01;36mdangling\x1b[0m  plain\na.TAR     a.tar  \x1b[0m\x1b[01;34md\x1b[0m\n\x1b[01;36mdangling\x1b[0m  \x1b[01;32mexe\x1b[0m    \x1b[01;36mlnk\x1b[0m\n\x1b[34;42mow\x1b[0m        plain  sp ace\n\x1b[30;42msticky\x1b[0m    \x1b[37;41msuid\x1b[0m\na.TAR, a.tar, \x1b[0m\x1b[01;34md\x1b[0m,\n\x1b[01;36mdangling\x1b[0m, \x1b[01;32mexe\x1b[0m, \x1b[01;36mlnk\x1b[0m,\n\x1b[34;42mow\x1b[0m, plain, sp ace,\n\x1b[30;42msticky\x1b[0m, \x1b[37;41msuid\x1b[0m\n\x1b[0m\x1b[30;42msticky\x1b[0m\x1b[K\nexe\nexe\n<1><01><><01;32>a.TAR<1>\n<01><><01;31>a.tar<1>\n<01><><01;34>d<1>\n<01><><31>dangling<1>\n<01>exe<1>\n<01><><01;36>lnk<1>\n<01><><34;42>ow<1>\n<01>plain<1>\n<01>sp ace<1>\n<01><><30;42>sticky<1>\n<01><><37;41>suid<1>\n<>E\x1b[\x1b[\x1bAAmdE\nplain\ndangling\n\x1b[0m\x1b[32mexe\x1b[0m\nlnk\nlrwxrwxrwx 1 7 Sep  9  2001 \x1b[0m\x1b[31mdangling\x1b[0m -> \x1b[35mnowhere\x1b[0m\n-rwxr-xr-x 1 0 Sep  9  2001 \x1b[01;32mexe\x1b[0m\nlrwxrwxrwx 1 5 Sep  9  2001 \x1b[01;36mlnk\x1b[0m -> plain\nlrwxrwxrwx 1 5 Sep  9  2001 \x1b[0m\x1b[01;36mlnk\x1b[0m -> plain\nls: unrecognized prefix: 'xx'\nls: unparsable value for LS_COLORS environment variable\nd\nls: unparsable value for LS_COLORS environment variable\nd\nd\n\x1b[0m\x1b[01;34md\x1b[0m\n\x1b[0m\x1b[01;34md\x1b[0m\n",
    );
}

/// `ls -t`: equal times sort by name, as GNU (`-r` reverses both).
#[test]
fn ls_time_ties() {
    check(
        "touch -d @1000000000 b a c B; touch -d @1000000000.5 z",
        "ls -t; ls -tr",
        "z\nB\na\nb\nc\nc\nb\na\nB\nz\n",
    );
}

/// `sort --debug`: the warnings, the key underlines and the last-resort
/// line (expected from GNU sort 9.11); `-g` hexadecimal, keys with `b`.
#[test]
fn sort_debug() {
    check(
        "printf 'b 2\\na 10\\n c 1x\\n\\nc -1.5e3\\nx 1K  y\\n  Feb z\\njan 3\\n\\tt\\tu 2\\n.5 a\\n0x10 inf\\n' > in.txt",
        "(sort --debug in.txt; sort --debug -k2n in.txt; sort --debug -t \"\t\" -k2,2 -k1b in.txt; sort --debug -k2h -r -s in.txt; sort --debug -n -f -u in.txt; sort --debug -k1.3b,2.2 in.txt; sort --debug -k2M -g in.txt; sort --debug -k3,2 -k2g -t . in.txt; sort -g in.txt; sort -k1.3b,2.2 in.txt; sort --debug -c in.txt; echo $?) 2>&1",
        "sort: text ordering performed using simple byte comparison\n\n^ no match for key\n>t>u 2\n______\n  Feb z\n_______\n c 1x\n_____\n.5 a\n____\n0x10 inf\n________\na 10\n____\nb 2\n___\nc -1.5e3\n________\njan 3\n_____\nx 1K  y\n_______\nsort: text ordering performed using simple byte comparison\nsort: key 1 is numeric and spans multiple fields\nsort: numbers use '.' as a decimal point in this locale\nc -1.5e3\n  ____\n________\n\n^ no match for key\n^ no match for key\n>t>u 2\n   ^ no match for key\n______\n  Feb z\n      ^ no match for key\n_______\n.5 a\n   ^ no match for key\n____\n0x10 inf\n     ^ no match for key\n________\n c 1x\n   _\n_____\nx 1K  y\n  _\n_______\nb 2\n  _\n___\njan 3\n    _\n_____\na 10\n  __\n____\nsort: text ordering performed using simple byte comparison\n\n^ no match for key\n^ no match for key\n^ no match for key\n.5 a\n    ^ no match for key\n____\n____\n0x10 inf\n        ^ no match for key\n________\n________\n  Feb z\n       ^ no match for key\n  _____\n_______\na 10\n    ^ no match for key\n____\n____\nb 2\n   ^ no match for key\n___\n___\nc -1.5e3\n        ^ no match for key\n________\n________\n c 1x\n     ^ no match for key\n ____\n_____\njan 3\n     ^ no match for key\n_____\n_____\nx 1K  y\n       ^ no match for key\n_______\n_______\n>t>u 2\n _\n _____\n______\nsort: text ordering performed using simple byte comparison\nsort: key 1 is numeric and spans multiple fields\nsort: numbers use '.' as a decimal point in this locale\nsort: option '-r' is ignored\nc -1.5e3\n  ____\n\n^ no match for key\n  Feb z\n      ^ no match for key\n>t>u 2\n   ^ no match for key\n.5 a\n   ^ no match for key\n0x10 inf\n     ^ no match for key\n c 1x\n   _\nb 2\n  _\njan 3\n    _\na 10\n  __\nx 1K  y\n  __\nsort: text ordering performed using simple byte comparison\nsort: numbers use '.' as a decimal point in this locale\nb 2\n^ no match for key\n.5 a\n__\nsort: text ordering performed using simple byte comparison\nsort: leading blanks are significant in key 1; consider also specifying 'b'\n\n^ no match for key\n^ no match for key\n.5 a\n  __\n____\nc -1.5e3\n  _\n________\n c 1x\n   _\n_____\na 10\n  _\n____\nx 1K  y\n  _\n_______\n0x10 inf\n  ____\n________\nb 2\n  _\n___\n  Feb z\n    ___\n_______\njan 3\n  ___\n_____\n>t>u 2\n   _\n______\nsort: text ordering performed using simple byte comparison\nsort: option '-g' is ignored\n\n^ no match for key\n^ no match for key\n>t>u 2\n   ^ no match for key\n______\n  Feb z\n      ^ no match for key\n_______\n c 1x\n   ^ no match for key\n_____\n.5 a\n   ^ no match for key\n____\n0x10 inf\n     ^ no match for key\n________\na 10\n  ^ no match for key\n____\nb 2\n  ^ no match for key\n___\nc -1.5e3\n  ^ no match for key\n________\njan 3\n    ^ no match for key\n_____\nx 1K  y\n  ^ no match for key\n_______\nsort: text ordering performed using simple byte comparison\nsort: key 1 has zero width and will be ignored\nsort: key 2 is numeric and spans multiple fields\nsort: field separator '.' is treated as a decimal point in numbers\n\n^ no match for key\n^ no match for key\n^ no match for key\n>t>u 2\n      ^ no match for key\n      ^ no match for key\n______\n  Feb z\n       ^ no match for key\n       ^ no match for key\n_______\n c 1x\n     ^ no match for key\n     ^ no match for key\n_____\n0x10 inf\n        ^ no match for key\n        ^ no match for key\n________\na 10\n    ^ no match for key\n    ^ no match for key\n____\nb 2\n   ^ no match for key\n   ^ no match for key\n___\njan 3\n     ^ no match for key\n     ^ no match for key\n_____\nx 1K  y\n       ^ no match for key\n       ^ no match for key\n_______\n.5 a\n    ^ no match for key\n _\n____\nc -1.5e3\n        ^ no match for key\n     ___\n________\n\n\tt\tu 2\n  Feb z\n c 1x\na 10\nb 2\nc -1.5e3\njan 3\nx 1K  y\n.5 a\n0x10 inf\n\n.5 a\nc -1.5e3\n c 1x\na 10\nx 1K  y\n0x10 inf\nb 2\n  Feb z\njan 3\n\tt\tu 2\nsort: options '-c --debug' are incompatible\n2\n",
    );
}

/// `grep -P`: Perl classes, lazy and possessive quantifiers, lookaround,
/// `\K`, named groups, atomic groups, `-w`/`-x`, errors (from GNU grep).
#[test]
fn grep_perl() {
    check(
        "printf 'foo123 bar\\nabc_def 42\\nprice: $15.99 or $7\\n<a href=\"x.html\">link</a> <b>bold</b>\\nfoobar foobaz\\nkey=value; other=thing\\n2024-01-15T10:30:00\\ncatcat dogdog\\n  indented\\tTab\\nAAA aaa\\n' > g.txt",
        "(grep -oP '\\d+' g.txt; grep -oP '<.+?>' g.txt; grep -oP 'foo(?=bar)' g.txt; grep -oP 'foo(?!bar)\\w+' g.txt; grep -oP '(?<=\\$)\\d+(\\.\\d+)?' g.txt; grep -oP '(?<!\\$)\\b\\d+' g.txt; grep -oP 'key=\\K\\w+' g.txt; grep -oP '(?<w>\\w+)\\k<w>' g.txt; grep -oP '(?:foo|bar)+' g.txt; grep -oP 'a*+a' g.txt; grep -oP '\\d{2,}?' g.txt; grep -oP '(?i)aaa' g.txt; grep -wP 'foo\\w+' g.txt; grep -xP 'AAA \\w+' g.txt; grep -oP '\\Q$15.\\E\\d+' g.txt; grep -oP '(?>foo|foob)ar' g.txt; grep -cP '^\\s+' g.txt; grep -P '(' g.txt; grep -P '\\' g.txt; grep -P '*a' g.txt; echo rc=$?) 2>&1",
        "123\n42\n15\n99\n7\n2024\n01\n15\n10\n30\n00\n<a href=\"x.html\">\n</a>\n<b>\n</b>\nfoo\nfoo123\nfoobaz\n15.99\n7\n42\n99\n2024\n01\n15\n30\n00\nvalue\noo\n99\noo\noo\n00\ncatcat\ndogdog\nAA\naa\nfoo\nbar\nfoobar\nfoo\n12\n42\n15\n99\n20\n24\n01\n15\n10\n30\n00\nAAA\naaa\nfoo123 bar\nfoobar foobaz\nAAA aaa\n$15.99\n1\ngrep: missing closing parenthesis\ngrep: \\ at end of pattern\ngrep: quantifier does not follow a repeatable item\nrc=2\n",
    );
}

/// `cmp`, `comm`, `paste`, `tac`, `printenv`, `tty`, `nproc` (expected
/// from GNU diffutils 3.12 and coreutils 9.11).
#[test]
fn small_text_tools() {
    check(
        "printf 'abc\\ndef\\n' > c1; printf 'abc\\ndXf\\n' > c2; printf 'abc\\n' > c3; printf 'abc' > c5; : > e; printf 'a\\200' > h1; printf 'a\\001' > h2; printf 'a\\nb\\n' > p1; printf '1\\n2\\n3\\n' > p2; printf 'a\\nb\\nc\\n' > s1; printf 'b\\nc\\nd\\n' > s2; printf 'b\\na\\n' > u1; echo hi > a; mkdir d",
        "umask 022; (cmp c1 c2; cmp c1 c3; cmp c5 c1; cmp c1 c1; echo $?; cmp -s c1 c2; echo $?; cmp -l c1 c2; cmp -b c1 c2; cmp -lb h1 h2; cmp nonex c1; echo $?; cmp c1 - < c2; cmp -i 1:2 c1 c2; cmp -n 4 c1 c2; echo $?; cmp; cmp -l c1 c3; cmp e c1; cmp c1 c2 x; cmp --bytes=3K c1 c2; comm s1 s2; comm -12 s1 s2; comm -3 --output-delimiter=: s1 s2; comm u1 s1; echo $?; comm --check-order u1 s1; echo $?; comm --total s1 s2; paste p1 p2; paste -d, p1 p2; paste -s p1 p2; paste -sd: p2; paste - - < p2; paste -d '' p1 p2; printf '1\\n2\\n3' | tac; echo; printf 'a:b:c:' | tac -s :; echo; printf 'a:b:c' | tac -b -s :; echo; tac p2 p1; env -i A=1 B=2 printenv; printenv A; echo $?; tty; echo $?; tty -s; echo $?; OMP_NUM_THREADS=3 OMP_THREAD_LIMIT=2 nproc; nproc x) 2>&1",
        "c1 c2 differ: char 6, line 2\ncmp: EOF on 'c3' after byte 4, line 1\ncmp: EOF on 'c5' after byte 3, in line 1\n0\n1\n6 145 130\nc1 c2 differ: byte 6, line 2 is 145 e 130 X\n2 200 M-^@   1 ^A\ncmp: nonex: No such file or directory\n2\nc1 - differ: char 6, line 2\nc1 c2 differ: char 1, line 1\n0\ncmp: missing operand after 'cmp'\ncmp: Try 'cmp --help' for more information.\ncmp: EOF on 'c3' after byte 4\ncmp: EOF on 'e' which is empty\ncmp: invalid --ignore-initial value 'x'\ncmp: Try 'cmp --help' for more information.\nc1 c2 differ: char 6, line 2\na\n\t\tb\n\t\tc\n\td\nb\nc\na\n:d\n\ta\n\t\tb\ncomm: file 1 is not in sorted order\na\n\tc\ncomm: input is not in sorted order\n1\n\ta\n\t\tb\ncomm: file 1 is not in sorted order\n1\na\n\t\tb\n\t\tc\n\td\n1\t1\t2\ttotal\na\t1\nb\t2\n\t3\na,1\nb,2\n,3\na\tb\n1\t2\t3\n1:2:3\n1\t2\n3\t\na1\nb2\n3\n32\n1\n\nc:b:a:\n:c:ba\n3\n2\n1\nb\na\nA=1\nB=2\n1\nnot a tty\n1\n1\n2\nnproc: extra operand 'x'\nTry 'nproc --help' for more information.\n",
    );
}

/// `install` and `mkfifo` (expected from GNU coreutils 9.11).
#[test]
fn install_mkfifo() {
    check(
        "printf 'abc\\ndef\\n' > c1; printf 'abc\\ndXf\\n' > c2; printf 'abc\\n' > c3; printf 'abc' > c5; : > e; printf 'a\\200' > h1; printf 'a\\001' > h2; printf 'a\\nb\\n' > p1; printf '1\\n2\\n3\\n' > p2; printf 'a\\nb\\nc\\n' > s1; printf 'b\\nc\\nd\\n' > s2; printf 'b\\na\\n' > u1; echo hi > a; mkdir d",
        "umask 022; (install; install a; install nonex x; install d x; install a b c; install -v a b; install -v -D a p/q/r; install -vd x/y z; install -m 644 a m1; install -m u+x a m2; install -m bad a m3; install -d -m 700 dd; install -t d a -v; install -T a d; install -C -v a b; install -g nosuchgroup a g1; mkfifo f; mkfifo f; mkfifo -m 600 f2; ls -l b m1 m2 f f2 | cut -c1-10; ls -ld dd x x/y p p/q | cut -c1-10) 2>&1",
        "install: missing file operand\nTry 'install --help' for more information.\ninstall: missing destination file operand after 'a'\nTry 'install --help' for more information.\ninstall: cannot stat 'nonex': No such file or directory\ninstall: omitting directory 'd'\ninstall: target 'c': No such file or directory\n'a' -> 'b'\ninstall: creating directory 'p'\ninstall: creating directory 'p/q'\n'a' -> 'p/q/r'\ninstall: creating directory 'x'\ninstall: creating directory 'x/y'\ninstall: creating directory 'z'\ninstall: invalid mode 'bad'\n'a' -> 'd/a'\ninstall: cannot overwrite directory 'd' with non-directory 'a'\ninstall: invalid group 'nosuchgroup'\nmkfifo: cannot create fifo 'f': File exists\n-rwxr-xr-x\nprw-r--r--\nprw-------\n-rw-r--r--\n---x------\ndrwx------\ndrwxr-xr-x\ndrwxr-xr-x\ndrwxr-xr-x\ndrwxr-xr-x\n",
    );
}
