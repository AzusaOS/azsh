# Cases from bash's own test suite (bash-5.3/tests), run with
# tools/bash-suite.sh, that azsh got wrong.

# tilde.tests: a word that reads as an assignment gets tilde expansion
# after `=` and `:`, even as an argument (not in posix mode).
HOME=/h
echo a=~ a=b:~ x:~ 1a=~ a[1]=~ "a"=~ a="~" a=~/x:~:b a+=~ a=~"x"
for x in a=~/d; do echo "$x"; done

# posix2.tests: `set` quotes a value only when it has shell metacharacters.
SQUOTE="'" VHASH=ab#cd VHASH2=#abcd VTILDE='~' VT2=a=~ VSP='a b' VOK=a,%+=b@c
set | while IFS= read -r l; do
	case $l in SQUOTE=* | VHASH* | VTILDE=* | VT2=* | VSP=* | VOK=*) echo "$l" ;; esac
done

# getopts.tests
getopts -a opts name
echo "status $?"
f() {
	local OPTIND=1 opt
	while getopts ":abcxyz" opt; do
		echo "opt: $opt"
		if [ "$opt" = y ]; then f -abc; fi
	done
}
f -xyz
set -- -a -c
while getopts :ac name; do
	echo "got $name"
	shift
done
g() {
	readonly OPTARG
	set -- -a bb
	getopts :x x
	echo "OPTARG=$OPTARG x=$x"
}
(g)

# mapfile.tests: a NUL delimiter is never kept in the elements.
printf 'abc\0def\0' | {
	mapfile -d '' A
	echo "${#A[0]} ${#A[1]}"
}

# braces.tests: a sequence of one is still expanded.
echo {3..3} x{3..3}y {f..f} {1..20..20} {a}

