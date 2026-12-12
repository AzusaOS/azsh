f() {
  echo >&2 2>&1 <&3 >&- 2>&- >&$x 2>&$x 3>&4- <&5- >|o <>f &>g &>>h 3<<<"s" {v}>x
  echo a |& cat
  x=( 1   "2"  [x]=3 ) y=$'a\'b' z=$"t"
  cat <<"EOF2"
hi
EOF2
  cat <<\E
x
E
  [[ ! ! x ]]; [[ ( x ) && ! -f y ]]
  echo `echo  a`
  echo "a\$b\"c" '$x' \' \  "$" a\ b
  for ((;;)); do :; done
  for i; do :; done
  for i in; do :; done
  function g { :; }
  time -p a | b
  ! a
  a & b &
  coproc foo { :; }
  coproc cat
}
declare -f
# Words as written: `\c` against 'c', backquotes, $'...' as '...'.
g() {
    case $1 in \!x | '!'y | \(\)) ;; help | h | \?) echo "${1//\//\\/}" ;; esac
    local IFS=' '$'\t'$'\n' d=$'\0' sep=`echo  a  b`
    [[ $x =~ ' '${y}' ' ]] && [[ ! -n $z || ( $a && ! $b ) ]]
    for ((i=1; i < 3; )); do :; done
}
declare -f g
# Command substitutions are laid out again, newlines kept.
h() {
    DEVS="$(for I in /dev/*; do
        if [ -e $I ]; then
            OLD=$IFS
            IFS='/';
            echo "$I"
        fi
    done)"
    x=$(case $1 in a) echo a;; *) echo b;; esac)
    y=$( (echo sub) ) z=$(while read l; do echo "$l"; done < <(echo in))
}
declare -f h
