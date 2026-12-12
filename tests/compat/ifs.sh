# IFS juggling.
line="root:x:0:0:root:/root:/bin/bash"
IFS=: read -r user pass uid gid gecos home shell <<< "$line"
echo "$user $uid $home $shell"
old_ifs=$IFS
IFS=:
set -- $line
echo "$# fields, 6th=$6"
IFS=$old_ifs
# splitting with empty fields and whitespace IFS
data="a::b:"
IFS=: read -ra parts <<< "$data"; echo "${#parts[@]} [${parts[*]}]"
IFS=: ; set -f; arr=($data); set +f; IFS=$old_ifs; echo "${#arr[@]}"
data="  lead  and   trail  "
set -- $data; echo "$#: $1|$3"
# "$*" joins with the first IFS character
set -- a b c
IFS=,; echo "$*"; IFS=; echo "$*"; unset IFS; echo "$*"; IFS=$old_ifs
# local IFS in a function, newline splitting
lines() { local IFS=$'\n'; local -a l=($1); echo "${#l[@]} lines: ${l[1]}"; }
lines $'one\ntwo words\nthree'
# read with default IFS strips leading/trailing whitespace
printf '  spaced value  \n' | { read -r v; echo "[$v]"; }
printf '  spaced value  \n' | { IFS= read -r v; echo "[$v]"; }
# IFS with non-whitespace and whitespace mixed
IFS=' ,'; s='a , b,,c'; set -- $s; echo "$#: $*"; IFS=$old_ifs
# path search loop as in configure
as_save_IFS=$IFS; IFS=:
for dir in /nonexistent:/also/missing::/x; do
  IFS=$as_save_IFS
  test -z "$dir" && dir=.
  printf '[%s]' "$dir"
done; echo
IFS=$as_save_IFS
# read multiple vars, last gets the rest
read -r a b <<< "1 2 3 4"; echo "$a|$b"
# for over unquoted $@ vs "$@"
set -- "x y" z
for i in $@; do printf '(%s)' "$i"; done; echo
for i in "$@"; do printf '(%s)' "$i"; done; echo
# read: a separator is IFS whitespace around at most one other IFS
# character; the last variable loses one trailing separator
for s in "1:2:" "1:2::" "1:2 :" " 1 : 2 :: " "a b:" "1: :"; do
  IFS=': ' read -r a b <<< "$s"; printf '[%s][%s] ' "$a" "$b"
  IFS=: read -r a b <<< "$s"; printf '[%s][%s] ' "$a" "$b"
  IFS=': ' read -ra f <<< "$s"; printf '<%s>' "${f[@]}"; echo
done
