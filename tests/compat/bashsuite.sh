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
