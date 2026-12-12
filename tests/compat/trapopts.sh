# trap: options, operands and errors, as bash 5.3 takes them.
trap 'echo hi' INT
trap 'echo bye' EXIT
for t in 'trap echo' 'trap ""' 'trap -1 INT' 'trap -2' 'trap -pP INT' \
    'trap -lP' 'trap -P' 'trap -P FOO INT' 'trap -P EXIT' 'trap -P DEBUG' \
    'trap -pz' 'trap -l -x' 'trap 99' 'trap -- -' 'trap -- --' 'trap -' \
    'trap -p FOO' 'trap "" 99' 'trap -x'; do
  eval "$t"
  echo "$t: $?"
done
trap -p INT EXIT
trap 99 USR1; trap -p USR1
trap 10; trap -p USR1
trap x int Term SIGhup; trap -P HUP TERM
trap 1 2 15; trap
trap '' ERR DEBUG RETURN; trap -p ERR DEBUG RETURN; trap - ERR DEBUG RETURN
trap 'echo hi' INT
set -o posix
trap -p INT TERM EXIT DEBUG
trap
set +o posix
trap -p INT TERM
set -o posix
trap INT
echo not reached
