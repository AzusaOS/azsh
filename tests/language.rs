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
