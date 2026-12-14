//! Multibyte input, splitting and backslash escapes.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::process::Command;

fn run(locale: &str, script: &[u8]) -> Vec<u8> {
    let output = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .env_clear()
        .env("LC_ALL", locale)
        .args(["--system-path", "-c"])
        .arg(OsStr::from_bytes(script))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    output.stdout
}

#[test]
fn multibyte_ifs_separates_whole_characters() {
    assert_eq!(
        run(
            "C.UTF-8",
            "IFS=α read a b c <<<'AαβBαC'; echo \"$a,$b,$c\"".as_bytes()
        ),
        "A,βB,C\n".as_bytes()
    );
}

#[test]
fn big5_trail_byte_is_not_shell_syntax() {
    assert_eq!(
        run("zh_TW.big5", b"[[ \xa3\\ = \xa3\\ ]] && echo yes"),
        b"yes\n"
    );
    assert_eq!(
        run(
            "C.UTF-8",
            br#"LC_ALL=zh_TW.big5
sep=$'\u03b1'
text="A${sep}B"
IFS=$sep read a b c <<< "$text"
printf '%s,%s,%s=%d\n' "$a" "$b" "$c" "${#text}"
printf '%s' "${text:1:1}"
read -n1 ch <<< "$sep"
printf '%s' "$ch""#
        ),
        b"A,B,=3\n\xa3\\\xa3\\"
    );
}

#[test]
fn big5_escape_output_uses_the_selected_codeset() {
    assert_eq!(
        run(
            "zh_TW.Big5",
            br#"printf '\u4e2d%b' '\u6587'
echo -en '\u03b1'
v='\u4f60'; printf '%s%s' "${v@E}" $'\u597d'
printf '\u2603'"#
        ),
        b"\xa4\xa4\xa4\xe5\xa3\\\xa7\x41\xa6\x6e\\u2603"
    );
}
