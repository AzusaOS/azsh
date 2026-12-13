# Redirection errors name the word as written.
fd=-1
exec <&$fd
z="a b"
: < $z
: > $nosuch
a=42
echo foo >&$a
x=99
echo w >&"$x"
# Redirections of a special builtin are expanded before its assignments.
a=2
a=9 eval echo foo2 '>&$a'
# A compound command whose redirection fails: ERR trap and set -e.
(trap 'echo got ERR' ERR; while false; do :; done < /nonexist; echo st $?; { :; } < /nonexist || echo or)
(set -e; for f in 1; do :; done < /nonexist; echo not reached)
echo exit $?
