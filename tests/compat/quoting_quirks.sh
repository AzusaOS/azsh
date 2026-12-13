# A backslash in the word of "${x+word}" keeps its double-quote meaning;
# bash dequotes \001 in compound-assignment subscripts once more.
x=1; echo "${x+\b}" "${x+\$}" "${x+\\}" "${x+\"}" "${x+\}}" "${x-\b}" "${y-\b}" "${y:-\b}" "${x:+\b}" "${y=\b}" $y "${x#\b}" "${x/1/\b}" "${x+\'}" "${x+a\ b}" "${y-\*}" ${x+\b} "${y=\c}" "${y?\d}"
a=(['x\001y']=1); declare -p a
a=([$'x\001y']=1); declare -p a
a=(["$(printf 'x\001y')"]=1); declare -p a
declare -A b=([$'x\001y']=1); declare -p b
unset a; a=([$'1\001']=1); declare -p a
unset a; a=([$'\001\001']=1); declare -p a
# ${v/pat/rep} on an empty value: replaced when the pattern starts with *.
v=; echo "[${v/*/x}]" "[${v//*/x}]" "[${v/#/x}]" "[${v/%/x}]" "[${v/#*/x}]" "[${v//?()/x}]" "[${v/''/x}]" "[${v//a/x}]" "[${v//"*"/x}]" "[${v//\*/x}]"
shopt -s extglob; v=; echo "[${v/*()/x}]" "[${v//@(|a)/x}]" "[${v//*(a)/x}]"; a=("" b ""); echo "${a[@]//*/x}"
# A bad word in name=(...) drops the rest of its line only.
echo a
test=(first & second); echo not run
echo $?
x=(a ; b)
echo c
