# Locals and the temporary environment, declare -g under a local, local -I,
# unset locals, array elements before commands, assoc key quoting.
fff4() { typeset i=0 x; x="${x-10}"; echo "|$i|$x|"; declare -p x; }
fff5() { z=y typeset z; echo "|$z|"; declare -p z; }
x=12 fff4
fff5
z=42 fff5
f6() { local v; declare -p v; v=2; }
v=1 f6; declare -p v
f7() { v=3 local v; declare -p v; }
f7; v=5 f7
f() { local -a v; local -a w; g; echo "f: ${v[@]}, ${w[@]}"; }
g() { aux=v; declare -ga "$aux=( asdf fdsa )"; declare -ga w=( asdf fdsa ); echo "g: ${v[@]}, ${w[@]}"; }
f; echo "FIN: ${v[@]}, ${w[@]}"; unset v w
aaa() { declare -g -a unique=(); }; bbb() { declare -g -A unique=(); }
aaa; bbb; echo after bbb: $?
a=(1); f() { declare -gA a=(); echo in $?; }; f; echo $?
a=(1); f() { : ; declare -gA a=([x]=1); echo in $?; }; f; echo $?
a=(1); f() { local a; declare -gA a=(1); echo in $?; declare -p a; }; f; echo $?; declare -p a
foo=help; declare -A foo; declare -p foo; unset foo
f() { declare -gA foo=([zero]=zero [one]=one); }; foo=1; f; declare -p foo; unset foo; f; declare -p foo
(set -o posix; fn() { foo=abc : ; typeset +x foo; declare -p foo; }; fn; declare -p foo)
func() { var=value declare -x var; declare -p var; }; var=one; func; declare -p var
func() { local var=inside; var=value export var; declare -p var; }; var=outside; func; declare -p var
unset var
a[0]=1 true; echo $?; declare -p a; a=(x); a[0]=y true; declare -p a
f() { declare -p c; }; c=(3) f; c=( x  "y z" ) f; c+=(a) f; a[1+1]=2 f
f() { test -v 'var[0]'; echo $?; }; var[0]=X f
declare -A A; A[@]=1 A[*]=2 A["a b"]=3 A[x]=4 A[" "]=5 A[\$]=6 A[\']=7 A[\"]=8 A["~"]=9 A[!]=10 A[-]=11 A[=]=12 A[%]=13 A[,]=14 A[:]=15 A[.]=16 A[/]=17 A[+]=18 A[^]=19 A[\\]=20 A[#]=21 A[x#]=22 A[{]=23 A[\;]=24 A[\&]=25 A[a~]=26 A[:~]=27
declare -p A
(shopt -s localvar_inherit; declare -A var; f() { declare var+=([0]=X); declare -p var; }; f
unset var; declare -a var=( [0]=12 ); f() { declare -A var+=([0]=X); declare -p var; }; f
v=7; f() { declare -A v; v+=(1 one); declare -p v; }; f)
var=global; f() { local $1 var; declare -p var; var=local; }; f; f -I; f1() { var=f1; f -I; }; f1
ddd() { local -r x=0; aaa; }; aaa() { local x='1 2 3'; echo "aaa $x"; local y=(7 8); local -r y; ccc; }; ccc() { local y=(9); echo "ccc ${y[*]}"; }; ddd
f() { local v=x; unset v; declare -p v; }; v=g; f; v=t f
f() { local -i v=1; unset v; declare -p v; v=3+1; echo $v; }; f
k() { local -r r=1; unset r; }; k
# Redirections of a builtin or function are expanded without its assignments.
FOO=q read x < <(echo $FOO:1); echo "[$x]"; f() { read y; echo "[$y]"; }; FOO=w f < <(echo $FOO:2)
# set -o ignoreeof is IGNOREEOF.
set -o ignoreeof; echo "$IGNOREEOF"; IGNOREEOF=3; set -o | while read -r a b; do [[ $a = ignoreeof ]] && echo $b; done
unset IGNOREEOF; shopt -po ignoreeof; set +o ignoreeof; echo ${IGNOREEOF-unset}
# BASH_ARGC/BASH_ARGV: the script's arguments (none here), whatever runs.
declare -p BASH_ARGC BASH_ARGV; f() { declare -p BASH_ARGC BASH_ARGV; }; f 1 2; set -- z; declare -p BASH_ARGC BASH_ARGV
f() { echo "${BASH_ARGV[*]} | ${BASH_ARGC[*]}"; g x y; }; g() { echo "${BASH_ARGV[*]} | ${BASH_ARGC[*]}"; }; (set -- a b; f 1 2 3; echo "${BASH_ARGV[*]}"; f 1 2 3)
