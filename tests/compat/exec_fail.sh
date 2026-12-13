# A failed exec (with execfail): its message for a directory, its
# redirections undone, the traps still set; a background command in a
# pipeline child keeps the pipe as its input.
shopt -s execfail
trap 'echo got USR1' USR1
exec .; echo "exec .: $?"
exec ./notthere 4>&2 2>/dev/null; echo "exec ./notthere: $?"
echo foo >&4
exec notthere <<< 'in'; read -r l; echo "stdin back: $?"
kill -USR1 $$
echo x1 | ( { read -r l; echo "piped: $l"; } & wait )
echo x2 | { { read -r l; echo "piped: $l"; } & wait; }
{ read -r l; echo "devnull: ${l-unset} $?"; } & wait
exec 5>&1 >/nonexistent/x; echo "stdout back: $?"; echo "fd 5 undone" >&5
exec 2>/dev/null {v}>/dev/null; echo "kept: $v"; echo hidden >&2
