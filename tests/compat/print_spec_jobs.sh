# Spec docs/spec/print.md: the command text jobs shows. Every job blocks
# reading a pipe until the coproc G exits, so all are still running when
# jobs lists them (read -t bounds the wait if something goes wrong).
coproc G { read -t 10 -r x; }
set -- "${G[@]}"
exec 5<&$1
R() { read -t 10 -r -u 5 x; }
TIMEFORMAT=
R $'a\tb' "q  $x" 'z' >/dev/null 2>&1 <<<"x  y" &
x=1 R &
a=(1 2) R 3>&- &
R | R 2>/dev/null |& R &
! R | R &
! R &
! { R; } &
! R && R &
R && R || R &
R |& { R; R; } > /dev/null &
time R | R &
exec 6>&2 2>/dev/null
time -p R 2>/dev/null &
exec 2>&6 6>&-
( R; R ) &
{ R
R; } &
while R; do R; R; done &
if R; then R; fi | R &
for i in 1; do R | R; done | R &
case x in x) R;; esac &
[[ -n x ]] && R &
(( 1 )) && R &
R $(echo  x) "$(R;R)" &
R <<E &
body
E
{ f() { R; }; f; } &
coproc R
jobs
echo go >&$2
wait
echo done
