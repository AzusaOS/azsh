# The word of "${x-word}" (-, =, +) follows double-quote rules; that of ? does not.
y=/h
echo "${x-'}'}"
echo "${x-'$y'}"
echo "${x-\a\~\ \$\"\\\}}"
echo "${x-"\a\'"}"
echo "${x-~}" "${x-"~"}"
echo "${x-a"b}c"d}"
echo "${x-$(echo "}")}"
x=; echo "${x:='a b'}" $x; unset x
echo "${x-'\'}"
echo "${x-\'}"
echo "${x-"\'"}"
echo "${x-"\"\"\\"}"
echo "${x-"'"}"
echo "${x-\{\}}"
echo "${x-'a\}b'}"
echo "${x-"\a"}" "${x-"a\ b"}" "${x-"'$y'"}" "${x-"\$y"}"
echo "${x-"\}"}"
echo "${x-"${z-\a}"}"
echo "${x-${z-\a}}"
echo ${x-"\a"} ${x-\a} ${x-'\a'}
x=1; echo "${x+\a}"; unset x
echo "${x=\a $y}"; echo "$x"; unset x
echo "${x-'"'}"
echo "${x-'`echo a`'}"
echo "${x-'a"b"c'}"
echo "${x-"$(echo "\a")"}"
(echo "${x?'a'}")
(echo "${x?"\a"}")
(echo "${x?\$y \a \\ \}}")
echo "${x-'~'}" "${x-'~/a'}"
a=4
echo "${a#'$('\'}"
echo "${a-'$('\'}"
echo "${a#aaaa'$(aaaa'aaa)aaa\'}"
echo "${a#aaaa'$(aaaa)'aaaa\'}"
unset a
echo "${a-'$(echo x)'}"
echo "${a-'$(echo "x y")'}"
# Here-documents: the same rules, and $'...' in a ${...} is text.
y=/h
while IFS= read -r l; do echo "$l"; done <<X
${none-'x'} ${none-\a\}} ${none-"\a"} ${none-'$y'} ${none#'a'} ${none-'}'}
${none-a$'\x41'b} "${none-$'\x41'}" $(echo $'\x41')
X
