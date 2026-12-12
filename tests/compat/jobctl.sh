# fg/bg errors, `%job` as a command, wait on process substitutions and
# with disowned children, $BASH_TRAPSIG, coprocess fds lost to a
# redirection (no external commands; sleepers are reads that time out).
nap() { read -t "$1" <> <(:); }
nap 2 & p=$!
set -m
fg %1; echo "fg no-jc: $?"
bg %1; echo "bg no-jc: $?"
fg -s; echo "fg -s: $?"
bg -x %1; echo "bg -x: $?"
fg 1; echo "fg 1: $?"
disown -h @12; echo "disown @12: $?"
kill $p; wait $p
nap 0.2 &
echo "comsub: $(fg %% 2>&1; echo $?)"
%1; echo "%1: $?"
nap 1 &
%1 &
%nap &
kill %1; wait
nap 5 & q=$!; disown
SECONDS=0; wait; echo "wait skips disowned: $((SECONDS < 3))"
kill $q
readonly WV; wait -p WV; echo "readonly -p: $?"
set +m
: <(exit 123); wait $!; echo "procsub: $?"
: <(exit 7) <(exit 9); wait; echo "procsubs: $?"
trap 'echo "trapsig $BASH_TRAPSIG"' USR1 EXIT
kill -USR1 $$
echo "after: ${BASH_TRAPSIG-unset}"
coproc { read -r l; echo "got $l"; }
exec 5<&"${COPROC[0]}"-
echo "fds: ${COPROC[0]} $((COPROC[1] >= 0))"
echo hi >&"${COPROC[1]}"; read -r r <&5; echo "$r"
exec 5<&-
