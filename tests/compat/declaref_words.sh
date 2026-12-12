# Here-documents in all positions, and word forms.
f() {
  cat <<A && cat <<B
a
A
b
B
  if cat <<C; then echo y; fi
c
C
  while read l; do echo $l; done <<D
d
D
  while cat <<E; do break; done
e
E
  cat <<F | cat <<G
f
F
g
G
  { cat <<H; } > /dev/null
h
H
  ( cat <<I )
i
I
  case x in x) cat <<J ;; esac
j
J
  cat <<K &
k
K
  echo next
  x=$(cat <<L
l
L
) y=1
  cat <<M; cat <<N
m
M
n
N
}
declare -f f
f() {
  echo $'a\tb\nc' $'it\'s' $'\x41é' $'\001' $'' $"loc" $'\''
  echo "a$'b'c" '$x' "\$x" "\\" "\a" "\
x"
  echo ${x:-$'\t'} ${x//$'\n'/ } "${x:-'q'}" "${x#'q'}"
  echo a\ b \* \? \[ \] \~ \# \& \; \| \< \> \( \) \{ \} \! \= \, \%
  echo ~ ~/ ~user a=~ "~" x~
  echo {a,b} {1..3}
  echo $((1+2)) $(( $x * 2 )) $(( "1" + 1 ))
  echo $1 ${10} $@ "$@" $* $# $? $$ $! $- $0 $_
  echo ${#} ${#x} ${#a[@]} ${!x} ${!a[@]} ${!pre*} ${!pre@}
  echo ${x:1:2} ${x: -1} ${x:(-1)} ${x::2}
  echo ${x^} ${x^^} ${x,} ${x,,} ${x~} ${x~~} ${x@U} ${x@Q} ${x@a}
  echo ${x%%.*} ${x%.*} ${x##*/} ${x#*/} ${x/a} ${x//a} ${x/#a/b} ${x/%a/b}
  a[1]=x a[$i]=y a+=(z) b=([k]=v [j]+=w)
  echo "${a[@]}" "${a[*]}" "${a[1]}" "${a[@]:1}"
  [[ $x == *.@(c|h) && ! $y =~ ^[0-9]+$ || -z ${z-} ]]
  (( i++ )); (( a[1] += 2 )); ((x=y?1:2))
  for ((i = 0; i < 10; i += 2)); do :; done
  for x; do :; done
  select y; do break; done
}
declare -f f
g() { :; }
declare -f g
h() { # just a comment
:
}
declare -f h
