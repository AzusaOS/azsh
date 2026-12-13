# Spec docs/spec/print.md: $BASH_COMMAND in DEBUG and ERR traps for
# each kind of command.
TIMEFORMAT=
set -- p q
f() { :; echo  "x"; }
trap 'printf "%s [%s]\n" $LINENO "$BASH_COMMAND" >&2' DEBUG
echo  "a  b"  $'c\td'   >/dev/null  2>&1
x=1   y=(1  2)
for i in a "b  c" $x; do :; done
for i; do :; done
for i in; do :; done
for ((i=0;  i<1 ;i++)); do :; done
for ((;;)); do break; done
for (( i = 0 ;  i < 1 ; i ++ )); do :; done
case $x  in 1) :;; esac
case "a"'b' in esac
select s in a; do break; done <<< 1
if [[  $x == 1  ]]; then (( x  + 1 )); fi
while false; do :; done
until :; do :; done
{ :; } 2>/dev/null
: | true
! :
time :
true && false || :
g() { :; }
true 2>&1 | : |& :
f
: <<E
body
E
: <<<"$x"  >&2 3<&0 {v}>&2
x=$(  a ;b ) y=`c  d` 2>/dev/null
echo $'\n' >/dev/null
[ -n x ]
eval 'echo  e'
set -T
( : ;  true )
f
trap - DEBUG
echo == ERR
trap 'echo "err [$BASH_COMMAND]"' ERR
( : ) < /nonexistent 2>/dev/null
( a=1;  false )
{ :; } < /nonexistent 2>/dev/null
( ( exit 4 ) )
( if :; then :; fi; false )
( k() { :; }; while false; do :; done; case a in b) ;; esac; false )
x=$( exit 6 )
x=$( ( if :; then :; fi; false ) )
