# What a script sees of its own shell, as profile/bashrc files test it.
[ -z "$PS1" ] && echo "PS1 unset: not interactive"
echo "PS2=${PS2-unset} PS4=${PS4-unset}"
case $- in *i*) echo interactive ;; *) echo "not interactive (\$- has no i)" ;; esac
shopt -q login_shell || echo "not a login shell"
[[ $- == *h* ]] && echo "hashall on"
echo "IFS=${IFS@Q} OPTIND=$OPTIND"
