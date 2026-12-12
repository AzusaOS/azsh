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
