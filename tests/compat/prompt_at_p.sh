# ${x@P}: the bash version, the history number in POSIX mode.
x='[\v]'; echo "${x@P}"
echo "${BASH_VERSINFO[0]}.${BASH_VERSINFO[1]}"
x='!!:\!:!'
echo "${x@P}"
set -o posix
echo "${x@P}"
set +o posix
# An empty value is replaced when the pattern matches it.
var=
echo "[${var/#/x}] [${var/*/x}] [${var//*/x}] [${var/%/x}] [${var//?/x}]"
