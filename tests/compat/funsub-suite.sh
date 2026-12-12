# More ${ list; } and ${| list; } cases (bash 5.3), from comsub2.tests:
# run in the shell itself, as an unnamed function with the caller's parameters.
x=1
echo "${ printf '%s\n' aa bb cc dd; }"
echo AA${ printf '%s\n' aa bb cc dd; }BB
echo ${ printf '%s\n' aa bb cc dd; x=42; return 12; echo ee ff; }
echo "status $? x=$x"
y=${ local x; x=7; echo $x; }
echo "y=$y x=$x"
xx=${ return 12; }
echo "assignment: $?"
set -- a b
echo ${ shift; echo $#; } $#
echo "${| REPLY=reply; echo out; }"
REPLY=outer
echo "${| REPLY=inner; }" "$REPLY"
echo "${| :; }|"
: "${ ( shift) }"
echo "${ { echo grouped; } }"
f() { echo "in f: ${ return 3; }$?"; }
f
big=${ i=0; while (( i < 20000 )); do echo line $i; (( i++ )); done; }
echo ${#big}
echo "nested ${ echo "a ${ echo b; } c"; }"
let -- 'z = 3'
echo $z
