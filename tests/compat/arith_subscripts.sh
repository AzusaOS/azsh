# Subscripts in arithmetic: quotes removed once more (not by let with
# assoc_expand_once), errors without the command name that abandon the
# command line, a[] read and assigned; no evaluation in a branch not taken.
declare -a a
afunc()
{
	a[0]=0
	( a[" "]=10 ; declare -p a )
	( (( a[" "]=11 )) ; declare -p a )
	( : $(( a[" "]=12 )) ; declare -p a )
	( let a\[" "\]=13 ; declare -p a )
	( declare "a[\" \"]=14" ; declare -p a )
	( a[\" \"]=15; declare -p a )
	( (( a[\" \"]=16 )) ; declare -p a )
	( : $(( a[\" \"]=17 )) ; declare -p a )
	( let "a[\" \"]"=18 ; declare -p a )
	( a[\"\"]=19 ; declare -p a )
	( (( a[\"\"]=20 )) ; declare -p a  )
	( : $(( a[\"\"]=21 )) ; declare -p a )
	( let "a[\"\"]"=22 ; declare -p a )
	( a[""]=23 ; declare -p a )
	( (( a[""]=24 )); declare -p a )
	( : $(( a[""]=25 )); declare -p a )
	( let 'a[""]=26' ; declare -p a )
}
echo == arraysub ==
shopt -u assoc_expand_once
echo === assoc_expand_once unset ===
afunc
unset a
shopt -s assoc_expand_once; afunc; shopt -u assoc_expand_once
a=0 x="a=1"
((0?x:0))
echo $a
unset a x
a=0 x="a=1"
((1?0:x))
echo $a
unset a x
a=0 x="a=1"
((0?(x):0))
echo $a
unset a x
a=0 x="a=1"
((0?$x:0))
echo $a
unset a x
a=0 x="a=1"
((0&&x))
echo $a
unset a x
a=0 x="a=1"
((1||x))
echo $a
unset a x
a=0
((0?arr[a=1]:0))
echo $a
unset a
x=4+; declare -i x; x+=7 y=4
echo x = $x y = $y
( a=(1); echo $(( a[] )) )
( a=(1); (( a[]=2 )); echo $? )
( a=(1); (( a[]+=2 )) )
( a=(1); let a[]=2 )
( a=(1); echo $(( a[]=2 )) $? )
( declare -A A; (( A[]=2 )) )
( (( a[1+] )); echo after )
( let a[1+]; echo after3 )
( f() { (( a[1+] )); echo in; }; f; echo after7 )
( a=(10 20 30); let "x=a[\"1\"]"; echo $x; (( a[\"1\"] = 7 )); declare -p a )
( declare -A A; A[\"x\"]=1; (( A[\"y\"]=2 )); let A[\"z\"]=3; declare -p A )
