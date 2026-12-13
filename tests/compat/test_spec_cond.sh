# [[ ]]: operand expansion, pattern matching, < and >, arithmetic operands,
# && || ! ( ), run-time errors and xtrace (docs/spec/test.md, section 5).
t() { local c_=$1; eval "$c_"; printf '%s => %s\n' "$c_" "$?"; }

echo '--- single words and unary'
t '[[ x ]]'
t '[[ "" ]]'
t '[[ -n x ]]'
t '[[ -z "" ]]'
t '[[ = ]]'
t '[[ -n = ]]'
t '[[ -eq ]]'
t '[[ -nt ]]'
t '[[ -- ]]'
t '[[ -n ! ]]'
t '[[ -n -a ]]'
t '[[ "-n" ]]'
t '[[ "-n" == -n ]]'
t '[[ "-f" = "-f" ]]'
t '[[ "(" ]]'
t '[[ \( ]]'
t '[[ \! ]]'
t "[[ '!' ]]"
t '[[ x=y ]]'
t '[[ x==y ]]'
t '[[ -a / ]]'
t '[[ -e / && -d / ]]'
t '[[ / -ef /. ]]'
t '[[ -f -- ]]'
t '[[ -o nosuch ]]'
t '[[ -o hashall ]]'
t 'x=1; [[ -v x ]]'
t 'a=(x); [[ -v a[0] ]]'
t 'a=(x); [[ -v a[1] ]]'
t 'a=(x); [[ -v a[-5] ]]; echo "st $?"'

echo '--- expansion: no splitting, no globbing'
: > f1
t 'x="a b"; [[ $x = "a b" ]]'
t 'x="a  b"; [[ -n $x ]] && echo "[$x]"'
t 'x="*"; [[ $x = "*" ]]'
t 'x=""; [[ -n $x ]]'
t 'x=""; [[ $x ]]'
t 'unset x; [[ $x == "" ]]'
t 'set -- a b; [[ $@ == "a b" ]]'
t 'set -- a b; [[ "$@" == "a b" ]]'
t 'set -- a b; [[ $* == "a b" ]]'
t 'IFS=-; set -- a b; [[ $* == a-b ]]; r=$?; unset IFS; (exit $r)'
t 'IFS=-; set -- a b; [[ $@ == "a b" ]]; r=$?; unset IFS; (exit $r)'
t 'set --; [[ "$@" == "" ]]'
t 'a=(1 2); [[ ${a[@]} == "1 2" ]]'
t '[[ {a,b} == "{a,b}" ]]'
t '[[ f* == "f*" ]]'
t '[[ $(echo a b) == "a b" ]]'
t 'x=1; [[ $((x+1)) == 2 ]]'
t '[[ "\$x" == \$x ]]'
t '[[ $"x" == x ]]'
t "[[ \$'\\t' == \$'\\t' ]]"
t 'HOME=/h; [[ ~ == /h ]]'
t 'HOME=/h; [[ ~/x == /h/x ]]'
t 'HOME=/h; [[ x=~ == x=/h ]]'
t 'HOME=/h; [[ x:~ == x:/h ]]'
t 'HOME=/h; [[ /h == ~ ]]'
t 'HOME=/h; [[ "~" == ~ ]]'
t 'HOME=/h; [[ /h =~ ~ ]]'
t '[[ x || $(echo side1 >&2) ]]'
t '[[ "" || $(echo side2 >&2) ]]'
t '[[ "" && $(echo side3 >&2) ]]'
t '[[ x && $(echo side4 >&2) ]]'
t 'f() { return 3; }; [[ $(f) ]]'
(set -u; [[ -n $nosuch ]]; echo not reached)
echo "status $?"
(unset x; [[ ${x?oops} ]]; echo not reached)
echo "status $?"
([[ a == ${x!} ]]; echo not reached)
echo "status $?"

