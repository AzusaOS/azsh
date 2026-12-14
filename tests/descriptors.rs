//! Redirections and tracing across compound commands and child processes.

use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

fn run(script: &str) -> (String, String, i32) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "azsh-fds-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&dir).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .args(["--system-path", "-c", script, "script"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .current_dir(&dir)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    (
        String::from_utf8(result.stdout).unwrap(),
        String::from_utf8(result.stderr).unwrap(),
        result.status.code().unwrap_or(-1),
    )
}

#[test]
fn failed_exec_restores_input_output_and_extra_descriptors() {
    let (out, err, status) = run(r#"shopt -s execfail
trap 'echo caught' USR1
exec no-such-command-azsh >log 4>&2
echo "failed $?"
{ echo closed >&4; } 2>/dev/null || echo closed
command exec /no-such-command-azsh >log
echo "failed $?"
kill -USR1 "$$"
exec no-such-command-azsh <<<unexpected
read -r line || echo eof
exec >log 2>.
echo "redirect $?"
exec . >log
echo "directory $?"
exec 5>log 6>&5
echo saved >&6
cat log"#);
    assert_eq!(status, 0, "{err}");
    assert_eq!(
        out,
        "failed 127\nclosed\nfailed 127\ncaught\neof\nredirect 1\ndirectory 126\nsaved\n"
    );
    assert!(
        err.contains("exec: .: cannot execute: Is a directory"),
        "{err}"
    );
}

#[test]
fn trace_follows_descriptor_changes_and_unset() {
    let (out, err, status) = run(r#"exec 4>first 5>second
set -x
BASH_XTRACEFD=4
msg=ok
echo "$msg"
BASH_XTRACEFD=5
(( 1 ))
unset BASH_XTRACEFD
set +x
echo before
cat first
echo next
cat second
{ echo closed >&4; } 2>/dev/null || echo closed4
{ echo closed >&5; } 2>/dev/null || echo closed5"#);
    assert_eq!(status, 0, "{err}");
    assert_eq!(err, "+ BASH_XTRACEFD=4\n+ set +x\n");
    assert_eq!(
        out,
        "ok\nbefore\n+ msg=ok\n+ echo ok\n+ BASH_XTRACEFD=5\nnext\n+ ((  1  ))\n+ unset BASH_XTRACEFD\nclosed4\nclosed5\n"
    );
}

#[test]
fn invalid_trace_target_keeps_the_previous_stream() {
    let (out, err, status) = run(r#"exec 4>trace
BASH_XTRACEFD=4
BASH_XTRACEFD=bad
set -x
echo ok
set +x
cat trace"#);
    assert_eq!(status, 0, "{err}");
    assert_eq!(
        err,
        "script: line 3: BASH_XTRACEFD: bad: invalid value for trace file descriptor\n"
    );
    assert_eq!(out, "ok\n+ echo ok\n+ set +x\n");
}

#[test]
fn nested_redirect_targets_cannot_overwrite_enclosing_backups() {
    let (out, err, status) = run(r#"{
  { exec 10>&1 11>&1 12>&1; echo inside; } >inner
  echo middle
} >outer
echo outside
cat outer inner"#);
    assert_eq!(
        (out.as_str(), err.as_str(), status),
        ("outside\nmiddle\ninside\n", "", 0)
    );

    let (out, err, status) = run(r#"{ echo first; exec 10>&-; echo second; } >log
echo restored
cat log"#);
    assert_eq!(
        (out.as_str(), err.as_str(), status),
        ("restored\nfirst\nsecond\n", "", 0)
    );
}

#[test]
fn background_groups_inherit_explicit_compound_input_only() {
    let (out, err, status) = run(r#"for i in 1 2; do
  { read -r text; echo "<$text>"; } & wait
done <<EOF
first
second
EOF
(cat & wait) <<< third
echo fourth | { cat & wait; }
exec <<< later
cat & wait
read -r text; echo "parent:$text""#);
    assert_eq!(
        (out.as_str(), err.as_str(), status),
        ("<first>\n<second>\nthird\nfourth\nparent:later\n", "", 0)
    );
}

#[test]
fn wait_retains_completed_substitution_statuses_without_creating_jobs() {
    let (out, err, status) = run(r#"cat <(exit 23); first=$!
cat <(exit 37); second=$!
jobs -p
wait -p finished "$first"; echo "$? $((finished == first))"
wait "$second"; echo "$?"
wait "$first"; echo "$?"
wait
wait "$first" 2>/dev/null; echo "$?""#);
    assert_eq!(
        (out.as_str(), err.as_str(), status),
        ("23 1\n37\n23\n127\n", "", 0)
    );
}

#[test]
fn wait_for_running_substitution_uses_the_requested_pid() {
    let (out, err, status) = run(r#"(:) & other=$!
: <(sleep 0.05; exit 31); pid=$!
wait -n -p finished "$pid"; echo "$? $((finished == pid))"
wait "$other"; echo "$?"
: >(cat >/dev/null; exit 24)
wait "$!""#);
    assert_eq!((out.as_str(), err.as_str(), status), ("31 1\n0\n", "", 24));
}

#[test]
fn moved_coprocess_ends_do_not_close_reused_descriptors() {
    let (out, err, status) = run(r#"coproc FILTER { cat; }
pid=$FILTER_PID
writer=${FILTER[1]}
exec 5<&${FILTER[0]}-
exec 6>&${FILTER[1]}-
echo "${FILTER[@]}"
eval "exec $writer>saved"
echo message >&6
exec 6>&-
cat <&5
wait "$pid"
echo still-open >&"$writer"
cat saved"#);
    assert_eq!(
        (out.as_str(), err.as_str(), status),
        ("-1 -1\nmessage\nstill-open\n", "", 0)
    );
}

#[test]
fn named_descriptors_honor_the_open_file_limit() {
    let (out, err, status) = run(r#"ulimit -n 6
exec {v}</dev/null
echo "$? ${v-unset}""#);
    assert_eq!(status, 0, "{err}");
    assert_eq!(out, "1 unset\n");
    assert_eq!(
        err,
        "script: redirection error: cannot duplicate fd: Invalid argument\n\
         script: line 2: /dev/null: Invalid argument\n"
    );
}

#[test]
fn descriptor_variables_accept_array_elements() {
    let (out, err, status) = run(r#"i=2
exec {fds[i++]}>file
echo "$i"
echo first >&"${fds[2]}"
exec {fds[2]}>&-
declare -A stream
exec {stream[log]}>>file
echo second >&"${stream[log]}"
exec {stream[log]}>&-
cat file
echo 99999999999999999999999>file
cat file"#);
    assert_eq!(
        (out.as_str(), err.as_str(), status),
        ("3\nfirst\nsecond\n99999999999999999999999\n", "", 0)
    );
}

#[test]
fn command_exec_keeps_redirections_without_special_builtin_assignments() {
    let (out, err, status) = run(r#"set -o posix
value=old
value=new command -- command -p exec 9>log
echo "$value" >&9
command -v exec >query
echo visible
cat log query
builtin exec 8>temporary
{ echo bad >&8; } 2>/dev/null || echo closed
command exec 9>&-"#);
    assert_eq!(err, "");
    assert_eq!(status, 0);
    assert_eq!(out, "visible\nold\nexec\nclosed\n");
}

#[test]
fn command_exec_honors_the_standard_search_path() {
    let (out, err, status) = run("PATH=/missing command -p exec sh -c 'echo \"$PATH\"'");
    assert_eq!((out.as_str(), err.as_str(), status), ("/missing\n", "", 0));
}
