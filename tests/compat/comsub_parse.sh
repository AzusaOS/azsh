cat() { while IFS= read -r l; do printf "%s\n" "$l"; done; }
# Backquotes: a line continuation goes even inside quotes; `\\` and a
# newline stay.
echo `echo 'foo\
bar'`
echo "`echo 'foo\
bar'`"
a=`echo 'a b c' | sed_like 's/ /\\
/g' 2>/dev/null`
echo "[$a]"
# Line numbers inside backquotes count from where they start.
echo 1
echo `
nosuch1 2>&1
echo $LINENO
`
