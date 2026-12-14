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
fn independent_shells_keep_their_own_function_printing_mode() {
    fn exported(sh: &azsh::Shell) -> String {
        let mut env = Vec::new();
        sh.function_environ(&mut env);
        let entry = env
            .iter()
            .find(|entry| entry.starts_with(b"BASH_FUNC_outer%%="))
            .unwrap();
        String::from_utf8(entry.clone()).unwrap()
    }

    let mut first = azsh::Shell::new(b"first".to_vec(), true);
    let mut second = azsh::Shell::new(b"second".to_vec(), true);
    let define = b"outer(){ inner(){ :; }; }; export -f outer";
    assert_eq!(first.run_source(define), Ok(0));
    let original = exported(&first);
    assert!(original.contains("function inner"));
    assert_eq!(second.run_source(b"set -o posix"), Ok(0));
    assert_eq!(second.run_source(define), Ok(0));
    assert!(!exported(&second).contains("function inner"));
    assert_eq!(exported(&first), original);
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
echo "$? <$y>"
/bin/sh -c 'printf "<%s> <%s>\n" "$1" "$2"' sh "$x" "$y""#);
    assert_eq!(code, 0);
    assert_eq!(out, "1 <ab>\n0 <xy>\n<ab> <xy>\n");
    assert_eq!(
        err.matches("ignored null byte in input").count(),
        2,
        "{err}"
    );
    assert_eq!(err.lines().count(), 2);
}

#[test]
fn function_substitutions_share_state_but_scope_locals_and_return() {
    let (out, err, code) = run(r#"
set -- first second
name=outer
x=prefix${ local name=inner; shared=kept; shift; printf '%s\n\n' "$name $BASH_SUBSHELL"; return 31; echo skipped; }suffix
echo "$? <$x> $name $shared $1"
x=${ echo first; nested=${ echo second; }; echo "$nested"; }
echo "<$x> <$nested>"
for i in one two; do x=${ break; }; echo skipped; done
echo restored
"#);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        out,
        "31 <prefixinner 0suffix> outer kept second\n<first\nsecond> <second>\nrestored\n"
    );
    assert_eq!(err, "");
}

#[test]
fn reply_substitutions_inherit_stdout_and_preserve_newlines() {
    let (out, err, code) = run(r#"
REPLY=before
value=${| echo "${REPLY-unset}"; REPLY=$'a b\n\n'; return 7; }
printf 'status=%s <%s> <%s>\n' "$?" "$value" "$REPLY"
value=${|REPLY=outer; inner=${|REPLY=inner; }; }
echo "$value $inner $REPLY"
"#);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        out,
        "unset\nstatus=7 <a b\n\n> <before>\nouter inner before\n"
    );
    assert_eq!(err, "");
}

