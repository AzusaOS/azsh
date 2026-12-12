# $'...' as bash decodes it: \u and \U (UTF-8), \cX, octal and hex, and
# the string cut at a NUL byte. Also ${v@E}, and unknown @ operators.
show() { printf '%s' "$@" | /usr/bin/od -An -c | while read -r l; do echo "$l"; done; }
show $'☺' $'\U0001F600' $'é' $'\cA' $'\c?' $'\c[' $'\ca'
show $'\c\\' $'\c' $'\u' $'\uzz' $'\U110000' $'\ud800' $'\UFFFFFFFF'
show $'a\0b' $'\x00z' $'\u0000y' $'\c@q' $'ab\x00'
x=$'ab\0cd'; echo ${#x}
x='a\x00b\tc'; y=${x@E}; echo ${#y}
show $'\x41\x4a' $'\101' $'\0101' $'a\'b' $'\q' $'\\' $'\e[1m'
t() { (exec -a x "$BASH" -c "$1"); echo "[$?]"; }
t 'echo ${x@Z}; echo after'
t 'x=1; echo ${x@Z}; echo after'
t 'x=1; echo ${x@}; echo after'
t 'echo "[${x@QQ}]"; echo after'
t 'x=(a b); echo ${x[@]@Z}'
t 'echo ${@@Z} ${1@Z}; set -- a; echo ${@@Z}'
t 'echo ${x!}; echo after'
