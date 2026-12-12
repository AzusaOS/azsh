# Job specs and the jobs/disown/wait/kill builtins on them (background
# jobs made of builtins: a read that times out).
read -t 5 <> <(:) & p1=$!
{ read -t 5 <> <(:); } & p2=$!
read -t 5 <> <(:) | read -t 5 <> <(:) & p3=$!
jobs; jobs -r; jobs -s; echo "jobs -s: $?"; jobs -n
jobs %+; jobs %-; jobs %1; jobs %{; jobs %%
jobs %?read; echo "ambiguous: $?"; jobs %read; jobs %4; jobs %?zz
jobs -x echo %read
kill %read; echo "kill: $?"; wait %read; echo "wait: $?"
disown %read; echo "disown: $?"; wait -n %read; echo "wait -n: $?"
echo "pids: $(jobs -p | { n=0; while read -r _; do n=$((n+1)); done; echo $n; })"
disown %2; jobs; disown -r; jobs; echo "after disown -r: $?"
kill $p1 $p2 $p3 2>/dev/null; wait
jobs %1; echo "gone: $?"
coproc { read -r l; echo "got $l"; }
echo "fds: ${COPROC[*]}"
p=$COPROC_PID
echo hello >&"${COPROC[1]}"; read -r r <&"${COPROC[0]}"; echo "$r"
wait "$p"; echo "st=$? after: ${COPROC_PID-unset} ${COPROC[*]-unset}"
coproc A { read -t 1 <> <(:); }; coproc B { read -t 1 <> <(:); }
echo "A=${A[*]} B=${B[*]}"
kill "$A_PID" "$B_PID"; wait; echo "A=${A_PID-unset} B=${B_PID-unset}"
