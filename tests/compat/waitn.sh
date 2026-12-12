# wait -n, -p, -f, and job specs that name nothing.
read -t 0.3 <> <(:) & a=$!
(exit 3) & b=$!
wait -n -p v; echo "n=$? v=$([ "$v" = "$b" ] && echo b || echo "$v")"
wait -n -p v; echo "n=$? v=$([ "$v" = "$a" ] && echo a || echo "$v")"
wait -n -p v; echo "n=$? v=[${v-unset}]"
wait -p; echo "-p: $?"
wait -p 1v -n; echo "-p 1v: $?"
(exit 4) & c=$!
wait -n "$c"; echo "c=$?"; wait -n "$c"; echo "again=$?"; wait "$c"; echo "plain=$?"
wait -f; echo "f=$?"
(exit 5) & wait -f $!; echo "f=$?"
wait -n 99999999; echo "bad=$?"
wait -n abc; echo "abc=$?"
jobs %+; jobs %%; jobs %-; jobs %; kill %+; wait %-; disown %+
disown; disown -a; disown -r; disown -h; echo "disown: $?"
