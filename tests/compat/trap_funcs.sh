# Traps and functions: `declare -ft` keeps DEBUG and RETURN in the
# function; `return`/`exit` without a number in a function a trap calls
# use that function's `$?`; trap actions are traced one level deeper.
f() { echo in f; }; g() { :; }
declare -ft f
trap 'echo "D $BASH_COMMAND"' DEBUG; trap 'echo R' RETURN
f; g
trap - DEBUG RETURN
check() { false; return; }
handle() { check && echo B || echo A; }
trap handle USR1; kill -USR1 $$
setexit() { return "$1"; }
invoke() { kill -USR1 $$; return 222; }
trap 'setexit 111; return' USR1; invoke; echo "direct: $?"
handler() { setexit 111; return; }
trap 'handler; stat=$?; return' USR1; invoke; echo "nested: $stat"
trap - USR1
set -x
trap 'echo t' ERR; false
trap - ERR
set +x
ReturnFalse() { false; return; }
trap 'ReturnFalse && echo woops' EXIT
(exit 0)
