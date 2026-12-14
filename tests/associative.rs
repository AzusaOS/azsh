//! Associative array keys, transformations and shell-managed tables.

use std::process::Command;

fn run(script: &str) -> (String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .env_clear()
        .env("PATH", "/bin:/usr/bin")
        .args(["--system-path", "-c", script, "sh"])
        .output()
        .unwrap();
    (
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

#[test]
fn associative_keys_handle_substitutions_and_leading_tildes() {
    let (out, err) = run(r#"HOME=/example
declare -A a=([~/first]=one [$(echo ])]=right)
a[$(echo ])]+=bracket
a[~/second]=two
a["~/quoted"]=literal
echo "${a[~/first]}" "${a[/example/second]}" "${a["~/quoted"]}" "${a[\]]}""#);
    assert_eq!(out, "one two literal rightbracket\n");
    assert_eq!(err, "");
}

#[test]
fn declared_subscripts_are_validated_after_expansion() {
    let (out, err) = run(r#"declare -A a
k='foo[bar'
declare a["$k"]=bad
shopt -s assoc_expand_once
declare a["$k"]=allowed
k='x]y'
declare a["$k"]=bad
echo "${a[@]}""#);
    assert_eq!(out, "allowed\n");
    assert!(
        err.contains("`a[foo[bar]=bad': not a valid identifier"),
        "{err}"
    );
    assert!(
        err.contains("`a[x]y]=bad': not a valid identifier"),
        "{err}"
    );
}

#[test]
fn empty_subscript_length_errors_and_k_transform_word_boundaries() {
    let (out, err) = run(r#"declare -A a
echo "${#a[$missing]}"
a['two words']='value here'
echo "${#a[$missing]}"; echo skipped
echo "$?"
IFS=,
printf '<%s>\n' "${a[*]@k}" "${a[@]@k}"
readonly a
declare a+=([x]=y)"#);
    assert_eq!(
        out,
        "0\n1\n<two words,value here>\n<two words>\n<value here>\n"
    );
    assert_eq!(
        err,
        "sh: line 4: [$missing]: bad array subscript\nsh: line 9: a: readonly variable\n"
    );
}
