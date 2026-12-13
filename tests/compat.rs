//! Differential harness: every `tests/compat/NAME.sh` runs under azsh and
//! its output (stdout and stderr interleaved, then an `[exit N]` line)
//! must equal `tests/compat/NAME.out`, which was produced by bash 5.3.
//!
//! The scripts are self-contained idioms taken from real-world scripts
//! (autoconf, bash-completion, profile files...). They run with a pinned
//! environment: an empty scratch directory as the working directory,
//! `PATH=/nonexistent` (no external commands), `LC_ALL=C.UTF-8`, `TZ=UTC`.
//!
//! To regenerate the expected outputs with bash:
//!
//! ```console
//! $ AZSH_COMPAT_BASH=/bin/bash cargo test --test compat
//! ```
//!
//! which runs the same harness under that shell and writes the `.out`
//! files instead of comparing.

use std::fs::{self, File};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MAX_OUTPUT: u64 = 512 * 1024;
const TIMEOUT: Duration = Duration::from_secs(20);

/// Runs `script` (copied into a fresh directory) under `shell`; returns
/// its interleaved output followed by `[exit N]`.
fn run(shell: &str, is_azsh: bool, script: &Path, n: usize) -> Result<String, &'static str> {
    let dir = std::env::temp_dir().join(format!("azsh-compat-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let name = script.file_name().unwrap();
    fs::copy(script, dir.join(name)).unwrap();
    let out_path = dir.join(".output");
    let out = File::create(&out_path).unwrap();
    let mut cmd = Command::new(shell);
    if is_azsh {
        cmd.arg("--system-path");
    }
    let mut child = cmd
        .process_group(0)
        .arg(name)
        .current_dir(&dir)
        .env_clear()
        .env("PATH", "/nonexistent")
        .env("HOME", "/nonexistent")
        .env("TZ", "UTC")
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .stdout(out.try_clone().unwrap())
        .stderr(out)
        .spawn()
        .expect("start the shell");
    let deadline = Instant::now() + TIMEOUT;
    let mut output = File::open(&out_path).unwrap();
    let status = loop {
        let too_large = output.metadata().unwrap().len() > MAX_OUTPUT;
        if too_large || Instant::now() >= deadline {
            // A pipeline or a reader waiting on a coprocess can outlive
            // the shell. Stop the whole fixture before deleting its files.
            let _ = azsh::sys::kill_group(child.id(), azsh::sys::sig::SIGKILL);
            child.wait().unwrap();
            break Err(if too_large {
                "output limit exceeded"
            } else {
                "timeout"
            });
        }
        if let Some(status) = child.try_wait().unwrap() {
            break Ok(status);
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let _ = fs::remove_dir_all(&dir);
    let status = status?;
    let mut text = Vec::new();
    (&mut output)
        .take(MAX_OUTPUT + 1)
        .read_to_end(&mut text)
        .unwrap();
    if text.len() as u64 > MAX_OUTPUT {
        return Err("output limit exceeded");
    }
    text.extend_from_slice(format!("[exit {}]\n", status.code().unwrap_or(-1)).as_bytes());
    Ok(String::from_utf8_lossy(&text).into_owned())
}

#[test]
fn compat_scripts() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/compat");
    let mut scripts: Vec<PathBuf> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "sh"))
        .collect();
    scripts.sort();
    assert!(!scripts.is_empty());
    let regen = std::env::var("AZSH_COMPAT_BASH").ok();
    let mut failed = Vec::new();
    for (n, script) in scripts.iter().enumerate() {
        let expected_path = script.with_extension("out");
        let shell = regen.as_deref().unwrap_or(env!("CARGO_BIN_EXE_azsh"));
        let got = match run(shell, regen.is_none(), script, n) {
            Ok(got) => got,
            Err(reason) => {
                eprintln!("{}: {reason}", script.display());
                failed.push(script.file_name().unwrap().to_string_lossy().into_owned());
                continue;
            }
        };
        if regen.is_some() {
            fs::write(&expected_path, got).unwrap();
            continue;
        }
        let expected = fs::read_to_string(&expected_path)
            .unwrap_or_else(|_| panic!("missing {}", expected_path.display()));
        if got != expected {
            let line = expected
                .split_inclusive('\n')
                .zip(got.split_inclusive('\n'))
                .take_while(|(a, b)| a == b)
                .count();
            let show = |s: &str| {
                s.split_inclusive('\n')
                    .nth(line)
                    .unwrap_or("<EOF>")
                    .chars()
                    .take(512)
                    .collect::<String>()
            };
            eprintln!(
                "{} differs at line {}\nexpected {:?}\n     got {:?}",
                script.display(),
                line + 1,
                show(&expected),
                show(&got)
            );
            failed.push(script.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    assert!(failed.is_empty(), "compat scripts differ: {failed:?}");
}
