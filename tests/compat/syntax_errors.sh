# Syntax errors and their lines, through eval.
n=0
eval 'echo 1
[[ x
'; echo "status $?"
eval 'echo 1
[[ x ]
'; echo "status $?"
eval 'echo 1
[[ -f ]]
'; echo "status $?"
eval 'echo 1
[[ x == ]]
'; echo "status $?"
eval 'echo 1
[[ ( x ]]
'; echo "status $?"
eval 'echo 1
[[ x y ]]
'; echo "status $?"
eval 'echo 1
[[ ! ]]
'; echo "status $?"
eval 'echo 1
[[ ]]
'; echo "status $?"
eval 'echo 1
[[ x &&  ]]
'; echo "status $?"
eval 'echo 1
[[ x
== y ]]
'; echo "status $?"
eval 'echo 1
[[ x ==
y ]]
'; echo "status $?"
eval 'echo 1
[[ -f
x ]]
'; echo "status $?"
eval 'echo 1
[[ x ) ]]
'; echo "status $?"
eval 'echo 1
[[ x < ]]
'; echo "status $?"
eval 'echo 1
[[ a -eq ]]
'; echo "status $?"
eval 'echo 1
[[ x
]]
'; echo "status $?"
eval 'echo 1
[[ ( x ) y ]]
'; echo "status $?"
eval 'echo 1
[[ x ; ]]
'; echo "status $?"
eval 'echo 1
[[ x ==
'; echo "status $?"
eval 'echo 1
[[ (
'; echo "status $?"
eval 'echo 1
[[ x &&
'; echo "status $?"
eval 'echo 1
[[ x == y
'; echo "status $?"
eval 'echo 1
[[ x | y ]]
'; echo "status $?"
eval 'echo 1
echo "abc
'; echo "status $?"
eval 'echo 1
echo '\''abc
'; echo "status $?"
eval 'echo 1
echo $(
'; echo "status $?"
eval 'echo 1
echo `ab
'; echo "status $?"
eval 'echo 1
echo $((
'; echo "status $?"
eval 'echo 1
: <<EOF
body
'; echo "status $?"
eval 'echo 1
: <<A <<B
a
'; echo "status $?"
eval 'echo 1
echo $(: <<E
x
'; echo "status $?"
eval 'echo 1
if true
'; echo "status $?"
eval 'echo 1
case x in
'; echo "status $?"
eval 'echo 1
f() {
'; echo "status $?"
eval 'echo 1
echo ${x
'; echo "status $?"
eval 'echo 1
echo $'\''abc
'; echo "status $?"
eval 'echo 1
echo "$(
'; echo "status $?"
eval 'echo 1
echo $( (
'; echo "status $?"
eval 'echo 1
echo <(
'; echo "status $?"
eval 'echo 1
echo $(case x in
'; echo "status $?"
eval 'echo 1
echo ${x:-`
'; echo "status $?"
eval 'echo 1
echo $(echo "
'; echo "status $?"
[[ x &&
 y ]] && echo ok
[[ x == y
]] || echo ok3