#[test]
fn function_substitutions_capture_long_output_and_filter_nulls() {
    let (out, err, code) = run(r#"
x=${ printf '%0200000d' 123 | /bin/cat; }
echo "${#x} ${x: -3}"
x=${ printf 'a\0b\n\0'; false; }
echo "$? <$x>"
"#);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "200000 123\n1 <ab>\n", "{err}");
    assert_eq!(
        err.matches("ignored null byte in input").count(),
        1,
        "{err}"
    );
}

#[test]
fn function_substitutions_cover_here_documents_and_rendering() {
    let (out, err, code) = run(r#"
f() { echo "${ echo hi; }"; echo "${| REPLY=foo; }"; }
declare -f f
x=${ cat <<EOF2
body ${ echo here; }
EOF2
}
echo "<$x>"
"#);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        out,
        "f () \n{ \n    echo \"${ echo hi; }\";\n    echo \"${|REPLY=foo; }\"\n}\n<body here>\n"
    );
    assert_eq!(err, "");
}

#[test]
fn function_substitutions_restore_stdout_on_errors_and_exit() {
    let (out, err, code) = run(r#"readonly name=old
x=${ echo first; name=new; echo skipped; }
echo "$? <$x> $name"
x=${ exit 17; }
echo skipped"#);
    assert_eq!(code, 17, "{err}");
    assert_eq!(out, "1 <first> old\n");
    assert!(err.contains("name: readonly variable"), "{err}");

    let (_, err, code) = run("x=${ echo hi }");
    assert_eq!(code, 2);
    assert!(
        err.contains("unexpected EOF while looking for matching `}'"),
        "{err}"
    );
    let (_, err, code) = run("x=${ echo hi; | }");
    assert_eq!(code, 127);
    assert!(
        err.contains("unexpected token `|' while looking for matching `}'"),
        "{err}"
    );
    assert_eq!(run("set -e\nx=${ echo hi; | }").2, 2);
}

#[test]
fn posix_inherit_errexit_can_be_disabled() {
    let (o, e, s) = run(r#"set -o posix; shopt -u inherit_errexit; set -e
x=$(false; echo subshell); y=${ false; echo current; }; echo "$x:$y""#);
    assert_eq!((o.as_str(), s), ("subshell:current\n", 0), "{e}");
}

#[test]
fn invalid_array_operators_discard_only_the_offending_input_line() {
    let (out, err, code) =
        run("a=(first & second); echo skipped\necho \"$? $LINENO\"\necho reached");
    assert_eq!((out.as_str(), code), ("1 2\nreached\n", 0), "{err}");
    assert!(
        err.contains("line 1: syntax error near unexpected token"),
        "{err}"
    );
    let (out, err, code) = run("a=(first\n | second)\necho \"$? $LINENO\"");
    assert_eq!((out.as_str(), code), ("1 3\n", 0), "{err}");
    assert!(err.contains("line 2: syntax error near unexpected token"));
    assert_eq!(run("a=(one ; two)").2, 1);
    assert_eq!(run("set -e\na=(one ; two)\necho skipped").2, 2);
    assert_eq!(run("set -o posix\na=(one ; two)\necho skipped").2, 127);
}

#[test]
fn double_quoted_parameter_operands_keep_literal_apostrophes() {
    let (out, err, code) = run(r#"unset v
x=expanded
echo "${v:-'abc $x'}"
echo "${v:='a b'}"
echo "$v" "${v:+'$x'}"
echo "${missing:-'}'}" "${missing:-\q}"
echo ${missing:-'a b'}
set -o posix
echo "${v:+'abc}""#);
    assert_eq!(
        (out.as_str(), code),
        (
            "'abc expanded'\n'a b'\n'a b' 'expanded'\n'}' \\q\na b\n'abc\n",
            0
        ),
        "{err}"
    );
    assert_eq!(run(r#"echo "${v:-'abc}""#).2, 2);
}

#[test]
fn standalone_negation_uses_empty_command_status() {
    let (out, err, code) =
        run("!\necho \"$? ${PIPESTATUS[*]}\"\n! !; echo $?\n! # comment\necho $?");
    assert_eq!((out.as_str(), code), ("1 0\n0\n1\n", 0), "{err}");
    assert_eq!(run("!").2, 1);
    assert_eq!(run("! && true").2, 2);
    assert_eq!(run("case a in a) !;; esac").2, 2);
}

#[test]
fn compound_commands_can_end_brace_substitutions_without_semicolons() {
    let (out, err, code) = run(r#"set -- one two
: "${ ( shift ) }"
echo "$@"
echo "${ if true; then echo yes; fi }${ ( echo x ) }tail"
echo "${ { echo group; } }""#);
    assert_eq!(
        (out.as_str(), code),
        ("one two\nyesxtail\ngroup\n", 0),
        "{err}"
    );
    assert_eq!(run("x=${ echo hi }").2, 2);
}

#[test]
fn locale_changes_length_slicing_and_case_mapping() {
    let (out, err, code) = run(r#"
v=éA
a=("$v" ó)
LC_ALL=C; LC_CTYPE=C.UTF-8; LANG=C.UTF-8
echo "${#v} ${v:2:1} ${v,,} ${v^^} ${#a[1]} ${#a[@]}"
LC_ALL=; echo "${#v} ${v:1:1} ${v,,} ${v^^} ${#a[1]} ${#a[@]}"
LC_CTYPE=POSIX; echo "${#v}"
unset LC_CTYPE; echo "${#v}"
LC_ALL=C; declare -u x=éa; echo "$x"
LC_ALL=C.UTF-8; x=éa; echo "$x"
"#);
    assert_eq!(
        (out.as_str(), code),
        ("3 A éa éA 2 2\n2 A éa ÉA 1 2\n3\n2\néA\nÉA\n", 0),
        "{err}"
    );
}

#[test]
fn indirect_namerefs_expand_the_target_name_without_reading_it() {
    let (out, err, code) = run(r#"
a=value; declare -n first=a second=first
echo "${!first} ${!second} ${!second@Q} ${!second/a/z}"
declare -n missing=notset
echo "${!missing:-fallback}"
array=(zero one two); i=0; declare -n item='array[i++]'
echo "${!item} $i"
echo "$item $item $i"
set -- 'array[i]'
echo "${!1}"
declare -A dict=([k]=ok)
key=k; declare -n r='dict[$key]'
echo "${!r} $r"
"#);
    assert_eq!(
        (out.as_str(), code),
        (
            "a a 'a' z\nnotset\narray[i++] 0\nzero one 2\ntwo\ndict[$key] ok\n",
            0
        ),
        "{err}"
    );
    assert!(err.is_empty(), "{err}");
}

#[test]
fn substitution_diagnostics_include_delimiter_and_original_alias_text() {
    let (_, err, code) = run("echo $(done)");
    assert_eq!(code, 127);
    assert!(err.contains("while looking for matching \x60)'"), "{err}");
    let (_, err, code) = run("shopt -s expand_aliases\nalias show='echo $(echo yes)'\nshow)");
    assert_eq!(code, 2);
    assert!(err.contains("\x60show)'"), "{err}");
}

#[test]
fn unquoted_parameter_words_accept_process_substitution() {
    let (out, err, code) = run(r#"unset v
cat ${v:-<(echo yes)}
echo "${v:-<(echo no)}"
v=set
cat ${v:+<(echo alt)}"#);
    assert_eq!((out.as_str(), code), ("yes\n<(echo no)\nalt\n", 0), "{err}");
}

#[test]
fn braced_hexadecimal_escapes_are_specific_to_ansi_c_quoting() {
    let (out, err, code) = run(r#"v='\x{41}'
printf '<%s> ' $'a\x{41}b' $'ab\x{}cd' $'\x{123446}z' $'\x{41Z' "${v@E}""#);
    assert_eq!(
        (out.as_str(), code),
        ("<aAb> <ab> <Fz> <AZ> <\\x{41}> ", 0),
        "{err}"
    );
}

#[test]
fn array_member_list_assignment_reports_a_runtime_error() {
    let (out, err, code) = run("a[1]=(one two)\necho \"$? reached\"");
    assert_eq!((out.as_str(), code), ("1 reached\n", 0), "{err}");
    assert!(
        err.contains("a[1]: cannot assign list to array member"),
        "{err}"
    );
}

#[test]
fn parameter_operators_on_background_pid_in_posix_mode() {
    let (out, err, code) = run("set -o posix\necho ${!?}");
    assert_eq!((out.as_str(), code), ("", 127), "{err}");
    assert!(err.contains("!: parameter not set"), "{err}");
    let (out, err, code) = run("set -o posix\n: & [[ ${!?} == \"$!\" ]] && echo yes\nwait");
    assert_eq!((out.as_str(), code), ("yes\n", 0), "{err}");
    assert_eq!(run("echo ${!?}").0, "azsh\n");
}

#[test]
fn invalid_coprocess_names_are_runtime_errors() {
    let (out, err, code) = run("coproc @ { :; }; echo \"$? reached\"");
    assert_eq!((out.as_str(), code), ("1 reached\n", 0), "{err}");
    assert!(err.contains("not a valid identifier"), "{err}");
}

#[test]
fn associative_declaration_operands_keep_spaces() {
    let (out, err, code) = run(r#"k="a b"; v="c d"
declare -A map=($k $v)
echo "${#map[@]} <${map[$k]}>""#);
    assert_eq!((out.as_str(), code), ("1 <c d>\n", 0), "{err}");
}

#[test]
fn unselected_defaults_leave_unclosed_quoted_substitutions_unevaluated() {
    let (out, err, code) = run(r#"v=present
echo "${v-'$('}"
echo "${v+'$('}"
echo "recovered $?"
echo "${v+'$(echo yes)'}""#);
    assert_eq!(
        (out.as_str(), code),
        ("present\nrecovered 1\n'yes'\n", 0),
        "{err}"
    );
    assert_eq!(err.lines().count(), 1);
    assert!(err.contains("command substitution:"), "{err}");
}

#[test]
fn here_documents_compare_logical_lines_and_keep_substitutions_separate() {
    let (out, err, status) = run(r#"key=done
cat <<TAG
first
T\
AG
cat <<-'	END'
	second
	END
cat <<E`echo marker`D
$key
E`echo marker`D
cat <<${key}
fourth
${key}
cat <<'TAG'
T\
AG
TAG
cat <<EOF && echo "$(
echo inner
)"
outer
EOF
echo "$(cat <<INNER)"
last
INNER
"#);
    assert_eq!(status, 0, "{err}");
    assert_eq!(
        out,
        "first\nsecond\ndone\nfourth\nT\\\nAG\nouter\ninner\nlast\n"
    );
    assert_eq!(err.lines().count(), 1, "{err}");
    assert!(
        err.contains("command substitution: 1 unterminated here-document"),
        "{err}"
    );
}

#[test]
fn missing_here_document_delimiters_warn_and_preserve_input() {
    let (out, err, status) = run("cat <<END\npayload\n");
    assert_eq!((out.as_str(), status), ("payload\n", 0));
    assert!(
        err.contains("line 2: warning: here-document at line 1 delimited by end-of-file"),
        "{err}"
    );

    let (out, err, status) = run("x=$(cat <<EOF\ncontent\nEOF )tail\necho \"$x\"");
    assert_eq!((out.as_str(), status), ("contenttail\n", 0));
    assert!(
        err.contains("line 3: warning: here-document at line 1"),
        "{err}"
    );

    let mut reader = Reader::new(b"cat <<END\npayload\n");
    reader.set_input_complete(false);
    assert!(reader.next_command(None).unwrap_err().incomplete);
    assert!(reader.warnings().is_empty());
    reader.set_input_complete(true);
    assert!(reader.next_command(None).unwrap().is_some());
    assert_eq!(reader.warnings().len(), 1);
}

#[test]
fn control_bytes_in_unquoted_array_and_positional_slices() {
    let (out, err, code) = run(r#"set -- $'x\001y\177z'
v=${*:1}
q="${*:1}"
a=("$@")
w=${a[*]:0}
printf '%s\n' "$v" "$q" "$w"
a=( [$'x\001y\177z']=v )"#);
    assert_eq!(out, "xyz\nx\x01y\x7fz\nxyz\n");
    assert_ne!(code, 0);
    assert!(err.contains("xy\x7fz: arithmetic syntax error"), "{err}");
}

#[test]
fn command_prefix_suppresses_posix_special_builtin_errors() {
    let (out, err, code) = run(r#"set -o posix
command eval '(' || echo eval
command . /missing-path-azsh-no-such-file || echo dot
command readonly bad-name || echo readonly
command shift -- 10 || echo shift
command builtin -- echo done"#);
    assert_eq!(
        (out.as_str(), code),
        ("eval\ndot\nreadonly\nshift\ndone\n", 0),
        "{err}"
    );
    assert!(err.contains("shift: 10: shift count out of range"));
}

#[test]
fn numeric_builtin_usage_errors_preserve_status_in_scripts() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .arg("--system-path")
        .env_clear()
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for name in ["exit", "return", "shift", "break", "continue"] {
        writeln!(
            input,
            "for i in once; do {name} 1 2; echo skipped; done\necho $?"
        )
        .unwrap();
    }
    drop(input);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"2\n2\n2\n2\n2\n");
    assert_eq!(
        String::from_utf8(out.stderr)
            .unwrap()
            .matches("too many arguments")
            .count(),
        5
    );

    let (out, err, code) = run(r#"f() { return invalid; echo skipped; }; f; echo $?"#);
    assert_eq!((out.as_str(), code), ("2\n", 0), "{err}");
}

#[test]
fn function_and_compound_commands_keep_distinct_diagnostic_lines() {
    let (out, err, code) = run(r#"shopt -s extdebug
f()
# body follows
{
    select $1 in ignored; do :; done
}
declare -F f
trap 'echo return:$LINENO' RETURN
f invalid"#);
    assert_eq!(out, "f 2 azsh\nreturn:4\n", "{err}");
    assert_eq!(code, 1);
    assert!(
        err.contains("line 4: `$1': not a valid identifier"),
        "{err}"
    );

    let (_, err, code) = run(r#"(set -o posix
break() { :; }
echo skipped)"#);
    assert_eq!(code, 2);
    assert!(
        err.contains("line 3: `break': is a special builtin"),
        "{err}"
    );

    let (_, err, _) = run(r#"(
for i in x; do :; done < /missing-path-azsh-no-such-file
:)"#);
    assert!(
        err.contains("line 3: /missing-path-azsh-no-such-file:"),
        "{err}"
    );
}

#[test]
fn nested_substitution_lines_follow_the_rendered_command_list() {
    let (out, err, code) = run(r#"echo "${ echo $LINENO;
for x in foo; do echo $(echo $LINENO); done
echo $LINENO; }"
a=$(echo $LINENO
echo $LINENO)
echo "$a"
echo "$(case x in x) echo $LINENO;; esac)""#);
    assert_eq!((out.as_str(), code), ("1\n3\n5\n5\n6\n8\n", 0), "{err}");
}

#[test]
fn coprocess_bindings_clean_up_even_when_readonly() {
    let (out, err, status) = run(r#"readonly worker=fixed worker_PID
coproc worker { :; }; echo status:$?; wait
echo "$worker"
declare -p worker_PID || echo removed
declare -n stream_PID=saved
coproc stream { :; }; wait
test -n "$saved" && echo retained
declare -p stream_PID || echo removed"#);
    assert_eq!(
        (out.as_str(), status),
        ("status:0\nfixed\nremoved\nretained\nremoved\n", 0),
        "{err}"
    );
    assert!(err.contains("worker: readonly variable"), "{err}");
    assert!(
        err.contains("worker: cannot unset: readonly variable"),
        "{err}"
    );
    assert!(!err.contains("worker_PID: readonly variable"), "{err}");

    let (out, err, status) = run("readonly worker; set -e; coproc worker { :; }; echo skipped");
    assert_eq!((out.as_str(), status), ("", 1), "{err}");
    assert!(err.contains("worker: readonly variable"), "{err}");
}

#[test]
fn invalid_nameref_assignments_identify_the_responsible_command() {
    let (_, err, _) = run(r#"declare -n ref
command exec {ref}>/dev/null
getopts x ref -h"#);
    assert!(err.contains("exec: `10': not a valid identifier"), "{err}");
    assert!(
        err.contains("getopts: `?': not a valid identifier"),
        "{err}"
    );
}
