# eval tricks: indirect variables, caching, quoting.
ac_cv_foo=yes
var=ac_cv_foo
eval "val=\$$var"
echo "$val"
eval "test \"\${$var+set}\" = set" && echo cached
as_val=`eval 'printf "%s\n" "${'$var'}"'`
echo "as_val=$as_val"
for n in a b c; do eval "v_$n=\"value of $n\""; done
echo "$v_a / $v_b / $v_c"
q="it's \"quoted\" \$x"
eval "copy=\$q"
echo "$copy"
# eval with compound assignments and let.
y="3 4"
eval arr=($y "a b")
echo "${#arr[@]}: ${arr[*]}"
H=10; let C=(${H}*6+5)/10 D+=(2); echo "$C $D"
# printf %q roundtrip
s='a b'\''c $d'
eval "r=$(printf '%q' "$s")"
[ "$r" = "$s" ] && echo q-roundtrip
# eval of a function definition
eval 'fn() { echo "fn got $#: $*"; }'
fn 1 "2 3"
# eval exit status
eval false; echo "status $?"
eval ''; echo "empty status $?"
# ${!name} and ${!prefix*}
ref=val; echo "${!ref}"
ac_x=1 ac_y=2
echo "${!ac_*}"
# nested eval and set --
eval set -- "'one two' three"
echo "$#: $1"
# $(( and (( that are not arithmetic: a subshell inside
x=$((echo nested) ); echo "$x"
((echo sub) ; echo shell)
