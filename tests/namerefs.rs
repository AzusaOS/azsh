//! Bash name references across scopes and declaration forms.
use std::process::Command;

fn run(script: &str) -> (String, String) {
    let result = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .env_clear()
        .args(["--system-path", "-c", script, "test"])
        .output()
        .unwrap();
    (
        String::from_utf8(result.stdout).unwrap(),
        String::from_utf8(result.stderr).unwrap(),
    )
}

#[test]
fn a_local_self_reference_reaches_the_global_binding() {
    let (out, err) = run(r#"x=global
inner() { local -n x=x; x+=plus; echo "$x"; declare -p x; }
outer() { local x=outer; inner; echo "$x"; }
outer; echo "$x""#);
    assert_eq!(out, "globalplus\ndeclare -n x=\"x\"\nouter\nglobalplus\n");
    assert_eq!(err.matches("circular name reference").count(), 3, "{err}");
    assert_eq!(err.matches("maximum nameref depth").count(), 1);
}

#[test]
fn declarations_through_a_name_reference_respect_scope() {
    let (out, err) = run(r#"var=old; declare -n ref=dest
f() {
    declare -n ref=var
    declare ref=(local)
    declare -g ref=(global)
    echo "$var $ref"
}
f; echo "$var $dest""#);
    assert_eq!(out, "local local\nold global\n", "{err}");
    assert_eq!(err, "");
}

#[test]
fn subscripted_declaration_replaces_reference() {
    let (out, err) = run("declare -n link=data; declare -a link[1]=new; declare -p link");
    assert_eq!(out, "declare -a link=([1]=\"new\")\n");
    assert!(err.contains("link: removing nameref attribute"));
}
