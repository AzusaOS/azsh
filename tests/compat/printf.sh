printf '%s|%5s|%-5s|%.2s\n' a b c defg
printf '%d %i %5d %-5d| %05d %+d %x %X %o %#x %#o\n' 1 2 3 4 5 6 255 255 8 255 8
printf '%c%c\n' hello world
printf '%b\n' 'a\tb\nc' '\0101' '\x41'
printf '%q\n' 'a b' "it's" '' '$x' $'tab\t'
printf '%s\n' one two three
printf '%s=%s\n' a 1 b 2 c
printf '%%\n'
printf '%5.1f|%e|%g\n' 3.14159 12345.678 0.0001
printf -v out '%03d-%s' 7 x; echo "$out"
printf "%d\n" "'A" '"B'
printf '%s\n' "$(printf '%*d' 5 42)"
printf '%-*s|\n' 6 ab
printf 'no newline'; echo
printf '%d\n' 0x1f 010 -3
printf '[%10.3s]\n' abcdef
echo "status: $(printf '%d' abc 2>/dev/null; echo " $?")"
