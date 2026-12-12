# Arrays, indexed and associative.
a=(one two "three four")
a+=(five)
echo "${#a[@]} ${a[2]} ${a[-1]} ${!a[*]}"
unset 'a[1]'
echo "${#a[@]} ${!a[@]} ${a[@]:1:2}"
for i in "${!a[@]}"; do printf '%s=%s;' "$i" "${a[i]}"; done; echo
declare -A m=([key]=val [other key]=2)
m[x]=y
for k in $(printf '%s\n' "${!m[@]}" | { mapfile -t ks; IFS=$'\n'; echo "${ks[*]}"; }); do :; done
keys=("${!m[@]}"); n=${#keys[@]}
echo "assoc has $n keys, other key=${m[other key]}, x=${m[x]}"
[[ -v m[key] ]] && echo "key set"
[[ -v m[nope] ]] || echo "nope unset"
unset 'm[key]'; echo "${#m[@]}"
# array slices and patterns over elements
b=(apple banana cherry)
echo "${b[@]#?}" "${b[@]/an/AN}" "${b[@]^}"
echo "${b[*]:1}"
# sparse arrays and arithmetic indices
c=(); c[5]=five; c[10]=ten; i=2
echo "${#c[@]} ${!c[@]} ${c[i*5]}"
# copying, joining and passing arrays
copy=("${b[@]}"); joined=$(IFS=,; echo "${copy[*]}"); echo "$joined"
f() { local -n ref=$1; ref+=(added); echo "${#ref[@]}"; }
f copy; echo "${copy[-1]}"
# declare -p output
declare -a d=([0]=x [3]='y z'); declare -p d
declare -A e=([a]=1); declare -p e
# mapfile and read -a
mapfile -t lines <<'X'
first
second line
X
echo "${#lines[@]}: ${lines[1]}"
read -ra words <<< "w1 w2 w3"; echo "${words[2]}"
# arrays in arithmetic
nums=(3 1 2); sum=0; for n in "${nums[@]}"; do ((sum += n)); done; echo "sum=$sum max_idx=$(( ${#nums[@]} - 1 ))"
# empty arrays and set -u
set -u
empty=()
echo "empty count ${#empty[@]}"
for x in "${empty[@]}"; do echo never; done
set +u
# element string ops
s=(a-b c-d); echo "${s[@]//-/_}"
# negative and out-of-range
echo "[${b[5]}] [${b[@]:5}]"
