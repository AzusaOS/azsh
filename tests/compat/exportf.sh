# Functions exported to child processes (`export -f`, `declare -fx`) as
# BASH_FUNC_name%%=() { body }, imported back at startup.
t() { (exec -a x "$BASH" -c "$1"); echo "[$?]"; }
f() { echo "hi $1"; for i in 1 2; do echo $i; done; }
g() ( echo sub )
h() if true; then echo h; fi > /dev/null
export -f f g h
/usr/bin/env | while IFS= read -r l; do case $l in BASH_FUNC*|' '*|'}'*) echo "$l";; esac; done | LC_ALL=C /usr/bin/sort
"$BASH" -c 'f x; g; h'
declare -F
declare -Fx
export -f
declare -f | /usr/bin/head -3
export -fn g
declare -F g; declare -F
export -f nope; echo $?
declare -fx nope; echo $?
readonly -f h
declare -F
unset -f h; echo $?
{ h() { :; }; echo $?; } 2>/dev/null
readonly -f
declare +f f; echo $?
/usr/bin/env 'BASH_FUNC_k%%=() { echo k; }' "$BASH" -c 'k; declare -F'
/usr/bin/env 'BASH_FUNC_k%%=() { echo k; }' "$BASH" -p -c 'k; declare -F' 2>/dev/null; echo $?
/usr/bin/env 'BASH_FUNC_k%%=echo x' 'BASH_FUNC_a-b%%=() { echo ab; }' "$BASH" -c 'declare -F; a-b'
/usr/bin/env 'BASH_FUNC_a-b%%=() { echo ab; }' "$BASH" --posix -c 'declare -F; /usr/bin/env | while IFS= read -r l; do case $l in BASH_FUNC_a*) echo "$l";; esac; done' 2>&1 | while IFS= read -r l; do echo "${l#*: }"; done
/usr/bin/env 'BASH_FUNC_g%%=() { echo g; }; echo INJ' "$BASH" -c 'g; echo $?' 2>&1 | while IFS= read -r l; do echo "${l#*: }"; done
/usr/bin/env 'BASH_FUNC_k%%=() { echo k; }
k2() { echo k2; }' "$BASH" -c 'k; k2' 2>&1 | while IFS= read -r l; do echo "${l#*: }"; done
/usr/bin/env 'a-b=1' "$BASH" -c 'set | while IFS= read -r l; do case $l in a-b*) echo "$l";; esac; done; /usr/bin/env | while IFS= read -r l; do case $l in a-b*) echo "$l";; esac; done'
