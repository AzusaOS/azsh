# [[ ]] syntax errors found token by token, newlines and the end of the
# input inside [[ ]], and test -v details (docs/spec/test.md, 3.8 and 5.8).
t() { local c_=$1; eval "$c_"; printf '%s => %s\n' "$c_" "$?"; }

echo '--- errors before the ]]'
t "eval '[[ -n XX & ]'"
t "eval '[[ ( -t X ) ]'"
t "eval '[[ 4 & ]]'"
t "eval '[[ 4 > & ]]'"
t "eval '[[ & ]]'"
t "eval '[[ -Q 7 ]]'"
t "eval '[[ -n < ]]'"
t "eval '[[ x || || y ]]'"
t "eval '[[ ( x y ]]'"
t "eval '[[ ( && ]]'"
t "eval '[[ ( ]]'"
t "eval '[[ ( ( x ) ]]'"
t "eval '[[ ( x ) y ]]'"

echo '--- newlines'
t 'eval "[[ x
]]"'
t 'eval "[[ -n
x ]]"'
t 'eval "[[ x =
x ]]"'
t 'eval "[[ ( x
) ]]"'
t '[[ ( x )
]]'
t '[[ -n x
]]'
t '[[ x == y
]]'
t '[[ !
x ]]'
t '[[ x &&
y ]]'

echo '--- end of input'
t "eval '[[ x &&'"
t "eval '[[ ('"
t "eval '[[ ( -n xx'"
t "eval '[[ ( -n xx )'"
t "eval '[[ -n'"
t "eval '[[ x'"

echo '--- operands that look like operators'
t '[[ -n ! ]]'
t '[[ x = ! ]]'
t '[[ -z ! ]]'
t '[[ ! -n ! ]]'

echo '--- test -v'
t 'set -- a; [ -v " 1" ]'
t 'set -- a; [ -v "1 " ]'
t 'set -- a; [ -v +1 ]'
t 'set -- a; [ -v -1 ]'
t 'set -- a; [ -v -0 ]'
t 'set -- a; [ -v 2 ]'
t "declare -A h=([k]=v); [ -v 'h[\"k\"]' ]"
t "declare -A h=([k]=v); [ -v \"h['k']\" ]"
t 'declare -A h=([k]=v); k=k; [ -v "h[\$k]" ]'
t 'declare -A h=([k]=v); k=k; [[ -v "h[\$k]" ]]'
t 'declare -A h=(["a b"]=v); [ -v "h[a b]" ]'
t 'a=(x); [ -v "a[0]]" ]'
t 'a=(x); [ -v "a[0]x" ]'

echo '--- regex: a bracket at the end'
t 'r="a["; [[ x =~ $r ]]'
t 'r="[^"; [[ x =~ $r ]]'
t 'r="[]"; [[ x =~ $r ]]'
