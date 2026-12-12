# ${ list; } and ${| list; } (bash 5.3), and their syntax errors.
x=${ echo hi; echo there; }; echo "[$x]"
y=${| REPLY=val; }; echo "[$y] [${REPLY-unset}]"
REPLY=outer; y=${| REPLY=in; }; echo "[$y] [$REPLY]"
z=1; w=${ z=2; echo $z; }; echo "$z $w"
f() { echo "${ local q=1; echo $q; }"; }; f; declare -f f
r=${ echo a; return 3; echo b; }; echo "[$r] $?"
n=${ echo ${ echo nested; }; }; echo "$n"
e=${ false; }; echo "st $?"
echo "${ printf '%s\n' a b; }" after
g() { echo ${| REPLY=$1; }; }; g arg
v=${
echo multi
}; echo "[$v]"
big=${ i=0; while [ $i -lt 20000 ]; do echo xxxxxxxxxx; i=$((i+1)); done; }; echo ${#big}
echo ${ echo inq; } "${ echo q; }"
eval "echo \${ echo a; ;; }"
echo not-reached
