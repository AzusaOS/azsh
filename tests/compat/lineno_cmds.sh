# The line of a simple command is where its first word ends.
echo $LINENO
echo a \
  $LINENO \
  b
x=7
f() {
  echo "f $LINENO"
  nonexist_cmd_q
}
f
for i in 1 \
  2; do
  echo "for $LINENO"
done
if [ x ]
then echo "if $LINENO"
fi
case x in
  x) echo "case $LINENO";;
esac
while read -r l; do echo "$l"; done <<EOF
$LINENO here
EOF
echo $((
LINENO + 0
))
[[ $LINENO -gt 0 ]] && echo "cond $LINENO"
echo "${x:-$LINENO}"
nonexist_a \
  arg
{ nonexist_b; } 2>&1
(nonexist_c)
echo "$(nonexist_d)"
y=${undefined_zz?msg
}
