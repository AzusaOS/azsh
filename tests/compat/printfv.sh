# printf -v into array elements, integer overflow, %c of an empty
# argument, out of range `*` widths.
a=(1 2); printf -v 'a[2]' '%s-%s' x y; declare -p a
i=0; printf -v 'a[i+1]' z; declare -p a
declare -A A; printf -v 'A[k y]' '%s' v; declare -p A
printf -v 'a[' x; echo $?
printf -v '1a' x; echo $?
printf '%d|%i|%u|%x\n' 9223372036854775808 -9223372036854775809 18446744073709551616 -18446744073709551616; echo $?
printf '%d|%u|%o\n' 18446744073709551615 -18446744073709551615 -1; echo $?
printf '%d %d\n' 0x8000000000000000 0xffffffffffffffff; echo $?
printf '%u %X\n' -1 -2
printf '[%c]' '' a; echo
printf '[%3c][%-3c]\n' '' ''
printf '[%c]\n'
printf '%*d|\n' 99999999999999999999 1; echo $?
printf '%*d|\n' 2147483648 1; echo $?
printf '%.*d|\n' 2147483648 1; echo $?
printf '%.*d|%*d|\n' -5 1 -3 2
readonly -a ra; declare -p ra
x=1; readonly -a x; declare -p x
export -A ea; declare -p ea
declare -A A=([a]=1); export -p A; declare -p A
y=2; readonly -p y; declare -p y
printf '%d\n' ' 12' '12 ' '+3' '-0x10' '010' '08'; echo $?
printf 'a%'; echo $?
printf 'ab\x'; echo
printf '%b|\n' '\x41\x' 'a\xg'
printf '\u'; echo; printf '\uzz\n'
printf '\U110000\ud800\n' | /usr/bin/od -An -c
printf '[%n]\n'
printf '%s' a > /dev/full; echo $?
declare -n r=r; echo $?
declare -n s; s=5; echo $?
declare -n t; declare t=5; echo $?
readonly ro=1; f() { local ro=2; echo "$ro"; }; f; echo $?
declare -a ia; declare -A ia; echo $?
unset 'x['; echo $?
declare -Z; echo $?
f() { local -Z; }; f; echo $?
export -Z; readonly -Z; unset -Z; echo $?
declare -n u=x; unset u; declare -p u x; echo $?
printf '[%#q]\n' "it's" '' -1 'a b' '\101' $'\t'
printf '[%#a][%#.0e][%#.0f][%#g][%#A]\n' 0 1 2 3 1
printf '[%.Q][%.0Q][%.q][%.0q][%.1Q][%.3Q][%.2q][%#Q]\n' abc abc abc abc ab 'a b c' 'a b' 'a b'
printf '%- .0E|' 'a\tb' '010' '$v'; echo " [$?]"
printf '%d|%d|\n' 1 x 2 y
for b in declare export readonly typeset; do readonly rv=1; $b rv=2; echo $?; $b rv+=3; echo $?; f() { local rv=4; }; f; done
readonly ar[1]=x; echo $?; export "br[2]"; echo $?
f() { local ar[1]=2; echo $?; declare cr[1]=3; declare -p cr; }; f
export -n nope; echo $?; declare -p nope
i=1; declare -n nr='na[i]'; na=(x y); echo "$nr"; i=0; echo "$nr"; nr=z; declare -p na
