# Builtin error messages and usage lines, as bash prints them.
alias -Q
bg -Q
bind -Q
break -Q
builtin -Q
caller -Q
cd -Q
command -Q
compgen -Q
complete -Q
compopt -Q
continue -Q
declare -Q
dirs -Q
disown -Q
echo -Q
enable -Q
eval -Q
exec -Q
exit -Q
export -Q
false -Q
fc -Q
fg -Q
getopts -Q
hash -Q
help -Q
history -Q
jobs -Q
kill -Q
let -Q
local -Q
logout -Q
mapfile -Q
popd -Q
printf -Q
pushd -Q
pwd -Q
read -Q
readarray -Q
readonly -Q
return -Q
set -Q
shift -Q
shopt -Q
source -Q
suspend -Q
test -Q
times -Q
trap -Q
true -Q
type -Q
typeset -Q
ulimit -Q
umask -Q
unalias -Q
unset -Q
wait -Q
umask 999
dirs +5
source
[[ 1 -eq a ]]
echo st=$?
caller x
echo x >&-
echo x > /dev/full
printf x >&-
pwd >&-
type echo > /dev/full
echo end
dirs +5; dirs -3; pushd +2; popd +3; popd -1; echo $?
pushd -n /tmp >/dev/null
dirs +5; pushd +3; popd +4
echo "echo sourced \"\$@\"" > inc.sh
. nonexist_zz
echo after $?
source -p /nonexistent foo
echo after $?
source -p . inc.sh y
source -pfoo inc.sh
source -- inc.sh z
source -x
. -p
source
command . nonexist_zz
echo $?
f(){ return abc; echo no; }; f; echo $?
g(){ return 1 2; echo no2; }; g; echo $?
return x
echo $?
h(){ return -- 3; }; h; echo $?
k(){ return -3; }; k; echo $?
f() { exit 3 4; echo in $?; }; f; echo after $?
return 1 2; echo same $?
echo next $?
