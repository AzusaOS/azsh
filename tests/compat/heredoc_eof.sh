# A here-document the script ends in is read up to the end, with a warning.
echo start
f() { while read -r l; do echo "read $l"; done; }
f <<A <<B
a
