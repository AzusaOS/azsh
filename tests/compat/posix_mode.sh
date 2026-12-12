# POSIX mode: what set -o posix changes.
shopt -o posix
set -o posix
echo "P=$POSIXLY_CORRECT"
shopt expand_aliases inherit_errexit shift_verbose sourcepath
alias ll='echo aliased'
ll
alias
alias -p
alias ll
time -p : 2>/dev/null; echo "t-status $?"
x=1 : ; echo "x=$x"
f() { echo f; }
y=2 f; echo "y=$y"
z=3 export w=4; echo "z=$z w=$w"
HOME=/h
echo ~ a=~ b=x:~
v=~:~/a; echo "$v"
echo "$( (exit 3) )" $?
a=$(exit 4); echo "cmdsub-assign $?"
export E1=1 E2; declare -a E3=(1); export E3
export -p | while read -r l; do case $l in *E[123]*) echo "$l";; esac; done
readonly R=1; readonly -p | while read -r l; do case $l in *R=*) echo "$l";; esac; done
y=b; echo "${y:-'a b'}" "${y+'z'}" "${u-'z'}" "${u-}" "${y#'b'}"
shift 5
set +o posix
shopt expand_aliases inherit_errexit shift_verbose
echo "P=${POSIXLY_CORRECT-unset}"
POSIXLY_CORRECT=1
shopt -o posix
unset POSIXLY_CORRECT
shopt -o posix
y=b; echo "${u:-'a b'}" "${y+'z'}" "${u-'}'}" "${y/'b'/'c'}" "${u2-${y+'n'}}"
cd() { echo mycd; }
cd
set -o posix
break() { :; }
echo not-reached
