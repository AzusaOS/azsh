# set -e flows: what does and does not abort.
set -e
f() { false; echo "after false in f (not reached under set -e unless in a condition)"; }
if f; then echo "f in if: true"; fi
f || echo "f || : runs"
! false
false && echo no
echo "after && list"
x=$(false; echo "subst continues") || true
echo "x=$x"
while false; do :; done
until true; do :; done
( set +e; false; echo "subshell +e continues" )
set +e
( set -e; false; echo not-reached ); echo "subshell status $?"
set -e
cleanup() { echo "cleanup ran: $?"; }
trap cleanup EXIT
v=1
case $v in 1) true ;; esac
[ "$v" = 2 ] || echo "test || ok"
y=$(false; echo "command substitutions do not inherit set -e")
echo "$y"
echo "before failing command"
false
echo "not reached"
