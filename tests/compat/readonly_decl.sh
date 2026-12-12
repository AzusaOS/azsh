# Declaration builtins on read-only variables: which errors name the builtin,
# the function (bash's internal declare for `name=(...)`) or nothing.
readonly a
readonly -a a=(2)
readonly -a 'a=(4)'
declare -a a=(2)
declare -a 'a=(4)'
declare a=(2)
declare 'a=(4)'
typeset -a a=(2)
export -a a=(2)
readonly -A a=([x]=2)
f() { declare -a a=(2); declare -a 'a=(4)'; declare a=(5); declare 'a=(4)'; a=(3); declare -a a=x; declare -a a; }
f
g() { f; }
g
readonly s
f() { declare -a s=(2); declare -a 's=(4)'; declare s=(5); declare 's=(4)'; s=(3); declare -a s=x;declare -a s; }
f
a=(outside)
f1() { readonly a=(1) ; }
f2() { readonly -a a=(2) ; }
f3() { readonly 'a=(3)' ; }
f4() { readonly -a 'a=(4)' ; }
f1
f2
f3
f4
readonly r
f() { readonly r=(4) ; }
f
f() { readonly r='(5)' ; }
f
f() { readonly -a r=(6) ; }
f
f() { readonly -a r='(7)' ; }
f
readonly a
f(){ readonly a=(2); echo in; }; f; echo after
echo next
readonly -a a=(1); echo x
echo y
readonly -a x=(1); readonly s
readonly -a x; echo $?
readonly -a s; echo $?
export -a s; echo $?
readonly -A s; echo $?
declare -l s; echo $?
declare +i s; echo $?
declare -u x; echo $?
declare -t s; echo $?
declare +x s; echo $?
export s=1; echo $?
export -a s=1; echo $?
readonly -a 's=(1)'; echo $?
declare -n s; echo $?
