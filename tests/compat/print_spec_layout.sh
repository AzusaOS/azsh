# Spec docs/spec/print.md: layout of every compound command as declare -f
# prints a function (function-body layout), then type, typeset -f and
# POSIX mode.
f1() { echo a; echo b; }
f2() { if a; then b; elif c; then d; else e; fi; if a; b
c; then :; fi; }
f3() { while a; do b; done; until c; do d; e; done; while a & b; do :; done; }
f4() { for x in a b c; do echo $x; done; for y; do :; done; for z in; do :; done; }
f5() { for ((i=0;i<3;i++)); do :; done; for ((;;)); do break; done; for (( ; ; i++ )); do :; done; for ((  i = 0 ; i<2 ; i ++ )); do :; done; }
f6() { select s in a b; do break; done; select t; do :; done; }
f7() { case $x in a) echo a;; b|c) echo b; echo c;& (d) ;;& *) ;; esac; case y in esac; }
f8() { case x in a) case y in b) c;; esac;; esac; case "$x" in "a b"|'c'|d\ e) ;; *\)*) x; esac; }
f9() { ( a; b ); { c; }; ( if a; then b; fi; c ); (e) & ( f; g ) | h; }
f10() { (( x = 1 + 2 )); ((y++)); (( a
+ b )); }
f11() { a | b |& c; ! d | e; time f; time -p g | h; time; ! time i; time ! j; time -p; }
f12() { a & b; c && d || e; f &
g
h &&
i; }
f13() { while a; do b & done; if a & then b & fi; { c & }; }
f14() { if { a; b; }; then :; fi; if ( a ); then :; fi; if if a; then b; fi; then c; fi; }
f15() { inner() { echo in; }; function inner2 { :; }; function inner3() ( : ); }
f16() { coproc cat; coproc NAME { cat; }; coproc W ( a ); coproc while :; do :; done; coproc C { a; } > x 2>&1; }
f17() ( : ; x )
f18() [[ a ]]
f19() (( 1 ))
f20() if a; then b; fi >/dev/null 2>&1
f21() { :; } 3>x
f22() ( : ) > x
function f23 { x; }
f24() { a; } # comment
f25() {
  # comment
  a # trailing
  # more
}
declare -f f1 f2 f3 f4 f5 f6 f7 f8 f9 f10 f11 f12 f13 f14 f15 f16 f17 f18 f19 f20 f21 f22 f23 f24 f25
echo == type
type f1 f17
echo == typeset
typeset -f f21
echo == posix
p() { a; g() { b; }; function h { c; }; ! time -p a | b; time -- a; time -p; }
declare -f p f15
set -o posix
declare -f p f15
type p
