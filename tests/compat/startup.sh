# What a script sees of its own shell, as profile/bashrc files test it.
[ -z "$PS1" ] && echo "PS1 unset: not interactive"
echo "PS2=${PS2-unset} PS4=${PS4-unset}"
case $- in *i*) echo interactive ;; *) echo "not interactive (\$- has no i)" ;; esac
shopt -q login_shell || echo "not a login shell"
[[ $- == *h* ]] && echo "hashall on"
echo "IFS=${IFS@Q} OPTIND=$OPTIND"
echo "BASH_SUBSHELL=$BASH_SUBSHELL $(echo "in subst: $BASH_SUBSHELL")"
( echo "in subshell: $BASH_SUBSHELL"; ( echo "nested: $BASH_SUBSHELL" ) )
umask 022; umask; umask -S; umask -p
umask u=rwx,g=rx,o=; umask; umask g-x,o+r; umask -S; umask a=,u=rw; umask
umask u=q; umask -x
# set -o posix sets POSIXLY_CORRECT
set -o posix; echo "POSIXLY_CORRECT=$POSIXLY_CORRECT"; set +o posix; echo "${POSIXLY_CORRECT-unset}"
# shopt -o reads the set -o options; set -n stops at once
set -o pipefail; shopt -o pipefail; shopt -oq pipefail && echo "pipefail on"; set +o pipefail
set -n; echo "not run under set -n"
