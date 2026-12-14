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

#[test]
fn names_for_all_elements_expand_with_array_semantics() {
    let (out, err) = run(r#"set -u
declare -n elements='items[@]' joined='items[*]'
: "$elements" "$joined"
items=(first "two words")
printf '[%s]' "$elements"
printf '(%s)' "$joined"
echo "${#elements}""#);
    assert_eq!(out, "[first][two words](first two words)2\n", "{err}");
    assert_eq!(err, "");
    let (_, err) = run("set -u; a=(); i=0; declare -n ref='a[i]'; echo \"$ref\"");
    assert!(err.contains("ref: unbound variable"), "{err}");
}

#[test]
fn elements_cannot_be_used_as_array_destinations() {
    let (out, err) = run(r#"declare -n ref='items[0]'
read -a ref <<< input
mapfile ref <<< input
ref=(one two)
declare -p ref
coproc ref { :; }; wait
declare -p ref 2>/dev/null || echo cleared
declare -p 'items[0]' 2>/dev/null || echo missing"#);
    assert_eq!(
        out, "declare -n ref=\"items[0]\"\ncleared\nmissing\n",
        "{err}"
    );
    assert_eq!(err.matches("not a valid identifier").count(), 4, "{err}");
    assert!(err.contains("line 6: `items[0]'"), "{err}");
}

#[test]
fn reference_attribute_transitions() {
    let (out, err) = run(r#"declare -i num=7
declare -n num=other
declare -p num
declare -in bad=other; echo $?
declare -rn empty
declare +n empty; declare -p empty
f() { local -n link; declare link=123; declare -p link; }
f
declare -n words=(one two); declare -p words"#);
    assert_eq!(
        out,
        "declare -n num=\"other\"\n1\ndeclare -r empty\ndeclare -n link\ndeclare -a words=([0]=\"one\" [1]=\"two\")\n",
        "{err}"
    );
    assert!(
        err.contains("invalid variable name for name reference"),
        "{err}"
    );
    assert!(
        err.contains("reference variable cannot be an array"),
        "{err}"
    );
}
