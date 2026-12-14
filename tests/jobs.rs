//! Jobs, signals and traps: scripts run with `azsh -c`, and job control
//! driven through a pseudo-terminal (skipped when none can be opened).

use std::process::{Command, Stdio};

fn run(script: &str) -> (String, String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .args(["--system-path", "-c", script])
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .expect("start azsh");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

fn out(script: &str) -> String {
    run(script).0
}

#[test]
fn trap_listing() {
    assert_eq!(
        out(r#"trap "echo hi" INT TERM; trap "" QUIT; trap -p; trap -p INT"#),
        "trap -- 'echo hi' SIGINT\ntrap -- '' SIGQUIT\ntrap -- 'echo hi' SIGTERM\n\
         trap -- 'echo hi' SIGINT\n"
    );
    assert_eq!(out("trap 'echo x' 1 sigint; trap 1 2; trap"), "");
    assert_eq!(out("trap 'a' EXIT; trap - EXIT; trap"), "");
    let (_, err, st) = run("trap x BAR");
    assert_eq!(st, 1);
    assert!(err.contains("BAR: invalid signal specification"), "{err}");
    let table = out("trap -l");
    assert!(table.starts_with(" 1) SIGHUP\t 2) SIGINT\t"), "{table}");
    assert!(table.contains("34) SIGRTMIN\t35) SIGRTMIN+1"), "{table}");
    assert!(table.ends_with("64) SIGRTMAX\t\n"), "{table}");
    // A subshell shows the traps of its parent until it sets one.
    assert_eq!(
        out("trap 'echo a' USR1; x=$(trap); echo \"$x\""),
        "trap -- 'echo a' SIGUSR1\n"
    );
}

#[test]
fn signal_traps_run_between_commands() {
    assert_eq!(
        out("trap 'echo got $?' USR1; false; kill -USR1 $$; echo after $?"),
        "got 0\nafter 0\n"
    );
    // A trapped signal interrupts `wait`, which returns 128 + signal.
    assert_eq!(
        out("trap 'echo T' USR2; sleep 3 & (sleep 0.2; kill -USR2 $$) & wait %1; echo $?; kill %1"),
        "T\n140\n"
    );
    // Ignored signals stay ignored in subshells; trapped ones are reset.
    assert_eq!(out("trap '' USR1; (kill -USR1 $$; echo alive)"), "alive\n");
    let (o, _, st) =
        run("trap 'echo no' TERM; sh -c 'kill -TERM $PPID; sleep 1'; (kill -TERM $$); echo after");
    assert_eq!((o.as_str(), st), ("no\nno\nafter\n", 0));
    // An untrapped signal ends the shell, with 128 + n.
    let (o, _, st) = run("kill -TERM $$; echo no");
    assert_eq!((o.as_str(), st), ("", -1));
}

#[test]
fn trap_signal_binding_is_nested_and_restored() {
    assert_eq!(
        out(r#"trap 'echo inner:$BASH_TRAPSIG' USR2
trap 'echo $(kill -l "$BASH_TRAPSIG"); kill -USR2 $$; echo outer:$BASH_TRAPSIG' USR1
kill -USR1 $$
echo ${BASH_TRAPSIG-unset}
BASH_TRAPSIG=original
trap 'echo error:$BASH_TRAPSIG' ERR
false
echo "$BASH_TRAPSIG"
trap 'echo exit:$BASH_TRAPSIG' EXIT"#),
        "USR1\ninner:12\nouter:10\nunset\nerror:66\noriginal\nexit:0\n"
    );
}

#[test]
fn functions_called_by_traps_return_their_own_status() {
    assert_eq!(
        out(r#"handler() { false; return; }
invoke() { kill -USR1 $$; echo unreachable; }
trap 'handler; echo handler:$?; return' USR1
invoke
echo invoke:$?
trap 'handler || echo failed' EXIT"#),
        "handler:1\ninvoke:0\nfailed\n"
    );
}

#[test]
fn function_trace_attribute_inherits_debug_and_return() {
    assert_eq!(
        out(r#"f() { echo body; }
declare -ft f
trap 'echo return:$BASH_TRAPSIG' RETURN
trap 'echo debug:$BASH_TRAPSIG' DEBUG
f
trap - DEBUG"#),
        "debug:65\ndebug:65\ndebug:65\nbody\ndebug:65\nreturn:67\ndebug:65\n"
    );
    let (_, err, _) = run("trap 'echo caught' ERR; set -x; false");
    assert!(err.contains("+ false\n++ echo caught\n"), "{err}");
}

#[test]
fn exit_trap() {
    assert_eq!(out("trap 'echo e $?' EXIT; f() { exit 4; }; f"), "e 4\n");
    assert_eq!(
        out("trap 'echo e' EXIT; (trap 'echo sub' EXIT; true); echo x"),
        "sub\nx\ne\n"
    );
    let (o, _, st) = run("trap 'echo bye' EXIT; kill -TERM $$");
    assert_eq!((o.as_str(), st), ("bye\n", -1));
}

#[test]
fn err_debug_return_traps() {
    assert_eq!(
        out(
            "trap 'echo ERR $?' ERR; false; true; ! false; false || true; if false; then :; fi; echo end"
        ),
        "ERR 1\nend\n"
    );
    assert_eq!(
        out("trap 'echo ERR' ERR; f() { false; echo in; }; f; set -E; f"),
        "in\nERR\nin\n"
    );
    assert_eq!(
        out("trap 'echo D $BASH_COMMAND' DEBUG; echo a; trap - DEBUG; echo b"),
        "D echo a\na\nD trap - DEBUG\nb\n"
    );
    assert_eq!(
        out("g() { trap 'echo RET $?' RETURN; return 3; }; g; echo g=$?"),
        // `$?` is that of the last command before `return`, as in bash.
        "RET 0\ng=3\n"
    );
    // set -e: the ERR trap runs before the shell exits.
    let (o, _, st) = run("set -e; trap 'echo err' ERR; false; echo no");
    assert_eq!((o.as_str(), st), ("err\n", 1));
}

#[test]
fn pipestatus() {
    assert_eq!(out("false | true | (exit 4); echo $PIPESTATUS $?"), "1 4\n");
    assert_eq!(
        out("{ false | true; }; echo $PIPESTATUS; x=$(false); echo $PIPESTATUS"),
        "1\n1\n"
    );
    assert_eq!(
        out("true | false; echo $?; set -o pipefail; false | true; echo $?"),
        "1\n1\n"
    );
}

#[test]
fn jobs_listing() {
    assert_eq!(
        out("sleep 1 & sleep 2 & jobs; kill %1 %2"),
        "[1]-  Running                    sleep 1 &\n[2]+  Running                    sleep 2 &\n"
    );
    assert_eq!(
        out("true & false & (exit 3) & sleep 5 & kill %4; sleep 0.3; jobs; echo -; jobs"),
        "[1]   Done                       true\n[2]   Exit 1                     false\n\
         [3]-  Exit 3                     ( exit 3 )\n[4]+  Terminated                 sleep 5\n-\n"
    );
    let o = out("sleep 1 | cat & jobs -l; kill %1");
    let lines: Vec<&str> = o.lines().collect();
    assert_eq!(lines.len(), 2, "{o}");
    assert!(
        lines[0].starts_with("[1]+ ") && lines[0].ends_with(" Running                    sleep 1"),
        "{o}"
    );
    assert!(
        lines[1].starts_with("     ") && lines[1].ends_with("                          | cat &"),
        "{o}"
    );
    let (o, e, st) = run("sleep 1 & jobs %sl; jobs %xx; echo $?; disown %1; jobs; kill $!");
    assert_eq!(o, "[1]+  Running                    sleep 1 &\n1\n");
    assert!(e.contains("jobs: %xx: no such job"), "{e}");
    assert_eq!(st, 0);
    let (_, e, st) = run("fg");
    assert!(e.contains("fg: no job control"), "{e}");
    assert_eq!(st, 1);
}

#[test]
fn job_shorthand_resumes_the_existing_job() {
    let (o, e, st) = run(r#"set -m
sleep 0.2 & pid=$!
%1 & echo "bg=$?"
[[ $pid = "$!" ]] && echo same
spec=%1
"$spec"
echo "fg=$?"
jobs
%1 & echo "missing=$?""#);
    assert_eq!(
        (o.as_str(), st),
        ("bg=0\nsame\nsleep 0.2\nfg=0\nmissing=1\n", 0)
    );
    assert!(e.contains("bg: job 1 already in background"), "{e}");
    assert!(e.contains("bg: %1: no such job"), "{e}");
}

#[test]
fn job_control_requires_an_owned_process_group() {
    let (o, e, _) = run(r#"set +m
sleep 0.2 & pid=$!
set -m
fg %1; echo $?
bg %1; echo $?
[[ $(jobs -p) = "$pid" ]] && echo preserved
wait
sleep 0.2 & pid=$!
[[ $(fg %1; bg %1; jobs -p) = "$pid" ]] && echo visible
wait"#);
    assert_eq!(o, "1\n1\npreserved\nvisible\n");
    for who in ["fg", "bg"] {
        assert!(
            e.contains(&format!("{who}: job 1 started without job control")),
            "{e}"
        );
        assert!(e.contains(&format!("{who}: no current jobs")), "{e}");
    }
}

#[test]
fn job_spec_options_and_prefix_warnings() {
    let (o, e, _) = run(r#"set -m
sleep 0.2 & pid=$!
fg -s %1; echo $?
bg -s %1; echo $?
disown -h "$pid"
disown -h bogus
fg -- 1"#);
    assert_eq!(o, "2\n2\nsleep 0.2\n");
    assert!(
        e.contains("fg: -s: invalid option\nfg: usage: fg [job_spec]\n"),
        "{e}"
    );
    assert!(
        e.contains("bg: -s: invalid option\nbg: usage: bg [job_spec ...]\n"),
        "{e}"
    );
    assert_eq!(
        e.matches("job specification requires leading").count(),
        2,
        "{e}"
    );
    assert!(e.contains("disown: warning: bogus:"), "{e}");
    assert!(e.contains("fg: warning: 1:"), "{e}");
}

#[test]
fn wait_statuses() {
    assert_eq!(
        out(
            "sleep 0.3 & (sleep 0.1; exit 7) & p=$!; wait -n; echo $?; wait -n -p w; echo $?; wait $p; echo $?"
        ),
        "7\n0\n7\n"
    );
    assert_eq!(out("sleep 3 & kill %1; wait %1; echo $?"), "143\n");
    let (o, e, _) = run("wait 99999; echo $?; wait %3; echo $?");
    assert_eq!(o, "127\n127\n");
    assert!(e.contains("pid 99999 is not a child of this shell"), "{e}");
    assert!(e.contains("wait: %3: no such job"), "{e}");
    assert_eq!(out("(exit 5) & (exit 6) & wait; echo $?"), "0\n");
}

#[test]
fn kill_builtin() {
    assert_eq!(out("kill -l 9 SIGKILL 137 term"), "KILL\n9\nKILL\n15\n");
    assert!(out("kill -l").starts_with(" 1) SIGHUP\t"));
    assert_eq!(
        out("kill -0 $$; echo $?; kill -n 0 $$; echo $?; kill -s 0 $$; echo $?"),
        "0\n0\n0\n"
    );
    let (o, e, _) =
        run("kill -0 999999; echo $?; kill abc; echo $?; kill -s FOO $$; echo $?; kill; echo $?");
    assert_eq!(o, "1\n1\n1\n2\n");
    assert!(e.contains("kill: (999999) - No such process"), "{e}");
    assert!(
        e.contains("kill: `abc': not a pid or valid job spec"),
        "{e}"
    );
    assert!(e.contains("FOO: invalid signal specification"), "{e}");
    assert_eq!(out("sleep 5 & kill -s KILL %1; wait %1; echo $?"), "137\n");
}

#[test]
fn ulimit_and_times() {
    let n = out("ulimit -n");
    assert!(n.trim().parse::<u64>().is_ok() || n == "unlimited\n", "{n}");
    assert_eq!(out("ulimit -Sn 64; ulimit -n"), "64\n");
    assert_eq!(
        // A hard limit under the soft one fails (EINVAL), as in bash.
        out("ulimit -Sn 50; ulimit -Hn 100; ulimit -Hn; ulimit -n 200; echo $?")
            .lines()
            .next(),
        Some("100")
    );
    let all = out("ulimit -a");
    assert!(
        all.contains("open files                          (-n) "),
        "{all}"
    );
    assert!(
        all.contains("core file size              (blocks, -c) "),
        "{all}"
    );
    assert_eq!(all.lines().count(), 17, "{all}");
    let (_, e, st) = run("ulimit -n abc");
    assert_eq!(st, 1);
    assert!(e.contains("ulimit: abc: invalid number"), "{e}");
    let t = out("times");
    let shape: String = t
        .chars()
        .map(|c| if c.is_ascii_digit() { 'N' } else { c })
        .collect();
    assert!(
        shape
            .lines()
            .all(|l| l.starts_with("Nm") && l.contains("s Nm") && l.ends_with('s')),
        "{t}"
    );
}

#[test]
fn exec_options() {
    assert_eq!(out("exec -a foo sh -c 'echo $0'"), "foo\n");
    assert_eq!(
        out("X=1; export X; exec -c sh -c 'echo ${X-unset}'"),
        "unset\n"
    );
    assert_eq!(out("exec -l sh -c 'echo $0'"), "-sh\n");
    assert_eq!(out("exec 3>&1; echo kept >&3"), "kept\n");
}

#[test]
fn background_pid() {
    assert_eq!(
        out("sleep 0.1 & p=$!; wait $p; echo $? ${p:+set}"),
        "0 set\n"
    );
}

/// Runs `script` with `$0` and the arguments `args`.
fn run_args(script: &str, args: &[&str]) -> (String, String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .args(["--system-path", "-c", script, "sh"])
        .args(args)
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .expect("start azsh");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

// Expected outputs below come from bash 5.3.

#[test]
fn debug_trap_before_each_command() {
    assert_eq!(
        out(
            r#"trap 'echo "D[$BASH_COMMAND]"' DEBUG; for i in 1 2; do echo $i; done; case x in x) echo c;; esac; [[ a == a ]]; (( 1 + 2 )); for ((i=0;i<1;i++)); do :; done; f() { echo inf; }; f a b; x=3; { echo br; }; ( echo sub ); echo a | cat; true && false || echo or"#
        ),
        "D[for i in 1 2]\nD[echo $i]\n1\nD[for i in 1 2]\nD[echo $i]\n2\nD[case x in ]\nD[echo c]\nc\n\
         D[[[ a == a ]]]\nD[(( 1 + 2 ))]\nD[((i=0))]\nD[((i<1))]\nD[:]\nD[((i++))]\nD[((i<1))]\n\
         D[f a b]\ninf\nD[x=3]\nD[echo br]\nbr\nsub\nD[echo a]\nD[cat]\na\nD[true]\nD[false]\n\
         D[echo or]\nor\n"
    );
    // set -T: functions, subshells and command substitutions inherit it;
    // it runs again as a function starts.
    assert_eq!(
        out(
            r#"set -T; trap 'echo "D[$BASH_COMMAND]"' DEBUG; f() { echo inf; }; f a b; ( echo sub ); x=$(echo cs); echo "$x""#
        ),
        "D[f a b]\nD[f a b]\nD[echo inf]\ninf\nD[echo sub]\nsub\nD[x=$(echo cs)]\nD[echo \"$x\"]\n\
         D[echo cs]\ncs\n"
    );
    // `trap - DEBUG` in a function: only there without set -T.
    assert_eq!(
        out(r#"f() { trap - DEBUG; echo inf; }; trap "echo D" DEBUG; f; echo after"#),
        "D\ninf\nD\nafter\n"
    );
    assert_eq!(
        out(r#"set -T; f() { trap - DEBUG; echo inf; }; trap "echo D" DEBUG; f; echo after"#),
        "D\nD\nD\ninf\nafter\n"
    );
    // The DEBUG and ERR traps run inside other traps, with $BASH_COMMAND
    // the command the trap interrupted.
    assert_eq!(
        out(
            r#"trap 'echo "D[$BASH_COMMAND]"' DEBUG; trap "echo usr; false; echo after" USR1; trap 'echo ERR $BASH_COMMAND' ERR; kill -USR1 $$; echo end"#
        ),
        "D[trap \"echo usr; false; echo after\" USR1]\nD[trap 'echo ERR $BASH_COMMAND' ERR]\n\
         D[kill -USR1 $$]\nD[kill -USR1 $$]\nusr\nD[kill -USR1 $$]\nD[kill -USR1 $$]\n\
         ERR kill -USR1 $$\nD[kill -USR1 $$]\nafter\nD[echo end]\nend\n"
    );
    // $BASH_COMMAND outside traps: the command running.
    assert_eq!(
        out(
            "false; echo $BASH_COMMAND; f() { echo $BASH_COMMAND; }; f; trap 'echo $BASH_COMMAND' EXIT; echo last"
        ),
        "echo $BASH_COMMAND\necho $BASH_COMMAND\nlast\necho last\n"
    );
    // The DEBUG and ERR traps see the command's line.
    assert_eq!(out("trap 'echo D $LINENO' DEBUG\n\necho a"), "D 3\na\n");
    // ...for compound commands too, and a function's definition line as
    // it starts (set -T) and returns.
    let (o, _, _) = run(
        "trap 'echo \"D $LINENO\"' DEBUG\nfor i in 1; do\n :\ndone\ncase a in\n a) ;;\nesac\n\
         [[ a ]]\n(( 1 ))\nselect x in a; do break; done <<< 1 2>/dev/null\n",
    );
    assert_eq!(o, "D 2\nD 3\nD 5\nD 8\nD 9\nD 10\nD 10\n");
    assert_eq!(
        out("set -T\ntrap 'echo \"R $LINENO\"' RETURN\nf() {\n :\n}\n\nf\n"),
        "R 3\n"
    );
}

#[test]
fn declare_f_extdebug_and_subshell_level() {
    let (o, _, _) = run_args(
        "shopt -s extdebug; f() { :; }\ng() { :; }; declare -F f g; declare -F",
        &[],
    );
    assert_eq!(o, "f 1 sh\ng 2 sh\ndeclare -f f\ndeclare -f g\n");
    assert_eq!(
        out(
            "echo $BASH_SUBSHELL; (echo $BASH_SUBSHELL; (echo $BASH_SUBSHELL)); echo $(echo $BASH_SUBSHELL); \
             echo x | { read; echo $BASH_SUBSHELL; }; f() { echo $BASH_SUBSHELL; }; f | cat; \
             echo $BASH_SUBSHELL | cat; { echo $BASH_SUBSHELL; } & wait"
        ),
        "0\n1\n2\n1\n1\n1\n0\n1\n"
    );
}

#[test]
fn err_trap_and_errexit_placement() {
    let (o, _, st) = run(
        r#"trap 'echo "ERR[$BASH_COMMAND] $?"' ERR; { false; }; ( false ); false && true; true && false; ! false; if false; then :; fi; while false; do :; done; f() { false; }; f; f || true; g() { return 3; }; g; [[ a == b ]]; (( 0 )); false | true; true | false; for i in 1; do false; done; case a in a) false;; esac"#,
    );
    assert_eq!(
        o,
        "ERR[false] 1\nERR[( false )] 1\nERR[false] 1\nERR[false] 1\nERR[return 3] 3\n\
         ERR[[[ a == b ]]] 1\nERR[(( 0 ))] 1\nERR[false] 1\nERR[false] 1\nERR[false] 1\n"
    );
    assert_eq!(st, 1);
    // set -E: subshells, command substitutions and functions.
    let (o, e, _) = run(
        "set -E; trap 'echo ERR >&2' ERR; x=$(false; echo hi); echo $x; ( false; echo sub ); f() { false; }; f",
    );
    assert_eq!(
        (o.as_str(), e.as_str()),
        ("hi\nsub\n", "ERR\nERR\nERR\nERR\n")
    );
    // A compound command that fails because of an ignored failure does
    // not end a set -e shell.
    assert_eq!(
        out("set -e; { false && true; }; if true; then false && true; fi; echo survived"),
        "survived\n"
    );
}

#[test]
fn exit_and_return_in_traps() {
    // Without a number, exit in a trap uses $? from before the trap (but
    // in DEBUG).
    for (script, code) in [
        ("trap 'false; exit' EXIT; (exit 3)", 3),
        (
            "trap 'false; exit' USR1; (exit 3); kill -USR1 $$; echo no",
            0,
        ),
        ("trap 'false; exit' ERR; (exit 3); echo no", 3),
        ("trap 'false; exit' DEBUG; (exit 3); echo no", 1),
        (
            "trap 'false; exit' USR1; sleep 1 & (sleep 0.1; kill -USR1 $$) & (exit 3); wait %1",
            138,
        ),
    ] {
        let (o, _, st) = run(script);
        assert_eq!((o.as_str(), st), ("", code), "{script}");
    }
    // return in a trap returns from the function it interrupted.
    assert_eq!(
        out(
            r#"trap "(exit 9); return" USR1; f() { kill -USR1 $$; echo after $?; }; f; echo st $?"#
        ),
        "st 0\n"
    );
    assert_eq!(
        out(
            r#"trap "echo T; return" ERR; f() { false; echo in; }; set -E; f 2>/dev/null; echo st $?"#
        ),
        "T\nT\nst 1\n"
    );
}

#[test]
fn extdebug() {
    assert_eq!(
        out(
            r#"shopt -s extdebug; trap '[[ $BASH_COMMAND != "echo skip"* ]]' DEBUG; echo a; echo skip me; echo b; for i in 1 2; do echo i$i; done"#
        ),
        "a\nb\ni1\ni2\n"
    );
    assert_eq!(
        out(
            r#"shopt -s extdebug; f() { echo in f; }; trap '[[ $BASH_COMMAND != f ]] || return 2' DEBUG 2>/dev/null; g() { f; echo after; }; g; echo st=$?"#
        ),
        "st=2\n"
    );
    let (o, _, _) = run_args(
        r#"f() { echo "${BASH_ARGV[*]} | ${BASH_ARGC[*]}"; g x y; }; g() { echo "${BASH_ARGV[*]} | ${BASH_ARGC[*]}"; }; f 1 2 3; shopt -s extdebug; f 1 2 3; echo "top ${BASH_ARGV[*]} | ${BASH_ARGC[*]}"; set -o | grep -E "^(errtrace|functrace)""#,
        &["a", "b"],
    );
    assert_eq!(
        o,
        " | \n | \n3 2 1 b a | 3 2\ny x 3 2 1 b a | 2 3 2\ntop b a | 2\nerrtrace       \ton\n\
         functrace      \ton\n"
    );
}

#[test]
fn kill_parsing() {
    let (o, e, st) = run("kill -l 0 32 160 129 DEBUG; kill -l 128; kill -l RTMIN+30 rtmax-0 IOT");
    assert_eq!(o, "EXIT\nHUP\n65\n64\n");
    assert!(e.contains("kill: 128: invalid signal specification"), "{e}");
    assert!(
        e.contains("kill: rtmax-0: invalid signal specification"),
        "{e}"
    );
    assert!(e.contains("kill: IOT: invalid signal specification"), "{e}");
    assert_eq!(st, 1);
    // Only the first -SIG is a signal; the next is a process group.
    let (_, e, st) = run("kill -HUP -INT $$");
    assert!(
        e.contains("kill: `-INT': not a pid or valid job spec"),
        "{e}"
    );
    // Killed by SIGHUP.
    assert_eq!(st, -1);
    let (_, e, st) = run("kill -9");
    assert!(e.starts_with("kill: usage: kill [-s sigspec"), "{e}");
    assert_eq!(st, 2);
    let (_, e, st) = run("kill -s");
    assert!(e.contains("kill: -s: option requires an argument"), "{e}");
    assert_eq!(st, 1);
    let (_, _, st) = run("kill -sINT $$");
    assert_eq!(st, -1);
    assert_eq!(out("trap 'echo x' 32; trap -p"), "trap -- 'echo x' 32\n");
}

#[test]
fn jobs_options() {
    let (o, e, _) = run("sleep 1 & jobs -x echo %1 %+ x %3; jobs 1; jobs xx; kill %1");
    let pid: Vec<&str> = o.lines().next().unwrap_or("").split(' ').collect();
    assert_eq!(pid.len(), 4, "{o}");
    assert!(pid[0] == pid[1] && pid[0].parse::<u32>().is_ok() && pid[2] == "x" && pid[3] == "%3");
    assert!(
        o.ends_with("[1]+  Running                    sleep 1 &\n"),
        "{o}"
    );
    assert!(
        e.contains("jobs: warning: 1: job specification requires leading `%'"),
        "{e}"
    );
    assert!(e.contains("jobs: xx: no such job"), "{e}");
    let (_, e, st) = run("jobs -lx echo hi");
    assert!(
        e.contains("jobs: no other options allowed with `-x'"),
        "{e}"
    );
    assert_eq!(st, 1);
    assert_eq!(out("jobs -x -l echo hi; jobs -x false; echo $?"), "hi\n1\n");
    // jobs -p does not forget a job that ended; jobs does.
    let o = out("sleep 0.1 & sleep 0.3; jobs -p >/dev/null; jobs; jobs");
    assert_eq!(o, "[1]+  Done                       sleep 0.1\n");
}

#[test]
fn wait_operands() {
    let (o, e, _) = run("wait abc; echo $?; wait -n abc; echo $?; wait -n 99999; echo $?");
    assert_eq!(o, "1\n127\n127\n");
    assert!(
        e.contains("wait: `abc': not a pid or valid job spec"),
        "{e}"
    );
    assert!(
        e.contains("wait: warning: abc: job specification requires leading `%'"),
        "{e}"
    );
    assert!(
        e.contains("wait: `99999': not a pid or valid job spec"),
        "{e}"
    );
    assert_eq!(
        out("sleep 0.2 & p=$!; wait $p; wait -n $p; echo $?"),
        "127\n"
    );
    assert_eq!(
        out("sleep 1 & sleep 0.1 & wait -n %1 %2 %1; echo $?; jobs; kill %1"),
        "0\n[1]+  Running                    sleep 1 &\n"
    );
    // wait without operands: interrupted by a trapped signal.
    assert_eq!(
        out("trap 'echo T' USR1; sleep 2 & (sleep 0.2; kill -USR1 $$) & wait; echo $?; kill %1"),
        "T\n138\n"
    );
}

#[test]
fn wait_is_not_raced_by_signals() {
    // The signal may arrive at any point of `wait`; it must always end
    // it at once (the job would take 5 seconds).
    for _ in 0..20 {
        let start = std::time::Instant::now();
        let (o, _, _) =
            run("trap 'x=1' USR1; sleep 5 & p=$!; kill -USR1 $$ & wait $p; echo $?; kill $p");
        assert_eq!(o, "138\n");
        assert!(start.elapsed() < std::time::Duration::from_secs(4));
    }
}

// ---- job control, through a pseudo-terminal -----------------------------

mod pty {
    use std::io::Read;
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use oscall::raw::linux::syscall;

    const TIOCSPTLCK: usize = 0x4004_5431;
    const TIOCGPTN: usize = 0x8004_5430;
    const TIOCSCTTY: usize = 0x540e;

    pub struct Term {
        master: std::fs::File,
        child: Child,
        pub seen: String,
    }

    impl Term {
        /// Starts `azsh -i` on a new terminal; `None` when there is none.
        pub fn start() -> Option<Term> {
            Term::start_with(&[])
        }

        /// [`Term::start`], with more arguments for azsh.
        pub fn start_with(extra: &[&str]) -> Option<Term> {
            use std::os::unix::fs::OpenOptionsExt;
            const O_NOCTTY: i32 = 0o400;
            const O_NONBLOCK: i32 = 0o4000;
            let master = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(O_NOCTTY | O_NONBLOCK)
                .open("/dev/ptmx")
                .ok()?;
            let fd = master.as_raw_fd();
            let unlock: i32 = 0;
            let mut n: u32 = 0;
            // SAFETY: both ioctls read or write one int.
            unsafe {
                syscall!(IOCTL, fd, TIOCSPTLCK, &raw const unlock).ok()?;
                syscall!(IOCTL, fd, TIOCGPTN, &raw mut n).ok()?;
            }
            let slave = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(O_NOCTTY)
                .open(format!("/dev/pts/{n}"))
                .ok()?;
            let slave: OwnedFd = slave.into();
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_azsh"));
            cmd.args(["-i", "--system-path"])
                .args(extra)
                .env("PS1", "$ ")
                .env("TERM", "dumb")
                .env("PATH", "/usr/bin:/bin")
                .stdin(Stdio::from(slave.try_clone().ok()?))
                .stdout(Stdio::from(slave.try_clone().ok()?))
                .stderr(Stdio::from(slave));
            // SAFETY: only system calls between fork and exec.
            unsafe {
                cmd.pre_exec(|| {
                    syscall!(SETSID).map_err(|_| std::io::Error::other("setsid"))?;
                    syscall!(IOCTL, 0, TIOCSCTTY, 0).map_err(|_| std::io::Error::other("ctty"))?;
                    Ok(())
                });
            }
            let child = cmd.spawn().ok()?;
            let mut t = Term {
                master,
                child,
                seen: String::new(),
            };
            if !t.expect("$ ") {
                return None;
            }
            Some(t)
        }

        /// The shell's pid (and session).
        pub fn pid(&self) -> u32 {
            self.child.id()
        }

        /// Waits (up to a minute) for the shell to end.
        pub fn wait_exit(&mut self) -> bool {
            let end = Instant::now() + Duration::from_secs(60);
            while Instant::now() < end {
                if let Ok(Some(_)) = self.child.try_wait() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        }

        /// Waits (up to a minute) until a process named `name` of the
        /// shell's session runs in the terminal's foreground: keys like
        /// Ctrl-Z then go to it, not to the line editor.
        pub fn wait_foreground(&self, name: &str) -> bool {
            let end = Instant::now() + Duration::from_secs(60);
            let session = self.pid().to_string();
            while Instant::now() < end {
                for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
                    let Ok(stat) = std::fs::read_to_string(e.path().join("stat")) else {
                        continue;
                    };
                    let Some((head, rest)) = stat.rsplit_once(") ") else {
                        continue;
                    };
                    let comm = head.split_once(" (").map_or("", |(_, c)| c);
                    // state ppid pgrp session tty_nr tpgid
                    let f: Vec<&str> = rest.split(' ').collect();
                    if comm == name && f.len() > 5 && f[3] == session && f[2] == f[5] {
                        return true;
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        }

        /// Waits (up to a minute) until the shell itself keeps running
        /// (a loop of builtins), not reading a line.
        pub fn wait_busy(&self) -> bool {
            let end = Instant::now() + Duration::from_secs(60);
            let path = format!("/proc/{}/stat", self.pid());
            let mut running = 0;
            while Instant::now() < end {
                let st = std::fs::read_to_string(&path).unwrap_or_default();
                let r = st
                    .rsplit_once(") ")
                    .is_some_and(|(_, r)| r.starts_with('R'));
                running = if r { running + 1 } else { 0 };
                if running >= 5 {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        }

        pub fn send(&mut self, s: &str) {
            use std::io::Write;
            let _ = self.master.write_all(s.as_bytes());
        }

        /// Reads until `pat` shows up; returns what came before it.
        pub fn read_until(&mut self, pat: &str) -> Option<String> {
            let mut before = String::new();
            let mut pending = std::mem::take(&mut self.seen);
            loop {
                if let Some(i) = pending.find(pat) {
                    before.push_str(&pending[..i]);
                    self.seen = pending[i + pat.len()..].to_string();
                    return Some(before);
                }
                // Keep reading into `seen`, then look again.
                self.seen = pending;
                if !self.expect_more() {
                    return None;
                }
                pending = std::mem::take(&mut self.seen);
            }
        }

        /// Reads some more output into `seen`; false at the end or after
        /// 10 seconds without any.
        fn expect_more(&mut self) -> bool {
            let end = Instant::now() + Duration::from_secs(10);
            let mut buf = [0u8; 4096];
            loop {
                if Instant::now() > end {
                    return false;
                }
                match self.master.read(&mut buf) {
                    Ok(0) => return false,
                    Ok(n) => {
                        self.seen
                            .push_str(&String::from_utf8_lossy(&buf[..n]).replace('\r', ""));
                        return true;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => return false,
                }
            }
        }

        /// Reads until `pat` shows up in what was not matched yet.
        pub fn expect(&mut self, pat: &str) -> bool {
            self.expect_for(pat, Duration::from_secs(10))
        }

        /// [`Term::expect`], giving up after `wait`.
        pub fn expect_for(&mut self, pat: &str, wait: Duration) -> bool {
            let end = Instant::now() + wait;
            let mut buf = [0u8; 4096];
            loop {
                if let Some(i) = self.seen.find(pat) {
                    self.seen.drain(..i + pat.len());
                    return true;
                }
                if Instant::now() > end {
                    return false;
                }
                match self.master.read(&mut buf) {
                    Ok(0) => return false,
                    Ok(n) => self
                        .seen
                        .push_str(&String::from_utf8_lossy(&buf[..n]).replace('\r', "")),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => return false,
                }
            }
        }
    }

    impl Drop for Term {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[test]
fn job_control_stop_bg_fg() {
    let Some(mut t) = pty::Term::start() else {
        eprintln!("no pseudo-terminal: skipped");
        return;
    };
    t.send("sleep 50\n");
    assert!(t.wait_foreground("sleep"), "{}", t.seen);
    t.send("\x1a");
    assert!(
        t.expect("[1]+  Stopped                    sleep 50\n"),
        "{}",
        t.seen
    );
    t.send("jobs\n");
    assert!(
        t.expect("[1]+  Stopped                    sleep 50\n"),
        "{}",
        t.seen
    );
    t.send("bg\n");
    assert!(t.expect("[1]+ sleep 50 &\n"), "{}", t.seen);
    t.send("jobs\n");
    assert!(
        t.expect("[1]+  Running                    sleep 50 &\n"),
        "{}",
        t.seen
    );
    t.send("fg\n");
    assert!(t.expect("sleep 50\n"), "{}", t.seen);
    assert!(t.wait_foreground("sleep"), "{}", t.seen);
    t.send("\x03");
    t.send("echo st=$?\n");
    assert!(t.expect("st=130\n"), "{}", t.seen);
    // A stopped pipeline, killed.
    t.send("sleep 50 | cat\n");
    assert!(t.wait_foreground("cat"), "{}", t.seen);
    assert!(t.wait_foreground("sleep"), "{}", t.seen);
    t.send("\x1a");
    assert!(
        t.expect("[1]+  Stopped                    sleep 50 | cat\n"),
        "{}",
        t.seen
    );
    t.send("kill %1\n");
    assert!(
        prompt_until(&mut t, &["Terminated                 sleep 50 | cat\n"]),
        "{}",
        t.seen
    );
    t.send("exit\n");
}

#[test]
fn job_control_interrupt_and_exit() {
    let Some(mut t) = pty::Term::start() else {
        eprintln!("no pseudo-terminal: skipped");
        return;
    };
    // Ctrl-C ends a loop of builtins, and a loop whose command dies of it.
    t.send("while :; do :; done\n");
    assert!(t.wait_busy(), "{}", t.seen);
    t.send("\x03");
    t.send("echo st=$?\n");
    assert!(t.expect("st=130\n"), "{}", t.seen);
    t.send("for i in 1 2 3; do sleep 50; echo i=$i; done\n");
    assert!(t.wait_foreground("sleep"), "{}", t.seen);
    t.send("\x03");
    t.send("echo done=$?\n");
    assert!(t.expect("done=130\n"), "{}", t.seen);
    assert!(!t.seen.contains("i=1"), "{}", t.seen);
    // A subshell stops and continues as one job.
    t.send("(sleep 2; echo sub-done)\n");
    assert!(t.wait_foreground("sleep"), "{}", t.seen);
    t.send("\x1a");
    assert!(
        t.expect("Stopped                    ( sleep 2; echo sub-done )\n"),
        "{}",
        t.seen
    );
    t.send("fg\n");
    assert!(t.expect("sub-done\n"), "{}", t.seen);
    // The first exit with a stopped job only warns.
    t.send("sleep 50\n");
    assert!(t.wait_foreground("sleep"), "{}", t.seen);
    t.send("\x1a");
    assert!(t.expect("Stopped"), "{}", t.seen);
    t.send("exit\n");
    assert!(t.expect("There are stopped jobs.\n"), "{}", t.seen);
    t.send("exit\n");
    assert!(t.expect("exit\n"), "{}", t.seen);
}

/// Sends `line` and waits a little for it to run.
fn line(t: &mut pty::Term, line: &str) {
    t.send(line);
    t.send("\n");
    std::thread::sleep(std::time::Duration::from_millis(250));
}

/// Runs `cmd` again until its output holds `want` (the jobs it lists
/// reach a state, which takes the time the machine takes), for up to a
/// minute. Each run's output ends with a mark the typed line does not
/// echo, so no stale output is taken for the new one.
fn settle(t: &mut pty::Term, cmd: &str, want: &str) -> bool {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    for n in 0.. {
        t.send(&format!("{cmd}; echo __set''tled{n}__\n"));
        let Some(block) = t.read_until(&format!("__settled{n}__\n")) else {
            return false;
        };
        if block.contains(want) {
            return true;
        }
        if std::time::Instant::now() > end {
            eprintln!("last output: {block}");
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    false
}

/// Sends empty lines (a prompt each, where the shell reports jobs) until
/// every line of `want` shows up, in any order, for up to a minute.
fn prompt_until(t: &mut pty::Term, want: &[&str]) -> bool {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while std::time::Instant::now() < end {
        // Nothing matches: this only reads into `seen` for a while.
        t.expect_for("\u{0}", std::time::Duration::from_secs(1));
        if want.iter().all(|w| t.seen.contains(w)) {
            return true;
        }
        t.send("\n");
    }
    false
}

#[test]
fn job_control_current_and_previous() {
    let Some(mut t) = pty::Term::start() else {
        eprintln!("no pseudo-terminal: skipped");
        return;
    };
    // As bash: a job that stops becomes current; one continued with bg
    // gives way to a stopped one; new background jobs do not displace a
    // stopped current job. Each state is waited for: a stop or an end
    // is seen only once the shell collects it.
    line(&mut t, "sleep 50 & sleep 50 & sleep 50 &");
    line(&mut t, "kill -STOP %1");
    assert!(
        settle(
            &mut t,
            "jobs %1",
            "[1]+  Stopped                    sleep 50\n"
        ),
        "{}",
        t.seen
    );
    line(&mut t, "kill -STOP %2");
    assert!(
        settle(
            &mut t,
            "jobs",
            "[1]-  Stopped                    sleep 50\n[2]+  Stopped                    sleep 50\n\
             [3]   Running                    sleep 50 &\n"
        ),
        "{}",
        t.seen
    );
    line(&mut t, "bg %1");
    assert!(t.expect("[1]- sleep 50 &\n"), "{}", t.seen);
    assert!(
        settle(
            &mut t,
            "jobs",
            "[1]   Running                    sleep 50 &\n[2]+  Stopped                    sleep 50\n\
             [3]-  Running                    sleep 50 &\n"
        ),
        "{}",
        t.seen
    );
    line(&mut t, "sleep 0.1 &");
    assert!(
        settle(
            &mut t,
            "jobs %+ %-",
            "[2]+  Stopped                    sleep 50\n[4]-  Done                       sleep 0.1\n"
        ),
        "{}",
        t.seen
    );
    // Reported done with their marks (at the prompts after they die).
    line(&mut t, "kill -9 %1 %2 %3");
    let killed = [
        "[1]   Killed                     sleep 50\n",
        "[2]+  Killed                     sleep 50\n",
        "[3]-  Killed                     sleep 50\n",
    ];
    assert!(prompt_until(&mut t, &killed), "{}", t.seen);
    t.send("exit\n");
}

#[test]
fn job_control_working_directory() {
    let Some(mut t) = pty::Term::start_with(&["--norc"]) else {
        eprintln!("no pseudo-terminal: skipped");
        return;
    };
    line(&mut t, "cd /dev");
    line(&mut t, "sleep 3 | sleep 3 &");
    line(&mut t, "cd /");
    line(&mut t, "jobs");
    assert!(
        t.expect("[1]+  Running                    sleep 3 | sleep 3 &  (wd: /dev)\n"),
        "{}",
        t.seen
    );
    line(&mut t, "jobs -l");
    assert!(t.expect("| sleep 3 &  (wd: /dev)\n"), "{}", t.seen);
    assert!(
        prompt_until(
            &mut t,
            &["[1]+  Done                       sleep 3 | sleep 3  (wd: /dev)\n(wd now: /)\n"]
        ),
        "{}",
        t.seen
    );
    t.send("cd /dev; sleep 50\n");
    assert!(t.wait_foreground("sleep"), "{}", t.seen);
    t.send("\x1a");
    assert!(t.expect("Stopped"), "{}", t.seen);
    line(&mut t, "cd /");
    line(&mut t, "fg");
    assert!(t.expect("sleep 50\t(wd: /dev)\n"), "{}", t.seen);
    t.send("\x03");
    t.send("exit\n");
}

#[test]
fn job_control_notify() {
    let Some(mut t) = pty::Term::start_with(&["--norc"]) else {
        eprintln!("no pseudo-terminal: skipped");
        return;
    };
    // set -b: reported while a foreground command runs.
    line(&mut t, "set -b");
    t.send("sleep 0.2 & sleep 5; echo fg-done\n");
    assert!(
        t.expect("[1]+  Done                       sleep 0.2\nfg-done\n"),
        "{}",
        t.seen
    );
    // Without job control, an interactive shell forgets ended jobs
    // without a word.
    line(&mut t, "set +m");
    line(&mut t, "sleep 0.1 &");
    std::thread::sleep(std::time::Duration::from_millis(300));
    line(&mut t, "echo x");
    line(&mut t, "jobs; echo end-of-jobs");
    assert!(t.expect("x\n"), "{}", t.seen);
    assert!(t.expect("end-of-jobs\n"), "{}", t.seen);
    assert!(!t.seen.contains("Done"), "{}", t.seen);
    t.send("exit\n");
}

#[test]
fn huponexit_and_disown() {
    let Some(mut t) = pty::Term::start_with(&["-l", "--noprofile", "--norc"]) else {
        eprintln!("no pseudo-terminal: skipped");
        return;
    };
    line(&mut t, "shopt -s huponexit");
    // (`$!` is avoided: history expansion takes it at the prompt.)
    line(&mut t, "sleep 30 &");
    line(&mut t, "a=$(jobs -p %+); disown");
    line(&mut t, "sleep 30 &");
    line(&mut t, "b=$(jobs -p %+); sleep 30 &");
    line(&mut t, "c=$(jobs -p %+); disown -h %2");
    t.send("printf 'P%s %s %s E\\n' $a $b $c\n");
    assert!(t.expect("\nP"), "{}", t.seen);
    let shown = t.read_until(" E\n").unwrap_or_default();
    let pids: Vec<u32> = shown.split(' ').filter_map(|p| p.parse().ok()).collect();
    assert_eq!(pids.len(), 3, "{shown:?} {}", t.seen);
    let (a, b, c) = (pids[0], pids[1], pids[2]);
    line(&mut t, "exit");
    assert!(t.wait_exit(), "{}", t.seen);
    let alive = |p: u32| {
        std::fs::read_to_string(format!("/proc/{p}/stat"))
            .is_ok_and(|s| s.rsplit(") ").next().is_some_and(|r| !r.starts_with('Z')))
    };
    // The hung-up job takes its time to die on a busy machine.
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while alive(b) && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let states = (alive(a), alive(b), alive(c));
    for p in [a, b, c] {
        if alive(p) {
            let _ = Command::new("kill").arg("-9").arg(p.to_string()).status();
        }
    }
    // Disowned (and disown -h) jobs are not hung up; the others are.
    assert_eq!(states, (true, false, true));
}

#[test]
fn kill_stopped_job() {
    let Some(mut t) = pty::Term::start() else {
        eprintln!("no pseudo-terminal: skipped");
        return;
    };
    t.send("sleep 50\n");
    assert!(t.wait_foreground("sleep"), "{}", t.seen);
    t.send("\x1a");
    assert!(t.expect("Stopped"), "{}", t.seen);
    // As bash: a stopped job signalled is shown again once the command
    // is done (on the shell's own standard error), still stopped.
    line(&mut t, "kill -STOP %1 2>/dev/null; echo after");
    assert!(
        t.expect("\n[1]+  Stopped                    sleep 50\nafter\n"),
        "{}",
        t.seen
    );
    // Continued, it is a background job.
    line(&mut t, "kill -CONT %1");
    assert!(
        settle(
            &mut t,
            "jobs",
            "[1]+  Running                    sleep 50 &\n"
        ),
        "{}",
        t.seen
    );
    line(&mut t, "kill -STOP %1");
    assert!(
        settle(
            &mut t,
            "jobs %1",
            "[1]+  Stopped                    sleep 50\n"
        ),
        "{}",
        t.seen
    );
    // `wait` does not wait for a stopped job: it warns.
    line(&mut t, "wait %1; echo st=$?");
    assert!(
        t.expect("warning: wait_for_job: job 1 is stopped\nst=147\n"),
        "{}",
        t.seen
    );
    line(&mut t, "wait; echo st=$?");
    assert!(t.expect("wait: warning: job 1["), "{}", t.seen);
    assert!(t.expect("] stopped\nst=0\n"), "{}", t.seen);
    // In a pipeline, the parent's jobs cannot be killed.
    line(&mut t, "kill %1 | cat");
    assert!(t.expect("kill: %1: no such job\n"), "{}", t.seen);
    line(&mut t, "kill -9 %1");
    t.send("exit\n");
}

#[test]
fn jobs_killed_by_signals_reported() {
    // As bash 5.3 reports them from a script: `line N: pid State  cmd`
    // (per process) for a signal not trapped, `State  cmd` for SIGTERM or
    // a trapped one, nothing for SIGINT, SIGPIPE or in `$( )`; background
    // jobs as the next command starts, or at `wait`.
    let script = "( kill -USR1 $BASHPID )
( kill -TERM $BASHPID )
( kill -USR1 $BASHPID ) | ( kill -USR2 $BASHPID )
( kill -USR1 $BASHPID ) 2>/dev/null; echo r
x=$( ( kill -USR1 $BASHPID ) ); echo \"c=$?\"
trap 'echo t' USR2; ( trap - USR2; kill -USR2 $BASHPID ); trap - USR2
( kill -PIPE $BASHPID ); echo \"p=$?\"
( kill -USR1 $BASHPID ) & read -t 0.3 <> <(:); echo next
echo after
( kill -KILL $BASHPID ) & wait $!; echo \"w=$?\"";
    let (o, e, _) = run_args(script, &[]);
    let mut masked = String::new();
    for line in e.lines() {
        // The PID column follows the line number or a pipeline indent.
        // It can be a single digit in a fresh process namespace.
        let prefix = if let Some(tail) = line.strip_prefix("sh: line ") {
            "sh: line ".len() + tail.find(": ").unwrap() + 2
        } else if line.starts_with("     ") {
            5
        } else {
            line.len()
        };
        let (head, rest) = line.split_at(prefix);
        masked.push_str(head);
        if !rest.is_empty() {
            let (pid, tail) = rest.trim_start().split_once(' ').unwrap();
            assert!(pid.parse::<u32>().is_ok(), "{line}");
            masked.push_str("PID ");
            masked.push_str(tail);
        }
        masked.push('\n');
    }
    let expected = "sh: line 1: PID User defined signal 1      ( kill -USR1 $BASHPID )
Terminated                 ( kill -TERM $BASHPID )
sh: line 3: PID User defined signal 1      ( kill -USR1 $BASHPID )
     PID User defined signal 2      | ( kill -USR2 $BASHPID )
sh: line 4: PID User defined signal 1      ( kill -USR1 $BASHPID ) 2> /dev/null
User defined signal 2      ( trap - USR2; kill -USR2 $BASHPID )
sh: line 9: PID User defined signal 1      ( kill -USR1 $BASHPID )
sh: line 10: PID Killed                     ( kill -KILL $BASHPID )
";
    assert_eq!(masked, expected);
    assert_eq!(o, "r\nc=138\np=141\nnext\nafter\nw=137\n");
}

#[test]
fn dash_flags_and_pipestatus() {
    use std::io::Write;
    // `s` in `$-` when commands come from standard input, as bash.
    let mut child = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .arg("--system-path")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start azsh");
    let _ = child
        .stdin
        .take()
        .unwrap()
        .write_all(b"echo $-; (echo $-)\n");
    let o = child.wait_with_output().unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), "hBs\nhBs\n");
    assert_eq!(out("echo $-"), "hBc\n");
    // `[[ ]]` and `(( ))` set PIPESTATUS; other compound commands leave
    // what their last pipeline set.
    assert_eq!(
        out(
            "false|false; [[ 1 == 2 ]]; echo ${PIPESTATUS[@]}; false|false; ((0)); echo ${PIPESTATUS[@]}; false|false; for i in 1; do :; done; echo ${PIPESTATUS[@]}"
        ),
        "1\n1\n0\n"
    );
}

/// A script without `#!` runs as a fresh shell, as in bash: default
/// options, no aliases, only exported variables and functions, no traps
/// but ignored ones, its own `$$`.
#[test]
fn script_without_shebang_is_a_fresh_shell() {
    let script = r#"d=$(mktemp -d)
printf '%s\n' 'shopt -p extglob nullglob' alias 'echo $- $#' \
  'f 2>/dev/null || echo nofunc' g 'echo "v=$v w=$w"' trap \
  'kill -USR1 $$; echo alive' > "$d/s"
chmod +x "$d/s"
shopt -s extglob nullglob; alias a=b; f() { :; }; g() { echo exported g; }
export -f g; v=1; export w=2; set -u -o posix
trap 'echo exit' EXIT; trap '' INT; trap 'echo usr' USR1
"$d/s" a b 2>/dev/null; echo "status $?"
rm -r "$d""#;
    assert_eq!(
        out(script),
        "shopt -u extglob\nshopt -u nullglob\nhB 2\nnofunc\nexported g\nv= w=2\n\
         trap -- '' SIGINT\nstatus 138\nexit\n"
    );
}
