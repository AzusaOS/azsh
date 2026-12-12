# Runtime error messages of builtins and redirections.
cd /nonexistent; echo $?
cd /etc/passwd; echo $?
OLDPWD= cd -; echo $?
pushd; echo $?
popd; echo $?
x=$(< /nonexistent); echo $?
: < /nonexistent; echo $?
echo > /; echo $?
echo hi > /dev/null/x; echo $?
: <&5; echo $?
: >&5; echo $?
: 5<&-; echo $?
exec 99>&-; echo $?
: < /etc; echo $?
read x < /etc; echo $?
. /etc; echo $?
. /nonexistent; echo $?
/etc; echo $?
/etc/passwd; echo $?
./nonexistent; echo $?
nonexistent_cmd_x; echo $?
'' ; echo $?
"$empty"; echo $?
hash -r nonexistent_y; echo $?
hash nonexistent_z; echo $?
type nonexistent_w; echo $?
command -v nonexistent_v; echo $?
command nonexistent_u; echo $?
builtin nonexistent_t; echo $?
enable nonexistent_s; echo $?
enable -n nonexistent_s; echo $?
help nonexistent_r; echo $?
umask 999; umask -S 0x; umask u=q; echo $?
ulimit -n abc; echo $?
ulimit -Q; echo $?
trap 'x' NOPE; echo $?
kill -9; echo $?
kill %9; echo $?
wait %9; echo $?
fg; echo $?
bg; echo $?
jobs %9; echo $?
disown %9; echo $?
getopts; echo $?
getopts a; echo $?
set -o nope; echo $?
set +o nope; echo $?
shopt nope; echo $?
shopt -s nope; echo $?
declare -Z; echo $?
declare -a x=1 2>&1; echo $?
local x; echo $?
let; echo $?
let 1/0; echo $?
echo $((1/0)); echo $?
echo $((1+)); echo $?
x=; echo ${x:?empty}; echo $?
echo ${y?unset}; echo $?
echo ${#@:1}; echo $?
echo ${!}; echo ${!x}; echo $?
printf; echo $?
printf '%d\n' abc; echo $?
printf '%z\n' 1; echo $?
read -t abc x; echo $?
read -n -1 x; echo $?
read -u 99 x; echo $?
mapfile -u 99 a; echo $?
caller 99; echo $?
exit abc
