# [[ =~ ]]: how the regex is built from quoted and unquoted parts, the GNU
# extensions, BASH_REMATCH and the error messages (docs/spec/test.md, 5.4).
t() { local c_=$1; eval "$c_"; printf '%s => %s\n' "$c_" "$?"; }
show() { printf '%s => %s' "$1" "$2"; local i; for i in "${!BASH_REMATCH[@]}"; do printf ' [%s]=<%s>' "$i" "${BASH_REMATCH[i]}"; done; printf ' (%s)\n' "${#BASH_REMATCH[@]}"; }
m() { eval "$1"; show "$1" "$?"; }

echo '--- BASH_REMATCH'
m '[[ abc =~ b ]]'
m '[[ abc =~ ^a(b)(c)$ ]]'
m '[[ ab =~ (a)|(x) ]]'
m '[[ ab =~ a( )? ]]'
m '[[ x =~ "" ]]'
m 'r=; [[ x =~ $r ]]'
m 'BASH_REMATCH=(old); [[ abc =~ x ]]'
m '[[ ab =~ (a|ab)(b?) ]]'
m '[[ xyz =~ (y|yz)?z ]]'
m '[[ ab =~ a* ]]'
m '[[ ab =~ x* ]]'
m '[[ aaa =~ a+ ]]'
m '[[ "ab" =~ ^(a)(b)$ && x ]]'
m '[[ abab =~ (ab)+ ]]'
m '[[ abc =~ ((a)(b))c ]]'
t 'declare -p BASH_REMATCH'
t '[[ a =~ b ]]; declare -p BASH_REMATCH'
t 'f() { local BASH_REMATCH; [[ ab =~ b ]]; echo "in=$BASH_REMATCH"; }; BASH_REMATCH=(keep); f; echo "out=$BASH_REMATCH"'
(readonly BASH_REMATCH; [[ a =~ a ]]; echo "readonly: $?")

echo '--- quoting'
t '[[ abc =~ "a.c" ]]'
t '[[ a.c =~ "a.c" ]]'
t '[[ abc =~ a"."c ]]'
t "[[ abc =~ 'a.c' ]]"
t "[[ a.c =~ 'a.c' ]]"
t "[[ abc =~ \$'a.c' ]]"
t '[[ abc =~ a\.c ]]'
t '[[ a.c =~ a\.c ]]'
t 'r="a.c"; [[ abc =~ $r ]]'
t 'r="a.c"; [[ abc =~ "$r" ]]'
t 'r="b"; [[ abc =~ a"$r"c ]]'
t '[[ "a b" =~ a\ b ]]'
t '[[ "a b" =~ "a b" ]]'
t '[[ "a b" =~ a" "b ]]'
t '[[ "a b" =~ (a b) ]]'
t 'x="a b"; [[ "a b" =~ $x ]]'
t '[[ "a|b" =~ a|b ]]'
t '[[ "a|b" =~ ^a\|b$ ]]'
t '[[ "a+" =~ "a+" ]]'
t '[[ aa =~ "a+" ]]'
t '[[ "a^b" =~ a"^"b ]]'
t '[[ "a[b" =~ a"["b ]]'
t '[[ "a\\b" =~ a"\\"b ]]'
t '[[ "a\\b" =~ a\\b ]]'
t '[[ "\\" =~ "\\" ]]'
t '[[ "(" =~ "(" ]]'
t '[[ "a)b" =~ a\)b ]]'
t '[[ "{" =~ \{ ]]'
t '[[ "a;b" =~ a\;b ]]'
t '[[ "a~" =~ a~ ]]'
t '[[ a =~ \a ]]'
t '[[ abcabc =~ (abc)\1 ]]'
t '[[ abc1 =~ (abc)\1 ]]'
t '[[ a =~ \< ]]'
t '[[ "<" =~ \< ]]'
t '[[ ab =~ \w ]]'
t '[[ w =~ \w ]]'
t '[[ x =~ ["^"a] ]]'
t '[[ "^" =~ ["^"a] ]]'
t '[[ a =~ ["^"a] ]]'
t '[[ b =~ [a"-"c] ]]'
t '[[ - =~ [a"-"c] ]]'
t '[[ "\\" =~ ["."] ]]'
t '[[ . =~ ["."] ]]'
t '[[ "\\" =~ ^["*"]$ ]]'
t '[[ x =~ [[:"alpha":]] ]]'
t '[[ a =~ "["a] ]]'
t '[[ "[a]" =~ "["a] ]]'
t '[[ x =~ ${empty:-x} ]]'
t 'shopt -s compat31; [[ abc =~ "a.c" ]]; r=$?; shopt -u compat31; (exit $r)'

