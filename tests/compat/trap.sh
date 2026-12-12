# trap cleanup idioms.
tmp=
cleanup() { echo "cleanup: status=$? tmp=$tmp"; }
trap cleanup EXIT
trap 'echo "got INT"' INT
trap -p INT
trap - INT
trap -p INT
echo "trap list: $(trap -p EXIT)"
f() {
  trap 'echo "RETURN from $FUNCNAME"' RETURN
  echo in f
}
f
trap - RETURN
g() { local x=1; return 3; }
g; echo "g returned $?"
trap 'echo "ERR at $LINENO: $?"' ERR
false
trap - ERR
( trap 'echo subshell exit' EXIT; echo in subshell )
tmp=file
trap 'echo usr1' USR1
kill -USR1 $$
echo after-usr1
exit 4
