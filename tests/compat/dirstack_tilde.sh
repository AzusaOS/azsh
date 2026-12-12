# Tilde forms of the directory stack, and `dirs -v N`.
cd /
pushd /dev >/dev/null
pushd /proc >/dev/null
echo ~0 ~1 ~2 ~3 ~+1 ~+2 ~-0 ~-2 ~-3 ~-1/x ~-x ~+x
x=~1:~2; echo $x
echo {~1,~-1}
echo "~1" '~2' \~1
dirs -v -1
dirs -v +0
dirs -p +2
dirs -l -v
DIRSTACK[1]=/etc; dirs
popd -n >/dev/null; dirs
dirs -c; dirs; echo ~1
