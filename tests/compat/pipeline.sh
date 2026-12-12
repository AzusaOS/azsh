# Pipelines: lastpipe, PIPESTATUS, pipefail, BASH_SUBSHELL.
echo x | read v; echo "no lastpipe: [$v]"
shopt -s lastpipe
echo x | read v; echo "lastpipe: [$v]"
printf 'a\nb\n' | while read -r l; do n=$l; done; echo "loop: $n"
f() { echo y | read -r r; echo "in function: $r"; }; f
false | true | (exit 3); echo "statuses: ${PIPESTATUS[*]} $?"
set -o pipefail
(exit 2) | (exit 3) | true; echo "pipefail: ${PIPESTATUS[*]} $?"
set +o pipefail
! echo m | read -r mm; echo "negated: $? $mm"
exec 3<&0 0<&-
echo c | read -r cc; echo "closed stdin: $cc"
exec 0<&3 3<&-
set -m
echo z | read -r zz; echo "with job control: [$zz]"
echo "flags: $-" | read -r fl; echo "$fl"
(echo "subshell flags: $-")
set +m
shopt -u lastpipe
( echo "( ) | cmd: $BASH_SUBSHELL" ) | read -r o; echo "${o:-unset}"
( echo "( ) | cmd: $BASH_SUBSHELL" ) | { read -r o; echo "$o"; }
echo "simple | cmd: $BASH_SUBSHELL" | { read -r o; echo "$o"; }
{ echo "{ } | cmd: $BASH_SUBSHELL"; } | { read -r o; echo "$o"; }
g() { echo "function | cmd: $BASH_SUBSHELL"; }; g | { read -r o; echo "$o"; }
echo a | echo "cmd | simple: $BASH_SUBSHELL"
echo "async: $BASH_SUBSHELL" & wait
(echo "( ) &: $BASH_SUBSHELL") & wait
echo "async pipe: $BASH_SUBSHELL" | { read -r o; echo "$o"; } & wait
echo "$(echo "async in \$( ): $BASH_SUBSHELL" & wait)"
echo "(( )) | cmd: $( ( (echo $BASH_SUBSHELL) ) | { read -r o; echo "$o"; })"
shopt -s lastpipe
echo q | exit 4
echo not reached
