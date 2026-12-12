# complete/compgen/compopt: spec printing, errors and usage lines.
complete -r nosuch; echo "r on no table: $?"
complete -o nospace -A function -a -G '*.c' -W 'a b' -C 'my cmd' -F fn -X '!*.x' -P pre -S suf foo
complete -p foo
complete -C ls bar
complete -W "it's" -P '' y
complete -F f 'a b' 'x*'
complete -E; complete -D -F f; complete -I -W w
complete -A variable -A user -A stopped -A signal -A shopt -A setopt -A service \
  -A running -A keyword -A job -A hostname -A helptopic -A group -A function \
  -A file -A export -A enabled -A disabled -A directory -A command -A builtin \
  -A binding -A arrayvar -A alias -o bashdefault -o default -o dirnames \
  -o filenames -o fullquote -o noquote -o nosort -o nospace -o plusdirs all
complete -p
complete -r a nosuch; echo "r: $?"
complete -p nosuch; echo "p: $?"
compopt -o nospace 'a b'; compopt 'a b'
compopt -D; echo "compopt -D: $?"
complete -DE -o default; complete -p -D; complete -p -E
complete -r; complete -p; echo "after -r: $?"
complete -o nospace; echo "no name: $?"
complete -z; echo $?
complete -A; echo $?
complete -o bad x; echo $?
compgen -A bogus; echo $?
compgen -p; echo $?
compgen -o; echo $?
compopt -a; echo $?
compopt -o; echo $?
compopt -o nospace; echo $?
compgen -V arr -W 'x y'; declare -p arr
compgen -V 1x -W a; echo $?
# Aliases; arrays and variables declared without a value are not listed.
shopt -s expand_aliases
alias ll=ls lx=y
compgen -a l
q() { while read -r l; do case $l in *q) echo "$l";; esac; done; }
declare xq; declare -a yq; declare -A wq; export zq; arr2q=() ; vq=1
compgen -v | q
compgen -e | q
compgen -A arrayvar | q
f() { local lq; declare -a mq; compgen -v | q; }; f
