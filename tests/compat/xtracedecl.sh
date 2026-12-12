# set -x tracing of declaration builtins with array assignments: each
# array first, as name=(...), then the command with the bare name.
set -x
declare -A a=([k]=v [k2]="x y")
declare -a b=(1 "2 3")
c=(4 5); c+=(6)
declare -i n=(1+1)
typeset g=(1)
declare -A c2=()
export d=(1)
declare -r r=(1) s=2
f() { local l=(1 2) m=3; }
f
declare x=(1) y z=2 w=(3)
declare a[1]=2
readonly q=(1 2)
declare c+=(7 "$(echo 8)")
X=1 declare v=(1)
declare -a "u=(1 2)"
