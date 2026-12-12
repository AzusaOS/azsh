# declare -f output must stay valid (and equivalent) shell, as completion
# loaders and `typeset -f f | sed ...` tricks re-evaluate it.
f() {
    local wrapper="__git_wrap${2}" cur=${cur}x;
    COMPREPLY=($(compgen -W "${cur}ctrl-" -- "$cur"));
    printf "%s\n" "a\\b" "\$x" "\"q\"";
    local IFS=$'\n' tab=$'\t' sep='|';
    if [[ $cword > 1 && $cword < 9 ]]; then
        echo "$IFS$tab" | while IFS= read -r line; do
            echo "${line}";
        done;
    fi;
    case "${1}" in
        'a b' | \"*)
            echo quoted
        ;;
    esac
}
declare -f f
src=$(declare -f f)
eval "g${src#f}"
cur=ab
g 1
src2=$(declare -f g)
[ "$src" = "f${src2#g}" ] && echo same
# bash's layout: elif nested in else, `do` on its own line, here-documents
# with their delimiter as written
layout() {
    if [ "$1" = a ]; then echo a; elif [ "$1" = b ]; then echo b; else echo c; fi
    for x in 1 2; do echo $x; done
    for ((i = 0 ; i < 2 ; i++ )); do :; done
    select s in a b; do break; done
    case $1 in a) ;; *) echo other;; esac
    cat <<-EOF
	tab-stripped $1 \$literal
	EOF
    echo after-heredoc
    cat <<'X'
quoted $1
X
}
declare -f layout
