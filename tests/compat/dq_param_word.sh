# The word of "${x-word}" (-, =, +) follows double-quote rules; that of ? does not.
y=/h
echo "${x-'}'}"
echo "${x-'$y'}"
echo "${x-"\a\'"}"
echo "${x-~}" "${x-"~"}"
echo "${x-a"b}c"d}"
echo "${x-$(echo "}")}"
x=; echo "${x:='a b'}" $x; unset x
echo "${x-'\'}"
echo "${x-"\'"}"
echo "${x-"\"\"\\"}"
echo "${x-"'"}"
echo "${x-'a\}b'}"
echo "${x-"\a"}" "${x-"a\ b"}" "${x-"'$y'"}" "${x-"\$y"}"
echo "${x-"\}"}"
echo ${x-"\a"} ${x-\a} ${x-'\a'}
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
${none-'x'} ${none-"\a"} ${none-'$y'} ${none#'a'} ${none-'}'}
$(echo $'\x41')
X
