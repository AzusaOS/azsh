# set -x output, as CI logs show it.
f() { echo "in f" >/dev/null; }
set -- p q
set -x
x=5 y=(a b)
echo "$x" 'it'"'"'s' $'tab\there' ''
f arg
for i; do :; done
for i in a "b c"; do :; done
for ((i = 0; i < 1; i++)); do :; done
(( $x + 1 ))
[[ $x == 5 && -n "a b" || ! -z $x ]]
[[ -z "" ]]; [[ "a b" == a* ]]; [[ x = "*" ]]; [[ a =~ ^a$ ]]
case "$x y" in *) ;; esac
v=$(echo sub $(echo nested))
eval 'echo evaluated >/dev/null'
PS4='+${LINENO}: '
echo with-lineno

z=(1 "" "$x" ${x:-a})
set +x
