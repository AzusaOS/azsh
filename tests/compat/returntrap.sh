# RETURN traps: $? in them, and return inside them.
q() { trap 'echo "q sees $?"; trap - RETURN' RETURN; false; return 4; }
q; echo "q=$?"
q2() { trap 'echo "q2 sees $?"; trap - RETURN' RETURN; false; return; }
q2; echo "q2=$?"
p() { trap 'trap - RETURN; return 7' RETURN; return 2; }
o() { p; echo "p=$?"; }
o; echo "o=$?"
v() { trap 'trap - RETURN; return' RETURN; return 5; }
v; echo "v=$?"
k() { trap 'echo "k sees $?"; trap - RETURN; false' RETURN; return 4; }
k; echo "k=$?"
printf 'false; return 3\n' > s.sh
trap 'echo "src sees $? ${BASH_SOURCE[*]} $LINENO"; trap - RETURN' RETURN
. ./s.sh
echo "dot=$?"
printf 'echo in\n' > s.sh
trap 'echo src-rt; trap - RETURN; return 9' RETURN
. ./s.sh
echo "dot=$?"
f2() { trap 'echo rt2; trap - RETURN; return 3' RETURN; . ./s.sh; echo not reached; }
f2; echo "f2=$?"
# $(wait) sees the parent's jobs as its own, and finds they are not.
coproc { read -r _; }
echo "wait %1: $(wait %1 2>&1; echo "st=$?")"
echo "wait -n: $(wait -n; echo "st=$?")"
echo "wait -p: $(wait -n -p v; [ "$v" = "$COPROC_PID" ] && echo same)"
echo "wait %9: $(wait %9 2>&1; echo "st=$?")"
echo "jobs: $(jobs)"
(wait -n; echo "subshell -n=$?")
fd=${COPROC[1]}
exec {fd}>&-
wait; echo "end=$?"
w() { trap 'echo "w sees $?"; trap - RETURN; exit' RETURN; false; return 4; }
trap 'echo ${undefined_var?is unset}' EXIT
w
