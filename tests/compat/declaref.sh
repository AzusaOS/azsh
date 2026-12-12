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
