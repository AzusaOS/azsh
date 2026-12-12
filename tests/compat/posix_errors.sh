# Errors that end a POSIX-mode script, and those that do not.
unset 1x; echo "unset-func $?"
for 1x in a; do echo in; done; echo "for $?"
for "a" in b; do echo in; done; echo "for-quoted $?"
f() { :; }; export -f f g; echo "export-f $?"
for i in 1 2; do break 1 2; echo in; done; echo "not reached $?"
echo "break-too-many $?"
shift 0 1; echo "not reached"
echo "shift-too-many $?"
break 0; echo "break-outside $?"
set -o posix
break 0; echo "break-outside $?"
shift 1 2; echo "not reached"
echo "shift-too-many $?"
export -f nofunc; echo "export-f $?"
x=1 : ; echo "x=$x"
unset -v 1x
echo not-reached
