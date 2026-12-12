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
# ${ } with only blanks and newlines: no command.
echo blank --${ 
}--
echo blank --${  }--
# In $(...), a here-document line starting with the delimiter and with
# a `)` after it ends the here-document, with a warning.
foo=$(cat <<EOF
hi
EOF)
echo $foo
foo=$(cat <<EOF
hi
EOF )
echo $foo
echo $(
cat <<\)
hi
))
e=$(cat <<-EOF
	contents
	EOF)
echo "$e"
foo=$(cat <<EOF
hi
EOF :)
echo "[$foo]"
foo=$(cat <<EOF
hi
EOF;echo z
EOF
)
echo "[$foo]"
# A here-document body that does not parse is an error when expanded.
foo=x
read foo <<EOF
$(seq 10
EOF
echo "$? [$foo]"
