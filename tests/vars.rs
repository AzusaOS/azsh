//! Variables, arrays and parameter expansion, checked against bash.
//!
//! Each expected output was produced by bash 5.3 (`bash -c SCRIPT sh`)
//! with `PATH=/usr/bin:/bin` and `HOME=/home/test`.

use std::process::{Command, Stdio};

/// Runs `azsh -c script sh`; returns (stdout, stderr).
fn run(script: &str) -> (String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .args(["--system-path", "-c", script, "sh"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", "/home/test")
        .stdin(Stdio::null())
        .output()
        .expect("start azsh");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn check(script: &str, expected: &str) {
    let (out, err) = run(script);
    assert_eq!(out, expected, "script:\n{script}\nstderr:\n{err}");
}

#[test]
fn indexed_arrays() {
    check(
        r#"a=(x "y z" '')
echo ${#a[@]} "${a[1]}" "${a[-1]}x" "${a[-2]}"
for v in "${a[@]}"; do printf '[%s]' "$v"; done; echo
for v in ${a[@]}; do printf '[%s]' "$v"; done; echo
printf '<%s>' "p${a[@]}q"; echo
a[5]=five; echo "${!a[@]}"; unset 'a[1]'; echo "${!a[@]}"
a+=(six seven); echo "${!a[@]}" "${a[@]: -2}"
b=([3]=c [1]=a b); echo "${!b[@]}" "${b[*]}"
c=one; c[2]=three; echo "${c[@]}" "$c" "${c[0]}"
i=1; d=(10 20 30); echo "${d[i+1]}" "${d[$i]}" $((d[0]+d[2]))
d[-1]=last; echo "${d[@]}"
e=(); printf '<%s>' "${e[@]}"; echo "|${#e[@]}|"
x=(a b c d e); echo "${x[@]:1:2}" "${x[*]:3}" "${x[@]: -2:1}"
IFS=,; echo "${x[*]}"; y="${x[*]}"; echo "$y"
"#,
        r#"3 y z x y z
[x][y z][]
[x][y][z]
<px><y z><q>
0 1 2 5
0 2 5
0 2 5 6 7 six seven
1 2 3 a b c
one three one one
30 20 40
10 20 last
<>|0|
b c d e d
a,b,c,d,e
a,b,c,d,e
"#,
    );
}

#[test]
fn associative_arrays() {
    check(
        r#"declare -A m=([a]=1 [b]=2 [zz]=3 [hello]=x ["x y"]=4)
echo "${!m[@]}"
echo "${m[@]}"
k="x y"; echo "${m[$k]}" "${m[hello]}" ${#m[@]}
m[new]=n; m+=([b]=B [c]=C); unset 'm[a]'
declare -p m
declare -A n; n=(k1 v1 k2 v2); echo "${n[k2]}"
declare -A c; (( c[x]++ )); (( c[x] += 5 )); echo "${c[x]}"
"#,
        r#"hello b a zz x y
x 2 1 3 4
4 x 5
declare -A m=([hello]="x" [c]="C" [b]="B" [zz]="3" [new]="n" ["x y"]="4" )
v2
6
"#,
    );
}

#[test]
fn declare_print() {
    check(
        r#"a=(x "y z"); b=1; declare -A m=([k]=v)
declare -p a b m
x=$'a\nb"$`\\'; declare -p x
c='it'"'"'s'; declare -p c
declare -ix y=3; declare -p y
declare -arx three=(1); declare -p three
declare -n r=b; declare -p r
declare -a d=(1 2 3); declare -p d
declare -l lw=HeLLo; declare -u up=hello; echo $lw $up; lw+=ABC; echo $lw
declare -i n; n=010; echo $n; n=0x10; echo $n; n=2*3; echo $n; n+=4; echo $n
declare -ai ia=(1 2); ia[0]+=5; ia+=(4*2); echo ${ia[@]}
declare | grep -E '^(a|b|m)='
set | grep -E '^(a|b|m)='
"#,
        r#"declare -a a=([0]="x" [1]="y z")
declare -- b="1"
declare -A m=([k]="v" )
declare -- x=$'a\nb"$`\\'
declare -- c="it's"
declare -ix y="3"
declare -arx three=([0]="1")
declare -n r="b"
declare -a d=([0]="1" [1]="2" [2]="3")
hello HELLO
helloabc
8
16
6
10
6 2 8
a=([0]="x" [1]="y z")
b=1
m=([k]="v" )
a=([0]="x" [1]="y z")
b=1
m=([k]="v" )
"#,
    );
}

#[test]
fn locals_and_scopes() {
    check(
        r#"y="p  q"
f() { local x=$y; echo "[$x]"; local arr=(1 2) z; arr+=(3); echo ${arr[@]} ${#arr[@]}; declare -g G=glob; declare L=loc; local -a q=(1 2); declare -p q; }
f; echo "$G" "${L-unset}" "${arr-unset}"
v=outer; g() { local v; echo "[${v-unset}]"; v=in; h; }; h() { echo "h:$v"; }; g; echo $v
r() { local -n out=$1; out=(a b c); }; r res; echo "${res[@]}"
"#,
        r#"[p  q]
1 2 3 3
declare -a q=([0]="1" [1]="2")
glob unset unset
[unset]
h:in
outer
a b c
"#,
    );
}

#[test]
fn param_operators() {
    check(
        r#"s=abcdef
echo "${s:2}" "${s: -2}" "${s:1:-2}" "${s:(-3):2}" "${s:7}x" "${s:2+1:1}"
echo "${s/c/X}" "${s//[ace]/_}" "${s/#ab/Z}" "${s/%ef/Z}" "${s/c}" "${s//}" "${s/#/P}" "${s/%/S}"
t="a.b.c"; r='&'; echo "${t//./&}" "${t//./\&}" "${t//./<&>}" "${t//./$r}" "${t//./"&"}"
echo "${s^}" "${s^^}" "${s^^[ace]}" "${s,,}" "${s^[b]}"
S=ABC; echo "${S,}" "${S,,}" "${S~}" "${S~~}"
a=(one two three); echo "${a[@]^}" "${a[*]/o/0}" "${a[@]#t}" "${#a[@]}" "${#a[1]}"
foo1=1 foo2=2; echo "${!foo*}" "${!foo@}" "${!a[@]}"
n=s; echo "${!n}" "${!n:1:2}"
set -- p1 p2 p3; echo ${#@} ${#*} ${!#} "${@: -1}" "${@:2}" "${@:0:1}"
u=; echo "[${u:-d}]" "[${u-d}]" "[${nope:+x}]" "[${s:+x}]"
e='a\tb\x41é'; echo "${e@E}"
q="it's"; echo "${q@Q}" "${a[@]@Q}"
w='hello world'; echo "${w@U}" "${w@u}" "${w@L}"
declare -i iv=3; echo "${iv@a}" "${a@a}" "${iv@A}" "${w@A}" "${a[@]@A}"
declare -A m=([k]=v); echo "${a[@]@K}" "${m[@]@K}" "${a[@]@k}"
"#,
        r#"cdef ef bcd de x d
abXdef _b_d_f Zcdef abcdZ abdef abcdef Pabcdef abcdefS
a.b.c a&b&c a<.>b<.>c a.b.c a&b&c
Abcdef ABCDEF AbCdEf abcdef abcdef
aBC abc aBC abc
One Two Three 0ne tw0 three one wo hree 3 3
foo1 foo2 foo1 foo2 0 1 2
abcdef bc
3 3 p3 p3 p2 p3 sh
[d] [] [] [x]
a	bAé
'it'\''s' 'one' 'two' 'three'
HELLO WORLD Hello world hello world
i a declare -i iv='3' w='hello world' declare -a a=([0]="one" [1]="two" [2]="three")
0 "one" 1 "two" 2 "three" k "v"  0 one 1 two 2 three
"#,
    );
}

#[test]
fn special_vars() {
    check(
        r#"RANDOM=42; echo $RANDOM $RANDOM $RANDOM
f() { echo "${FUNCNAME[@]}|${#BASH_LINENO[@]}"; }
g() { f; }
g; echo "[${FUNCNAME[@]}]"
echo $LINENO
echo ${#BASH_VERSINFO[@]} ${BASH_VERSINFO[0]}
SECONDS=100; echo $SECONDS
echo $(( BASHPID > 0 )) $(( EPOCHSECONDS > 1600000000 ))
[[ $EPOCHREALTIME == *.?????? ]] && echo realtime
echo a b; echo $_
unset RANDOM; RANDOM=5; echo $RANDOM
"#,
        r#"17772 26794 1435
f g|2
[]
5
6 5
100
1 1
realtime
a b
b
5
"#,
    );
}

#[test]
fn builtins_let_unset_read_mapfile() {
    check(
        r#"let 'z = 3 * 4' z++; echo $z $?; let 0; echo $?
read -a ra <<< "  one two   three "; echo ${#ra[@]} "${ra[2]}"
mapfile -t lines <<< $'l1\nl2\nl3'; echo ${#lines[@]} "${lines[1]}"
printf 'a\nb\nc\nd\n' | { mapfile -n 2 -s 1 m; printf '<%s>' "${m[@]}"; echo ${#m[@]}; }
printf 'x:y:z' | { readarray -d : -t m2; echo "${m2[1]}" ${#m2[@]}; }
mapfile -O 3 -t lines <<< 'four'; echo "${!lines[@]}"
w=(1 2 3); unset 'w[@]'; echo "${#w[@]}"; declare -p w
g() { echo func; }; unset g; g 2>/dev/null || echo gone
x=1; declare -n ref=x; unset -n ref; echo "$x ${ref-unref}"
declare -n ref2=x; unset ref2; echo "${x-xunset}"
"#,
        r#"13 0
1
3 three
3 l2
<b
><c
>2
y 3
0 1 2 3
0
declare -a w=()
gone
1 unref
xunset
"#,
    );
}

#[test]
fn tilde_in_assignments() {
    check(
        r#"HOME=/h; x=~/a:~/b:c~; echo $x
y=~; echo $y; export z=a:~/q; echo $z
cd /tmp; cd /; echo ~- ~+
"#,
        r#"/h/a:/h/b:c~
/h
a:/h/q
/tmp /
"#,
    );
}

#[test]
fn declare_compound_and_attrs() {
    check(
        r#"declare x="(a b)"; declare -p x; v="(c d)"; declare y=$v; declare -p y; declare -a z="(e f)"; declare -p z
f() { local w="(g h)"; declare -p w; local -; local s=$v; echo "$s"; }; f
export q="(1 2)"; declare -p q
export E1=1 E2; export -p | grep -E 'E[12]'
readonly R1=x; readonly -p | grep R1
fn1() { :; }; fn2() { :; }; declare -F | grep fn; declare -F fn1
declare -i ii; s=7; ii=s+1; echo $ii; ii=abc; echo $ii
declare -A as; declare -a as 2>/dev/null; echo $?
declare -a ix=(1); declare -A ix 2>/dev/null; echo $?
declare -i n=5; declare +i n; n=1+1; echo $n
"#,
        r#"declare -- x="(a b)"
declare -- y="(c d)"
declare -a z=([0]="e" [1]="f")
declare -- w="(g h)"
(c d)
declare -x q="(1 2)"
declare -x E1="1"
declare -x E2
declare -r R1="x"
declare -f fn1
declare -f fn2
fn1
8
0
1
1
1+1
"#,
    );
}

#[test]
fn test_v_and_trace() {
    check(
        r#"a=(1 2); [[ -v a[1] ]] && echo v1; [[ -v a[5] ]] || echo nv5; [[ -v a ]] && echo va; [ -v a ] && echo tv; [[ -v nope ]] || echo nope
declare -A m=([k]=1); [[ -v m[k] ]] && echo mk; [[ -v m[z] ]] || echo nmz
declare -n nr=a; [[ -R nr ]] && echo isref
{ set -x; arr=(1 'x y'); k=v; arr[3]=x; m[k]+=2; set +x; } 2>&1
"#,
        r#"v1
nv5
va
tv
nope
mk
nmz
isref
+ arr=(1 'x y')
+ k=v
+ arr[3]=x
+ m[k]+=2
+ set +x
"#,
    );
}

#[test]
fn integrations() {
    check(
        r#"false | true | (exit 3); echo "${PIPESTATUS[@]}" ${#PIPESTATUS[@]}
[[ ab =~ (a)(x)? ]]; declare -p BASH_REMATCH; echo "${BASH_REMATCH[1]}"; [[ ab =~ z ]]; declare -p BASH_REMATCH
f() { local a=(1 2); echo "${a[@]:1}" "${x//a/b}" "${!r}" "${m[k]:-d}"; b+=(3) c[1]=x; }
type f; declare -F f
"#,
        r#"1 0 3 3
declare -a BASH_REMATCH=([0]="a" [1]="a" [2]="")
a
declare -a BASH_REMATCH=()
f is a function
f () 
{ 
    local a=(1 2);
    echo "${a[@]:1}" "${x//a/b}" "${!r}" "${m[k]:-d}";
    b+=(3) c[1]=x
}
f
"#,
    );
}

#[test]
fn nameref_command_prefix_shadows_the_target() {
    let script = r#"
v=one
declare -n ref=v
ref=two other=$ref eval 'echo "$ref $v $other"; declare -p ref v'
declare -p ref v
ref=three /usr/bin/printenv v
echo "$v"
a=(one two)
declare -n elem='a[1]'
elem=temp eval 'echo "$elem ${a[*]}"'
echo "$elem ${a[*]}"
"#;
    assert_eq!(
        run(script),
        (
            r#"two two two
declare -n ref="v"
declare -x v="two"
declare -n ref="v"
declare -- v="one"
three
one
temp one two
two one two
"#
            .into(),
            String::new()
        )
    );
}

#[test]
fn removing_nameref_applies_the_assignment_first() {
    let script = r#"
v=one
declare -n ref=v
declare +n ref=other
echo "$ref $v"
declare -n ref=v
declare +n ref+=two
echo "$ref $v"
declare -n ref=v
declare +n -i ref=2+5
echo "$ref $v"
declare -n ref=v
readonly v
declare +n ref=bad 2>/dev/null
echo "$? $ref $v"
"#;
    assert_eq!(
        run(script),
        ("v other\nv othertwo\nv 7\n1 7 7\n".into(), String::new())
    );
}

#[test]
fn nameref_for_rebinds_without_mutating_the_old_target() {
    let script = r#"
readonly first=one
second=two
declare -n ref=first
for ref in first second; do echo "$ref"; done
declare -p ref first second
for ref in /; do echo unexpected; done 2>/dev/null
echo "$? $ref"
"#;
    assert_eq!(
        run(script),
        (
            r#"one
two
declare -n ref="second"
declare -r first="one"
declare -- second="two"
1 two
"#
            .into(),
            String::new()
        )
    );
}

#[test]
fn declaration_preserves_existing_values_and_rejects_invalid_attributes() {
    let script = r#"
x=old
declare -A x
echo "${x[0]}"
declare +A x 2>/dev/null
echo "$? ${x[0]}"
declare -n x=y 2>/dev/null
echo "$? ${x[0]}"
declare -n 'r[1]=x' 2>/dev/null
echo "$?"
bad=/
declare -n bad 2>/dev/null
echo "$? $bad"
declare -n link=foo
declare -n link+=bar
declare -p link
"#;
    assert_eq!(
        run(script),
        (
            "old\n1 old\n1 old\n1\n1 /\ndeclare -n link=\"foobar\"\n".into(),
            String::new()
        )
    );
}

#[test]
fn posixly_correct_activates_and_restores_posix_mode() {
    let script = r#"
show() { shopt -oq posix; echo "$? [${POSIXLY_CORRECT-unset}]"; }
show
POSIXLY_CORRECT=temp show
show
POSIXLY_CORRECT=custom
show
x=2
x+=5 eval :
echo "$x"
unset POSIXLY_CORRECT
show
POSIXLY_CORRECT=
show
set +o posix
show
"#;
    assert_eq!(
        run(script),
        (
            "1 [unset]\n0 [temp]\n1 [unset]\n0 [custom]\n25\n1 [unset]\n0 []\n1 [unset]\n".into(),
            String::new()
        )
    );
    let out = Command::new(env!("CARGO_BIN_EXE_azsh"))
        .args([
            "--system-path",
            "-c",
            r#"shopt -oq posix; echo "$? $POSIXLY_CORRECT""#,
        ])
        .env_clear()
        .env("POSIXLY_CORRECT", "inherited")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"0 inherited\n");
    assert_eq!(out.stderr, b"");
}

#[test]
fn namerefs_expand_element_subscripts_when_used() {
    let script = r#"
a=(1 2 3)
i=1
declare -n r="a[i]"
r=7
((r+=2))
echo "${a[*]} $r"
unset r
echo "${a[*]}"
declare -n other='a[$i]'
i=2
other+=x
echo "${a[*]} $other"
declare -A m=([k]=1)
k=k
declare -n ref='m[$k]'
ref+=2
echo "${m[k]} $ref"
"#;
    assert_eq!(
        run(script),
        ("1 9 3 9\n1 3\n1 3x 3x\n12 12\n".into(), String::new())
    );
}

#[test]
fn invalid_array_assignment_does_not_discard_following_lines() {
    let script = r#"b=(x y); b[]=bcde; echo skipped
echo next $? ${b[*]}
b[*]=foo
echo next $? ${b[*]}
d=([0]=abc [1]=test [*]=last)
echo next $? ${d[*]}"#;
    let (stdout, stderr) = run(script);
    assert_eq!(stdout, "next 1 x y\nnext 1 x y\nnext 1 abc test\n");
    assert_eq!(
        stderr,
        "sh: line 1: b[]: bad array subscript\n\
         sh: line 3: b[*]: bad array subscript\n\
         sh: line 5: [*]=last: cannot assign to non-numeric index\n"
    );
}

#[test]
fn associative_pairs_keep_each_word_and_literal_pattern() {
    let script = r#"
key='one two'
value='three four five'
declare -A d=($key $value * star ? question)
echo "${#d[@]}" "${d[$key]}" "${d['*']}" "${d['?']}"
d=($key $value k [x]=1)
echo "${#d[@]}" "${d[$key]}" "${d[k]}"
declare d='(a aa b bb)'
echo "${d[a]} ${d[b]}"
"#;
    assert_eq!(
        run(script),
        (
            "3 three four five star question\n2 three four five [x]=1\naa bb\n".into(),
            String::new()
        )
    );
}

#[test]
fn function_export_rejects_equals_and_slash_but_processes_other_names() {
    let script = r#"function a/b { :; }; function foo=bar { :; }; function a.b { :; }
export -f a/b a.b foo=bar
echo "$?"
declare -Fx"#;
    let (stdout, stderr) = run(script);
    assert_eq!(stdout, "1\ndeclare -fx a.b\n");
    assert_eq!(
        stderr,
        "sh: line 2: export: a/b: cannot export\nsh: line 2: export: foo=bar: cannot export\n"
    );
}

#[test]
fn invalid_nameref_assignment_keeps_arithmetic_value_and_protects_readonly() {
    let script = r#"declare -n r
((r=2))
echo "$?"
declare -p r
declare -r x=y
declare -n x
declare -p x"#;
    let (stdout, stderr) = run(script);
    assert_eq!(stdout, "0\ndeclare -n r\ndeclare -r x=\"y\"\n");
    assert_eq!(
        stderr,
        "sh: line 2: ((: `2': not a valid identifier\nsh: line 6: declare: x: readonly variable\n"
    );
}

#[test]
fn quoted_subscripts_and_associative_expansion_option() {
    let script = r#"declare -a a
declare 'a["2"]=first'
declare -p a
let 'a["2"]=5'
declare -p a
shopt -s assoc_expand_once
declare 'a["2"]=second'
declare -p a
( let 'a["2"]=7'; echo skipped ) 2>/dev/null
echo "$?"
declare -A m
k=key
let 'm[$k]=8'
echo "${m['$k']}" "#;
    assert_eq!(
        run(script),
        (
            "declare -a a=([2]=\"first\")\ndeclare -a a=([2]=\"5\")\ndeclare -a a=([2]=\"second\")\n1\n8\n".into(),
            String::new()
        )
    );
}

#[test]
fn readonly_and_export_distinguish_literal_values_from_array_lists() {
    let script = r#"a=(before)
b=(before)
c=(before)
readonly 'a=(one)'
export 'b=(two)'
readonly -a 'c=(three)'
declare -p a b c
f() { readonly -a a=(four); }
f
readonly -a 'a=(five)'"#;
    let (out, err) = run(script);
    assert_eq!(
        out,
        "declare -ar a=([0]=\"(one)\")\ndeclare -ax b=([0]=\"(two)\")\ndeclare -ar c=([0]=\"three\")\n"
    );
    assert_eq!(
        err,
        "sh: line 8: f: a: readonly variable\nsh: line 10: readonly: a: readonly variable\n"
    );
}

#[test]
fn local_declaration_inherits_the_current_function_prefix() {
    check(
        r#"a=outside
f() { local -i a; a+=3; echo "$a"; }
a=4 f
echo "$a"
f
echo "$a""#,
        "7\noutside\n3\noutside\n",
    );
}

#[test]
fn unset_distinguishes_literal_keys_references_and_protected_arrays() {
    let script = r#"declare -A x=([a]=1 [b]=2 [@]=at [*]=star)
unset 'x[@]'
echo "${#x[@]}"
unset 'x[*]'
k=b
unset 'x[$k]'
unset -n x
declare -p x
declare -n r
X=data
echo "${r=X} $r"
unset -v BASH_LINENO BASH_SOURCE"#;
    let (out, err) = run(script);
    assert_eq!(out, "3\ndeclare -A x=([a]=\"1\" )\nX data\n");
    assert_eq!(
        err,
        "sh: line 12: unset: BASH_LINENO: cannot unset\nsh: line 12: unset: BASH_SOURCE: cannot unset\n"
    );
}

#[test]
fn function_declaration_and_variable_builtin_errors() {
    let script = r#"f(){ :; }
readonly -f f
declare -f +r f
declare -f -a f
declare -fi f
declare -f g=bad
unset /bin/sh
unset -fv v
declare -a a
unset 'a[-2]'
readonly -n a
mapfile ''"#;
    let (out, err) = run(script);
    assert!(out.is_empty());
    assert_eq!(
        err,
        "sh: line 3: declare: f: readonly function\n\
         sh: line 4: declare: -a: invalid option\n\
         sh: line 5: declare: -i: invalid option\n\
         sh: line 6: declare: cannot use `-f' to make functions\n\
         sh: line 8: unset: cannot simultaneously unset a function and a variable\n\
         sh: line 10: unset: [-2]: bad array subscript\n\
         sh: line 12: mapfile: empty array variable name\n"
    );
}

#[test]
fn array_expansion_options_are_aliases_for_builtin_destinations() {
    let script = r#"shopt -s array_expand_once
shopt -p array_expand_once assoc_expand_once
declare -A m
k=key
printf -v 'm[$k]' fmt
read 'm[$k]' <<< read
echo "${m['$k']}"
x=']'
printf -v m[$x] bracket
echo "${m[$x]}"
i=2
declare 'a[$i]=ok'
echo "${a[2]}"
( test -v 'a[$i]'; echo skipped ) 2>/dev/null
echo "$?"
[[ -v 'a[$i]' ]]
echo "$?"
shopt -u assoc_expand_once
shopt -p array_expand_once assoc_expand_once
test -v 'a[$i]'
echo "$?""#;
    assert_eq!(
        run(script),
        (
            "shopt -s array_expand_once\nshopt -s assoc_expand_once\nread\nbracket\nok\n1\n0\nshopt -u array_expand_once\nshopt -u assoc_expand_once\n0\n".into(),
            String::new()
        )
    );
}

#[test]
fn wait_accepts_indexed_and_associative_pid_destinations() {
    let script = r#"a=(left middle right)
i=1
: & p=$!
wait -p 'a[i++]' "$p"
echo "$? $i ${a[0]} ${a[2]} $((a[1]==p))"
declare -A m
k=key
: & p=$!
wait -p 'm[$k]' "$p"
echo "$? $((m[key]==p))"
"#;
    assert_eq!(
        run(script),
        ("0 2 left right 1\n0 1\n".into(), String::new())
    );
}

#[test]
fn posix_errors_on_direct_special_builtins() {
    for cmd in [
        "export bad-name",
        "readonly bad-name",
        "unset -v bad-name",
        "unset -v BASH_SOURCE",
    ] {
        let (out, err) = run(&format!(
            "set -o posix; command {cmd}; echo after; {cmd}; echo skipped"
        ));
        assert_eq!(out, "after\n", "{cmd}: {err}");
        assert_eq!(err.lines().count(), 2, "{cmd}: {err}");
    }
}

#[test]
fn deferred_array_declarations_and_parenthesized_integer_values() {
    let script = r#"x=(foo bar 'a b')
declare -a y='("${x[@]}" "$(echo four)")'
declare -p y
declare -i n
n=(4*3)/2
echo "$n"
echo "${unset-'"'hey}" "${unset-'"hey'}"
"#;
    assert_eq!(
        run(script),
        (
            "declare -a y=([0]=\"foo\" [1]=\"bar\" [2]=\"a b\" [3]=\"four\")\n6\n''hey 'hey'\n"
                .into(),
            String::new()
        )
    );
}

#[test]
fn nested_double_quotes_in_an_array_subscript_allow_brace_expansion() {
    let script = r#"a=(zero one two three)
printf '<%s>\n' "pre${a["{1..3}"]}post"
printf '<%s>\n' "${a["{2,0}"]}"
declare -A d=([x]=left [y]=right)
echo "${d["{x,y}"]}"
"#;
    assert_eq!(
        run(script),
        (
            "<preonepost>\n<pretwopost>\n<prethreepost>\n<two>\n<zero>\nleft right\n".into(),
            String::new()
        )
    );
}

#[test]
fn arithmetic_accepts_brackets_and_apostrophes_in_associative_keys() {
    let script = r#"declare -A d
for k in '[' ']' "80's"; do
    (( d[$k]++ ))
    echo "${d[$k]}"
done
d=()
echo ${d[@]:=foo}
declare -p d
"#;
    assert_eq!(
        run(script),
        (
            "1\n1\n1\nfoo\ndeclare -A d=([\"@\"]=\"foo\" )\n".into(),
            String::new()
        )
    );
}

#[test]
fn indexed_subscripts_differ_from_associative_keys() {
    let script = r#"a=(x)
echo ${#a[-2]}; echo skipped
echo next
echo ${a['1']}; echo skipped"#;
    let (out, err) = run(script);
    assert_eq!(out, "next\n");
    assert_eq!(
        err,
        "sh: line 2: [-2]: bad array subscript\nsh: line 4: '1': arithmetic syntax error: operand expected (error token is \"'1'\")\n"
    );
}

#[test]
fn localizing_a_reference_checks_its_target_and_inherits_function_prefixes() {
    let script = r#"readonly x=global
f(){ local -n r=x; local r=local; echo "$? $r $x"; }
f
y=global
g(){ local -n r=y; local r+=plus; echo "$r $y"; }
y=temp g
echo "$y""#;
    assert_eq!(
        run(script),
        (
            "1 global global\ntempplus tempplus\nglobal\n".into(),
            "sh: line 2: local: x: readonly variable\n".into()
        )
    );
}

#[test]
fn global_declaration_follows_the_global_chain_through_shadowed_bindings() {
    let script = r#"x=global
declare -n link=x ref=link
inner(){ local x=inner link=other; declare -g ref=updated; echo "$x $link"; }
outer(){ local x=outer; inner; echo "$x"; }
outer
echo "$x $link""#;
    assert_eq!(
        run(script),
        (
            "inner other\nouter\nupdated updated\n".into(),
            String::new()
        )
    );
}

#[test]
fn global_integer_and_array_declarations_evaluate_inputs_with_local_bindings() {
    let script = r#"x=1
a=(before)
b=g
f(){
    local x=2 a=3 b=l
    declare -gi x=x+++3
    declare -gai a=([a]=a+1)
    declare -gi b[2]=2+3
    echo "$x $a"
    declare -p b
}
f
declare -p x a b"#;
    assert_eq!(
        run(script),
        (
            "3 3\ndeclare -a b=([0]=\"l\" [2]=\"2+3\")\ndeclare -i x=\"5\"\ndeclare -ai a=([3]=\"4\")\ndeclare -ai b=([0]=\"g\")\n".into(),
            String::new()
        )
    );
}

#[test]
fn inherited_locals_keep_attributes_and_print_only_in_their_own_scope() {
    let script = r#"declare -i n=4
inner(){
    local -p n
    echo status=$?
    local -I n+=2+3
    local -p n
}
outer(){ local -I n; inner; local -p n; }
outer
declare -p n"#;
    let (out, err) = run(script);
    assert_eq!(err, "sh: line 3: local: n: not found\n");
    assert_eq!(
        out,
        "status=1\ndeclare -i n=\"9\"\ndeclare -i n=\"4\"\ndeclare -i n=\"4\"\n"
    );
}

#[test]
fn exported_outer_values_remain_in_the_child_environment() {
    let script = r#"export v=global
f(){
    local v
    declare -p v
    printenv v
    unset v
    declare -p v
    printenv v
}
f
v=temporary f"#;
    check(
        script,
        "declare -x v\nglobal\ndeclare -- v\nglobal\ndeclare -x v=\"temporary\"\ntemporary\ndeclare -x v\nglobal\n",
    );
}

#[test]
fn prefixed_declarations_save_the_caller_binding_once() {
    let script = r#"v=outside
f(){
    v=first v=second typeset -r v
    declare -p v
}
f
declare -p v
v=call f
declare -p v
v=print declare -p v
declare -p v
v=global declare -r v
declare -p v"#;
    check(
        script,
        r#"declare -rx v="second"
declare -- v="outside"
declare -rx v="second"
declare -- v="outside"
declare -x v="print"
declare -- v="outside"
declare -rx v="global"
"#,
    );
}

#[test]
fn unset_of_a_function_prefix_leaves_the_caller_local_in_place() {
    let script = r#"x=global
inner(){ unset x; declare -p x; }
outer(){ local x=caller; x=temporary inner; local -p x; }
outer
declare -p x"#;
    check(
        script,
        "declare -- x=\"caller\"\ndeclare -- x=\"caller\"\ndeclare -- x=\"global\"\n",
    );
}

#[test]
fn localizing_a_function_prefix_allows_updates_to_its_hidden_global() {
    let script = r#"x=global
f(){ local x; declare -g x=updated; declare -p x; }
x=temporary f
declare -p x"#;
    check(
        script,
        "declare -x x=\"temporary\"\ndeclare -- x=\"updated\"\n",
    );
}

#[test]
fn posix_special_builtin_prefix_exports_the_current_binding() {
    let script = r#"set -o posix
v=outside
f(){ local v; v=inside :; declare -p v; }
f
declare -p v"#;
    check(
        script,
        "declare -x v=\"inside\"\ndeclare -- v=\"outside\"\n",
    );
}

#[test]
fn associative_conversion_retains_key_order_across_compound_replacements() {
    let script = r#"x=before
declare -A x=([one]=1 [zero]=0)
echo "${!x[@]}"
x=([one]=one [zero]=zero)
echo "${!x[@]}"
unset x
declare -A x=([one]=one [zero]=zero)
echo "${!x[@]}""#;
    check(script, "zero one\nzero one\none zero\n");
}

#[test]
fn readonly_global_rejects_both_stages_of_a_local_compound_declaration() {
    let script = r#"readonly x=value
f(){
    :
    local x=(a b)
    echo "$? $x"
}
f"#;
    let (out, err) = run(script);
    assert_eq!(out, "1 value\n");
    assert_eq!(
        err,
        "sh: line 4: x: readonly variable\nsh: line 4: local: x: readonly variable\n"
    );
}
