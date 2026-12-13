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
