recho() { local i=1 a; printf '%s' "$#:"; for a; do printf "<%s>" "$a"; done; echo; }
set -- a "" b
IFS=:; recho $@; recho $*
set -- "a:" b
recho $@; recho $*
set -- ":a" b
recho $@; recho $*
set -- "a:" ":b"
recho $@; recho $*
IFS=' :'
set -- "a:" ":b"
recho $@; recho $*
set -- "a " " b"
recho $@; recho $*
IFS=:
x=("a:" ":b"); recho ${x[@]} ${x[*]}
IFS="'"
arr=("'a'" "'b'" "'c'")
recho ${arr[@]}
recho "${arr[@]}"
unset IFS
# ${IFS:=-}: its own value is split with the IFS from before.
set -f -- a b c
unset -v IFS
printf '<%s> ' ${*}${IFS=}${*}${IFS:=-}"${*}"
echo
set -f -- a 'b c' d
unset -v IFS
printf '<%s> ' ${*}${IFS=}${*}${IFS:=-}"${*}"
echo
unset IFS
set +f
# "${a[@]:+x}" of a=('') is one empty word; of a=() none.
a[0]=; recho "${a[@]:+x}"
set -- ""; recho "${@:+x}"
set --; recho "${@:+x}"
a=(); recho "${a[@]:+x}"
