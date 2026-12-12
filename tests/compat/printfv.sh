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
