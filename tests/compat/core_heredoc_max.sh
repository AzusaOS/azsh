# A line continuation at the very end counts one more line.
eval 'X() { (a)>\'
echo $?
eval '{ echo a\
'
# 16 here-documents on a line are fine; 17 end the shell.
read -r l <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A
A
A
A
A
A
A
A
A
A
A
A
A
A
A
A
sixteenth
A
echo "ok $l"
(eval "cat <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A
A"; echo not reached)
echo sub $?
cat <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A <<A
A
echo not reached
