# sed/awk-free string manipulation.
path=/usr/local/lib/libfoo.so.1.2.3
echo "${path##*/} ${path%/*} ${path#/*/} ${path%%.*}"
echo "${path/lib/LIB} ${path//lib/LIB} ${path/#\/usr/USR} ${path/%3/THREE}"
s="Hello World"
echo "${s^^} ${s,,} ${s^} ${s~~} ${#s} ${s:6} ${s:0:5} ${s: -5:3} ${s:(-3)}"
v=; echo "[${v:-default}] [${v-unset-only}] [${u-unset}] [${s:+alt}] [${v:+alt}]"
: ${w:=assigned}; echo "$w"
# trimming whitespace without external commands
str=$'  \t padded text \t '
trimmed=${str#"${str%%[![:space:]]*}"}
trimmed=${trimmed%"${trimmed##*[![:space:]]}"}
echo "[$trimmed]"
# split on a delimiter with parameter expansion
csv="a,b,,c"
rest=$csv
while [ -n "$rest" ]; do
  case $rest in
    *,*) field=${rest%%,*}; rest=${rest#*,} ;;
    *) field=$rest; rest= ;;
  esac
  printf '<%s>' "$field"
done; echo
# repeat a string, pad, and check prefixes
printf -v line '%*s' 10 ''; echo "[${line// /-}]"
[[ $path == /usr/* ]] && echo "under /usr"
[[ $path =~ lib([a-z]+)\.so\.([0-9]+) ]] && echo "match ${BASH_REMATCH[0]} ${BASH_REMATCH[1]} ${BASH_REMATCH[2]}"
re='^([0-9]+)\.([0-9]+)(\.([0-9]+))?$'
for ver in 1.2 1.2.3 x.y; do
  if [[ $ver =~ $re ]]; then echo "$ver: major=${BASH_REMATCH[1]} minor=${BASH_REMATCH[2]} patch=${BASH_REMATCH[4]:-0}"; else echo "$ver: no"; fi
done
# version comparison by fields
vercmp() {
  local IFS=.
  local -a a=($1) b=($2)
  local i
  for ((i = 0; i < ${#a[@]} || i < ${#b[@]}; i++)); do
    (( ${a[i]:-0} > ${b[i]:-0} )) && { echo gt; return; }
    (( ${a[i]:-0} < ${b[i]:-0} )) && { echo lt; return; }
  done
  echo eq
}
vercmp 1.10 1.9; vercmp 2.0 2.0.0; vercmp 1.2.3 1.3
# character loops and ord/chr
word=abc
for ((i = 0; i < ${#word}; i++)); do printf '%s:%d ' "${word:i:1}" "'${word:i:1}"; done; echo
printf -v ch "\\x$(printf %x 66)"; echo "chr=$ch"
# case conversion with declare
declare -u up=shout; declare -l low=QUIET; echo "$up $low"
# quoting transformations
q="a 'b' \$c"
echo "${q@Q}"
arr=(x 'y z'); echo "${arr[@]@Q}"
echo "${path@U}"
# basename/dirname emulation
f=/a/b/c.txt; base=${f##*/}; dir=${f%/*}; ext=${base##*.}; stem=${base%.*}
echo "$dir $base $stem $ext"
# substring replacement with patterns and anchors
x="aaa-bbb-aaa"
echo "${x/a*-/X} ${x//a/} ${x//[ab]/.} ${x/#a/^} ${x/%a/$}"
# [[ ]] integer comparisons take arithmetic expressions
n=3; [[ n*2 -eq 6 && x -eq 0 && " 4 " -ge 4 ]] && echo "arith operands"
[[ 1+ -gt 0 ]]; echo "bad expression: $?"