echo '--- regex features'
t 'r="(abc)\\1"; [[ abcabc =~ $r ]]'
t 'r="\\<b"; [[ "a b" =~ $r ]]'
t 'r="\\<b"; [[ "ab" =~ $r ]]'
t 'r="a\\>"; [[ "ab" =~ $r ]]'
t 'r="a\\>"; [[ "a b" =~ $r ]]'
t 'r="\\bb"; [[ "a b" =~ $r ]]'
t 'r="\\Bb"; [[ "ab" =~ $r ]]'
t 'r="\\w+"; [[ "ab" =~ $r ]]; echo "$BASH_REMATCH"'
t 'r="\\W"; [[ "ab" =~ $r ]]'
t 'r="\\s"; [[ "a b" =~ $r ]]'
t 'r="\\S+"; [[ " ab " =~ $r ]]; echo "$BASH_REMATCH"'
t 'r="\\d"; [[ 1 =~ $r ]]'
t 'r="\\d"; [[ d =~ $r ]]'
t 'r="a{,2}"; [[ aa =~ ^$r$ ]]'
t 'r="a{,2}"; [[ aaa =~ ^$r$ ]]'
t 'r="a{2}"; [[ aa =~ ^$r$ ]]'
t 'r="a{1,}"; [[ aaaa =~ ^$r$ ]]'
t 'r="a{1}{2}"; [[ a =~ $r ]]'
t 'r="x\\{"; [[ "x{" =~ $r ]]'
t 'r="a\\{1\\}"; [[ "a{1}" =~ $r ]]'
t 'r="a)"; [[ "a)" =~ $r ]]'
t 'r="a**"; [[ a =~ $r ]]'
t 'r="()"; [[ a =~ $r ]]'
t 'r="a|"; [[ b =~ $r ]]'
t 'r="[[=a=]]"; [[ a =~ $r ]]'
t 'r="[[:upper:]]"; [[ aXb =~ $r ]]'
t 'r="[]a]"; [[ "]" =~ $r ]]'
t 'r="[^]a]"; [[ "]" =~ $r ]]'
t '[[ "é" =~ ^.$ ]]'
t '[[ "é" =~ ^..$ ]]'
t "[[ \$'a\\nb' =~ a.b ]]"
t "[[ \$'a\\nb' =~ ^b ]]"
t "[[ \$'a\\nb' =~ a\$ ]]"
t '[[ aB =~ [a-z]b ]]'
t 'shopt -s nocasematch; [[ aB =~ ^[a-z]b$ ]]; r=$?; shopt -u nocasematch; (exit $r)'
t 'shopt -s nocasematch; [[ ABC =~ abc ]]; r=$?; shopt -u nocasematch; (exit $r)'

echo '--- invalid regular expressions'
for r in '(' '[' '[a' '[[:alpha:' 'a{1' 'a{' '*' '^*' '{' '+a' 'a|*' '(*)' '[[:foo:]]' '\' 'a{2,1}' 'a{1,x}' '[b-a]' '(a)\2' '[[.foo.]]' 'a{99999}'; do
  t "r='$r'; [[ x =~ \$r ]]"
done
m 'BASH_REMATCH=(old); r="("; [[ x =~ $r ]]'
t 'r="("; [[ x =~ $r || y ]]'
t 'r="("; [[ y && x =~ $r ]]'
t 'r="("; [[ ! x =~ $r ]]'
t 'r="("; [[ x =~ $r ]] || echo "or $?"'
t 'eval "[[ x =~ \"(\" ]]"'
t 'eval "[[ \"a b\" =~ a b ]]"'
t 'eval "[[ \" x\" =~ ^[ ]*x ]]"'
t 'eval "[[ a =~ a&&b ]]"'
t 'eval "[[ a =~ a||b ]]"'

echo '--- xtrace'
set -x
[[ x =~ "a."b ]]
[[ x =~ a\.b ]]
r=a.b
[[ x =~ $r ]]
[[ x =~ a"(.)"b ]]
[[ x =~ "*?[\^()|+.{\$" ]]
[[ x =~ "]-!}@,#%:=/ " ]]
[[ x =~ ["^"a] ]]
[[ x =~ [a"]"] ]]
[[ x =~ "" ]]
set +x
