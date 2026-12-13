shopt -s expand_aliases
# BASH_ALIASES refuses a bad alias name.
BASH_ALIASES['\$']=xx
echo $?
alias
# Digits at the end of an alias are a word, not a descriptor.
alias foo='echo 0'
foo>&2
# The target of a redirection after an alias ending in a blank is
# checked for an alias.
a2() { echo "a2: $*"; }
alias file='/dev/null ;'
alias e=echo
alias foo='a2 '
alias c='< '
alias x=xtra
foo c file e x
unalias -a
# POSIX mode: a reserved word is never an alias.
set -o posix
alias al=" "
alias for=echo
al for foo in v
do echo foo=$foo
done