echo '--- patterns'
t '[[ abc == a* ]]'
t '[[ abc = a?c ]]'
t '[[ abc != a* ]]'
t '[[ abc != b* ]]'
t '[[ abc == "a*" ]]'
t '[[ "a*" == "a*" ]]'
t '[[ abc == a\* ]]'
t '[[ "a*" == a\* ]]'
t "[[ 'a*' == 'a'* ]]"
t '[[ a* == abc ]]'
t 'p="a*"; [[ abc == $p ]]'
t 'p="a*"; [[ abc == "$p" ]]'
t 'p="a*"; [[ "a*" == "$p" ]]'
t 'p="a\\*"; [[ "a*" == $p ]]'
t 'p="a\\*"; [[ ab == $p ]]'
t '[[ a/b == a*b ]]'
t '[[ a/b == a?b ]]'
t '[[ .x == * ]]'
t '[[ "" == * ]]'
t '[[ "" == ? ]]'
t '[[ a == [[:alpha:]] ]]'
t '[[ 1 == [[:alpha:]] ]]'
t '[[ a == [!b] ]]'
t '[[ a == [^b] ]]'
t '[[ b == [!b] ]]'
t '[[ "]" == []] ]]'
t '[[ a == [ ]]'
t '[[ "[" == [ ]]'
t '[[ "[a" == [a ]]'
t '[[ b == [a-c] ]]'
t '[[ b == [a"-"c] ]]'
t '[[ - == [a"-"c] ]]'
t '[[ b == ["!"a] ]]'
t '[[ "!" == ["!"a] ]]'
t '[[ ab == a\b ]]'
t "[[ 'a\\b' == 'a\\b' ]]"
t '[[ "a\\b" == a\\b ]]'
t 'shopt -u extglob; [[ abc == @(abc|x) ]]'
t 'shopt -u extglob; [[ abc == +(a|b|c) ]]'
t 'shopt -u extglob; [[ abc == !(x) ]]'
t 'shopt -u extglob; [[ abc == !(abc) ]]'
t 'shopt -u extglob; [[ abc == ?(abc) ]]'
t 'shopt -u extglob; [[ "" == *(x) ]]'
t 'shopt -u extglob; p="@(abc|x)"; [[ abc == $p ]]'
t 'shopt -u extglob; [[ abc == "@(abc|x)" ]]'
t 'shopt -s nocasematch; [[ ABC == abc ]]; r=$?; shopt -u nocasematch; (exit $r)'
t 'shopt -s nocasematch; [[ ABC == a* ]]; r=$?; shopt -u nocasematch; (exit $r)'
t 'shopt -s nocasematch; [[ ABC == "abc" ]]; r=$?; shopt -u nocasematch; (exit $r)'
t 'shopt -s nocasematch; [[ ABC != abc ]]; r=$?; shopt -u nocasematch; (exit $r)'
t 'shopt -s nocasematch; [[ B == [a-c] ]]; r=$?; shopt -u nocasematch; (exit $r)'
t 'shopt -s nocasematch; [[ abc < ABC ]]; r=$?; shopt -u nocasematch; (exit $r)'
t 'shopt -s nocasematch; [ ABC = abc ]; r=$?; shopt -u nocasematch; (exit $r)'
t 'shopt -s nocaseglob; [[ A == a ]]; r=$?; shopt -u nocaseglob; (exit $r)'
t '[[ ABC == abc ]]'

echo '--- < and >'
t '[[ a < b ]]'
t '[[ b < a ]]'
t '[[ a > b ]]'
t '[[ a < a ]]'
t '[[ A < a ]]'
t '[[ a < B ]]'
t '[[ ab < abc ]]'
t '[[ "" < a ]]'
t '[[ 5 < 10 ]]'
t '[[ "a b" < "a-b" ]]'
t "[[ \$'\\xff' > a ]]"
t "[[ \$'\\xc3\\xa9' > z ]]"
t 'x="a b"; [[ $x < "a c" ]]'

echo '--- arithmetic operands'
t '[[ 1 -eq 1 ]]'
t '[[ 1+1 -eq 2 ]]'
t '[[ 5 -lt 10 ]]'
t '[[ -1 -lt 0 ]]'
t '[[ 2 -ge 3 ]]'
t '[[ 3 -ne 3 ]]'
t '[[ 3 -le 3 ]]'
t '[[ 4 -gt 3 ]]'
t 'x=3; [[ x -eq 3 ]]'
t 'x=3; [[ x*2 -gt 5 ]]'
t 'x=y; y=7; [[ x -eq 7 ]]'
t '[[ "" -eq 0 ]]'
t '[[ " " -eq 0 ]]'
t 'unset abc; [[ abc -eq 0 ]]'
t '[[ 0x10 -eq 16 ]]'
t '[[ 010 -eq 8 ]]'
t '[[ 2#101 -eq 5 ]]'
t '[[ 1,2 -eq 2 ]]'
t 'unset a; [[ a=5 -eq 5 ]]; echo "a=$a"'
t 'i=0; [[ i++ -eq 0 && i -eq 1 ]]; echo "i=$i"'
t 'unset i; [[ 1 -eq 2 && $((i=5)) ]]; echo "i=$i"'
t '[[ 9223372036854775808 -eq 0 ]]'
t '[[ 9223372036854775807+1 -lt 0 ]]'
t '[[ 1/0 -eq 1 ]]'
t '[[ 1.5 -eq 1 ]]'
t '[[ "(1" -eq 1 ]]'
t '[[ "x+" -eq 1 ]]'
t '[[ 1 -eq 1/0 ]]'
t '[[ 1/0 -eq 1 || x ]]'
t '[[ x && 1/0 -eq 1 ]]'
t '[[ ! 1/0 -eq 1 ]]'
t '[[ 1/0 -eq 1 ]] || echo or'
t 'if [[ 1/0 -eq 1 ]]; then :; else echo else; fi'
(set -e; [[ 1/0 -eq 1 ]]; echo not reached)
echo "status $?"
(set -u; [[ nosuch -eq 0 ]]; echo not reached)
echo "status $?"

