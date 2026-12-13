# Spec docs/spec/print.md: how declare -f reproduces words: quoting as
# written, $'...' and $"..." converted, $(...) and <(...) laid out again,
# backquotes, ${...} and $((...)) verbatim, assignments and arrays.
shopt -s expand_aliases extglob
alias ll='echo  hi'
w1() { echo 'a  b' "c  $d" $'e\tf' $"g h" \x\ y; echo $'a\'b' $'x\ny' $'\001\x7f' $'\e[0m' "a"$'b'c $'' $'\\' $'"' "$'x'" '$"y"' $"a$x" $'é' $'a\0b'; }
w2() { echo $(a;b) $( if a; then b; fi ) `c  d` "$(e | f)" ${x:-y z} ${#a[@]} ${a[1]} ${x//a/b} $((1 +  2)) $[3+4] <(a; b) >(c) "${x}" $x$y; }
w3() { a=1 b=(1 2 [3]=x) c+=2 d[1]=e; local -a e=(a 'b c'); declare f=$(g) ; x=~/a y=a:~/b; echo ~ ~/x a~; echo {a,b} *.c [ab]; }
w4() { echo <( a ;b ) $(  x  ) $( (a) ) $({ a; }) $(case a in a) b;; esac) $(# comment
x) `a \`b\``; }
w5() { if :; then
  echo $(while a; do b; done) $(for i in 1; do x; done) $({ a; b; }) $(a && b || c &) $(f() { x; }; f) $( (a; b) ) $(echo $(echo x)) $(a
b
c) $([[ a ]]; ((x))) $(a | b |& c) $(! a) $(time a)
fi; }
w6() { echo $(if a
then b
c
fi) $( (a
b) ) $(while a
do b
c
done) $(a &
b) $(a &&
b) $(a; b
c; d

e) $(a;) $(a &) $(a
) $(
a) $( ) $(#c
) $(f() { a
b; }); }
w7() { a=( 1   2
 # c
 3 ) b=(); c=( [a]=1 [b]+=2 ); ll; echo `a
b`; echo @(a|b) !(x) "a\
b" a\
b 'x\
y'; }
w8() { echo $(( $(a;b) + 1 )) ${x[$(a;b)]} a[$(c;d)]=1 "${x:-"$(e;f)"}" `g;h $(i;j)` "`k;l`" ${x:-$'q\tr'} $"t$(u;v)" ${y/$(z;z)/} ~user/x a=~/b:~/c ${#} ${!x} ${x@Q} $(<file) $(< file) $( <file ) "$@" "${@:2}" \$x \\ \' \"; }
w9() { [[ a || b && c ]]; [[ (a || b) && c ]]; [[ ! a && ! (b) ]]; [[ a =~ "b"c(d)\ e ]]; [[ x =~ $r ]]; [[ $a == @(x|y) ]]; [[ -f x && -t 1 ]]; [[ a -nt b ]]; [[ "a" ]]; [[ -z "" ]];[[ $a ]]; [[ ! ! a ]]; [[   -n   $a   ]]; [[ $a<$b ]]; [[ -f x||-d y ]]; [[ -o x ]]; [[ a -eq 1 ]]; }
w10() { (( $(a;b) )); [[ $(c;d) == "$(e;f)" ]]; for ((i=$(a;b);;)); do :; done; case $(a;b) in $(c;d)) ;; esac; for i in "a b" $'c' $(d); do :; done; }
declare -f
