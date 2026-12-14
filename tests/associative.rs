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

#[test]
fn command_and_alias_arrays_track_the_live_tables() {
    // The two names share a bucket in both tables. Array iteration
    // reverses the order of the underlying hash chain.
    let (out, err) = run(r#"hash -r
case $(declare -a) in *BASH_ALIASES*|*BASH_CMDS*) echo wrong-array-type;; esac
hash -p /a key15
hash -p /b key60
alias key15=/a key60=/b
echo "${!BASH_CMDS[@]} / ${!BASH_ALIASES[@]}"
BASH_CMDS[key60]+=b
BASH_ALIASES[key15]+=a
hash -t key60
alias key15
[[ -v BASH_CMDS[key15] && -v BASH_ALIASES[key60] ]] && echo set
unset "BASH_CMDS[key15]" "BASH_ALIASES[key60]"
echo "${BASH_CMDS[key15]} ${BASH_ALIASES[key60]}"
hash -d key60
unalias key15
declare -p BASH_CMDS BASH_ALIASES
hash -r
unalias -a
echo "${#BASH_CMDS[@]} ${#BASH_ALIASES[@]}""#);
    assert_eq!(
        out,
        "key15 key60 / key15 key60\n/bb\nalias key15='/aa'\nset\n/a /b\n\
        declare -A BASH_CMDS=([key15]=\"/a\" )\n\
        declare -A BASH_ALIASES=([key60]=\"/b\" )\n0 0\n"
    );
    assert_eq!(err, "");
}

#[test]
fn unsetting_a_shell_table_detaches_it_permanently() {
    let (out, err) = run(r#"unset BASH_CMDS BASH_ALIASES
declare -A BASH_CMDS BASH_ALIASES
BASH_CMDS[tmp]=/v
BASH_ALIASES[tmp]='a'
hash -t tmp 2>/dev/null || echo detached
alias tmp 2>/dev/null || echo detached
echo "${BASH_CMDS[tmp]} ${BASH_ALIASES[tmp]}""#);
    assert_eq!(out, "detached\ndetached\n/v a\n");
    assert_eq!(err, "");
}