echo '--- logic'
t '[[ -n x && -z "" ]]'
t '[[ -n x && -z x ]]'
t '[[ "" || x ]]'
t '[[ "" || "" ]]'
t '[[ x = x || x = y && x = z ]]'
t '[[ x || "" && "" ]]'
t '[[ ( x || "" ) && "" ]]'
t '[[ ! "" && ! "" ]]'
t '[[ ! x || x ]]'
t '[[ ! x = y ]]'
t '[[ ! ( x = x ) ]]'
t '[[ ! ( "" ) ]]'
t '[[ ! ! x ]]'
t '[[ ! ! ! x ]]'
t '[[ (x) ]]'
t '[[ ( = ) ]]'
t '[[ -n x && ( -z x || -n y ) ]]'
t '[[ x &&
y ]]'

echo '--- status 2 from -t'
t '[[ -t x ]]'
t '[[ -t "" ]]'
t '[[ -t 1+0 ]]'
t '[[ -t " 1 " ]]'
t '[[ -t 0 ]]'
t '[[ -t x || y ]]'
t '[[ y && -t x ]]'
t '[[ ! -t x ]]'
t '[[ ( -t x ) || y ]]'
t '[[ -t x && $(echo side5 >&2) ]]'
t '[[ -t x ]] || echo "or $?"'
(set -e; [[ -t x ]]; echo not reached)
echo "status $?"

echo '--- syntax errors'
t 'eval "[[ ]]"'
t 'eval "[[ x y ]]"'
t 'eval "[[ x -a y ]]"'
t 'eval "[[ x -o y ]]"'
t "eval '[[ \"-n\" x ]]'"
t "eval '[[ x \"==\" y ]]'"
t 'op="=="; eval "[[ x \$op x ]]"'
t 'eval "[[ -f ]]"'
t 'eval "[[ x = ]]"'
t 'eval "[[ -f = x ]]"'
t 'eval "[[ ! = x ]]"'
t 'eval "[[ ( x ]]"'
t 'eval "[[ x ) ]]"'
t 'eval "[[ ( ) ]]"'
t 'eval "[[ ! ]]"'
t 'eval "[[ x && ]]"'
t 'eval "[[ && x ]]"'
t 'eval "[[ -n x y ]]"'
t 'eval "[[ x = y z ]]"'
t 'eval "[[ x = ( ]]"'
t 'eval "[[ -z ( ]]"'

echo '--- xtrace'
set -x
[[ x ]]
[[ "" ]]
[[ "a b" ]]
[[ -f "" ]]
[[ ! x = y && ! -n "" ]]
[[ ! ! x ]]
[[ ! ! ! x ]]
[[ ! ( x ) ]]
[[ ! ( ! x ) ]]
[[ ! ( x && ! y ) ]]
[[ ( x == y ) ]]
[[ "" ]] || [[ x ]]
[[ x || $(echo hidden) ]]
[[ "a*" == x ]]
[[ x = "*"? ]]
p="a*"
[[ x = $p ]]
[[ x == "a-b.c" ]]
[[ x == "*?[]\-!^()|.#%:=" ]]
[[ x == "@+{}$~,/&<>; " ]]
[[ x == "" ]]
[[ x != [ab] ]]
[[ "it's" == it\'s ]]
[[ 1+1 -eq 2 ]]
[[ "" -eq 0 ]]
[[ "" < x ]]
[[ $'a\tb' == x ]]
set +x