# nquote3.sub: control characters in $'...'.
s=$'\c[\c\\\c]\c^\c_\c?\cA'
echo "${s@Q}" ${#s}
s=$'é\x41\101\q'
echo "$s"

# dynvar.tests: BASH_ARGV0 is $0.
BASH_ARGV0=hello
echo "$0 $BASH_ARGV0"

# appendop.tests: POSIXLY_CORRECT turns on posix mode; a temporary `+=`
# on an integer variable adds.
(
	POSIXLY_CORRECT=1
	shopt -po posix
	typeset -i x=2
	x+=5 eval 'echo "$x"'
	echo "$x"
	unset POSIXLY_CORRECT
	shopt -po posix
	echo a=~
)

# tilde3.sub: x=~:~ expands both.
foo=~:~
echo "$foo"

# new-exp16.sub: `&` in a replacement is the match (patsub_replacement);
# `\&` from an unquoted expansion is a literal `&`.
s=abc rep='\\&' r3='\&' bs='\'
echo ${s/b/&} ${s/b/\&} ${s/b/\\&} "${s/b/\\&}" ${s/b/"\\&"} ${s/b/'&'}
echo ${s/b/$rep} ${s/b/"$rep"} ${s/b/$r3} ${s/b/$bs$bs} ${s/b/$bs&} ${s/b/$bs"&"}
shopt -u patsub_replacement
echo ${s/b/&} ${s/b/$rep}
shopt -s patsub_replacement
# new-exp.tests: after `//`, a `/` starts the pattern.
a=/a
echo "/${a///a/}" ${a////x} ${a///} ${a/#//x}

# new-exp.tests: an unset positional parameter through `${!n}`.
z=Z
echo ${!9:-$z} "[${!8}]"
# `${HOME:`...`}`: the substitution may hold a `}`.
echo "${HOME:`echo 1`:`echo 2`}"
# `${v[@]:n}` on a variable that is not an array.
var=blah
echo "${var[@]:3}"
(set a; echo ${@:1:$(($# - 2))})

# new-exp10.sub, new-exp13.sub, new-exp15.sub: `@A`, `@a`, `@K`.
declare -lr VAR1
declare -alr VAR3
declare -i I
B=()
declare -A D=([k]=v)
echo "[${VAR1@A}] [${VAR1[@]@A}] [${VAR1@a}] [${VAR1[@]@a}]"
echo "[${VAR3@A}] [${VAR3[@]@A}] [${VAR3@a}] [${VAR3[@]@a}]"
echo "[${I@A}] [${I@a}] [${nope@A}] [${nope[@]@A}]"
printf '<%s>' "${B[@]@A}" "${B@A}" "${D[@]@A}" "${D@A}" "${D[k]@A}"; echo
(
	set -- ab 'cd ef' '' gh
	printf '<%s>' "${@@A}"; echo
	printf '<%s>' "${*@A}"; echo
	printf '<%s>' ${@@A}; echo
	printf '<%s>' "${@@K}" "${@@a}"; echo
	s=str
	printf '<%s>' "${s[@]@A}" "${s[0]@A}"; echo
)

# new-exp.tests: unset under `set -u`, as bash names them.
(set --; set -u; echo $1) 2>&1
(set --; set -u; echo ${1}) 2>&1
(set -u; declare -a foo=([1]=one); bar=foo; echo ${foo@a} ${!bar@a}) 2>&1
(set -u; declare -a foo=(); bar=foo; echo ${!bar@a}) 2>&1

# new-exp2.sub: no globbing of a redirection word in posix mode.
echo hi > 'g*1'
(set -o posix; read -r l < g*; echo "status $?") 2>&1
read -r l < g*
echo "$l"

# dollar-at-star5.sub: "$x$@" with no parameters is no field at all,
# "${x-$@}" is one.
(
	set --
	n() { echo -n "$# "; }
	n "$@" ${foo-"$@"} "${foo-$@}" ""$@ """$@" $(true)$@ "$(true)$@"
	n "$(true)""$@" $xxx$@ "$xxx$@" $xxx"$@" "$xxx""$@"
	n ${foo:-$xxx"$@"} "${foo:-$xxx"$@"}" "${foo:-$xxx$@}"
	echo
)

# func4.sub: FUNCNEST.
FUNCNEST=20
foo() { (( f++ )); foo; }
f=0
foo
echo "status $? f=$f"
unset FUNCNEST
# func.tests: no function is exported.
declare -xF

# exp2.sub: an assignment before a command sees the ones before it.
unset K A
K=dvb0.net A=${K#dvb} eval 'echo "$A"'
echo "[${K-unset}]"
# exp.tests: `\"` in backquotes in double quotes.
echo "`echo \"Hello world!\"`" `echo \"x\"`
# exp8.sub: `${v@P}` keeps control characters.
v=$'x\001y\177z'
p=${v@P}
echo "${#p} ${p@Q}"
# dynvar.tests: `((` errors show the expression without leading blanks.
(( 1 / 0 ))
((  x = 1/0  ))

# errors.tests: a `for` or `select` name that is not an identifier is an
# error when the loop runs.
for f\1 in a; do echo $f; done
echo "status $?"
bad() { select $1 in a; do :; done; }
bad 'a b'
echo "status $?"
(set -o posix; for a-b in x; do :; done; echo not reached)
echo "status $?"

# type.tests
alias morealias=more
type morealias
command -v morealias
command -V morealias
func() { echo this is func; }
command -V func
type break
command -V break
(set -o posix; type break)
hash -p /nonexistent/x xx
type -p xx
type xx
type -t xx
hash
hash -r
# execscript: POSIXLY_CORRECT=1 before an external command does not turn on
# posix mode in the shell.
POSIXLY_CORRECT=1 /nonexistent/cmd 2>/dev/null
shopt -po posix

# invocation1.sub, invocation2.sub: SHELLOPTS and BASHOPTS.
echo "$SHELLOPTS"
echo "$BASHOPTS"
(set -f +B; shopt -s nullglob; echo "$SHELLOPTS"; echo "$BASHOPTS")
SHELLOPTS=x
unset BASHOPTS
declare -p SHELLOPTS
# more-exp.tests, posixexp2.sub: `${!-word}` is `$!` with a default.
echo ${!-posparams} ${!:-pp} "${!-ok 27}"
# source6.sub: sourcing a pipe reads it once (the binary-file check does
# not consume it).
. <(echo "echo two - OK")
echo "echo three - OK" | . /dev/stdin
