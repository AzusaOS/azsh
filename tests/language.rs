//! Regression tests for shell syntax, expansion and rendering.

use azsh::parser::{Parser, Reader};
use azsh::print;

#[test]
fn extended_globs_are_a_parse_time_option() {
    let src = b"echo @(a|b)\necho !(x)\n";
    assert!(Parser::parse_all(src).is_err());
    let mut reader = Reader::new(src);
    assert!(
        reader
            .next_command_with_extglob(None, true)
            .unwrap()
            .is_some()
    );
    assert!(reader.next_command_with_extglob(None, false).is_err());

    // An extended pattern on the right side of [[ == ]] always parses.
    assert!(Parser::parse_all(b"[[ a == @(a|b) ]]").is_ok());
    // Nested parsers also inherit extglob.
    for nested in [
        &b"echo `echo @(a|b)`"[..],
        b"echo $(echo @(a|b))",
        b"cat <<EOF\n$(echo @(a|b))\nEOF\n",
    ] {
        assert!(
            Parser::new(nested)
                .with_extglob(true)
                .next_command()
                .is_ok()
        );
    }
}

#[test]
fn nested_printers_inherit_posix_mode() {
    let program = Parser::parse_all(b"echo $(inner() { :; })").unwrap();
    assert!(print::pretty_in(&program, false).contains("function inner"));
    assert!(!print::pretty_in(&program, true).contains("function inner"));
}

#[test]
fn capture_file_supports_large_binary_output() {
    use azsh::sys;
    let fd = sys::capture_file().unwrap();
    assert!(fd >= sys::SAVE_FD_BASE);
    let bytes = vec![0xaa; 256 * 1024];
    sys::write_all(fd, &bytes).unwrap();
    sys::rewind(fd).unwrap();
    let mut captured = Vec::new();
    sys::read_to_end(fd, &mut captured).unwrap();
    sys::close_checked(fd).unwrap();
    assert_eq!(bytes, captured);
}

fn run(script: &str) -> (String, String, i32) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_azsh"))
        .args(["--system-path", "-c", script, "azsh"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .current_dir(env!("CARGO_TARGET_TMPDIR"))
        .output()
        .unwrap();
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

#[test]
fn shopt_affects_the_next_complete_command() {
    for script in ["echo @(a|b)", "shopt -s extglob; echo @(a|b)"] {
        let (out, err, code) = run(script);
        assert_eq!(code, 2, "{err}");
        assert!(out.is_empty());
        assert!(err.contains("unexpected token"), "{err}");
    }
    let (out, err, code) =
        run("shopt -s extglob\ncase ab in @(ab|c)) echo yes;; esac\nshopt -u extglob\necho @(a|b)");
    assert_eq!(code, 2, "{err}");
    assert_eq!(out, "yes\n");
}

#[test]
fn nulls_are_ignored_once_per_command_or_file_substitution() {
    let (out, err, code) = run(r#"x=$(printf 'a\0b\0\n\0'; false)
echo "$? <$x>"
printf 'x\0y\0\n\0' > language-nuls
y=$(<language-nuls)
echo "$? <$y>""#);
    assert_eq!(code, 0);
    assert_eq!(out, "1 <ab>\n0 <xy>\n");
    assert_eq!(
        err.matches("ignored null byte in input").count(),
        2,
        "{err}"
    );
    assert_eq!(err.lines().count(), 2);
}
