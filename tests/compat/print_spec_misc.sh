# Spec docs/spec/print.md: other places that print commands or words:
# the report of a foreground job killed by a signal, redirection errors,
# and the set -x trace of loop and case heads.
nopid() { while IFS= read -r l; do
  if [[ $l =~ ^(.*line\ [0-9]+:)\ *[0-9]+\ (.*)$ ]]; then l="${BASH_REMATCH[1]} PID ${BASH_REMATCH[2]}"; fi
  if [[ $l =~ ^\ +[0-9]+\ +(\|.*)$ ]]; then l="PID ${BASH_REMATCH[1]}"; fi
  printf '%s\n' "$l"; done; }
"$BASH" -c '( kill -9 $BASHPID )
f() { ( kill -9 $BASHPID; echo  "x" ) > /dev/null; }; f
if :; then kill -9 $BASHPID; fi | { kill -9 $BASHPID; }
:' sh 2>&1 | nopid
a=x\ y
echo hi > $a
echo hi >&$a
echo hi > "${a}"x$a
b=7; echo >&$b
a[ $i + 1 ]=x echo hi
x=abc
echo ${x:1:-5}
echo ${x:1: $(echo -5;:) }
echo ${x:1:"-5"}
echo == xtrace
x=1
set -x
for i in a "b  c" $x; do :; done
for ((i=0;  i<1 ;i++)); do :; done
case $x  in 1) :;; esac
select s in a  $x; do break; done <<< 1 2>&1
[[  $x == 1  && -n $x ]]
(( x  + 1 ))
y=(1  $x) z[1]=2
set +x
