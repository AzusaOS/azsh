# Spec docs/spec/print.md: bash --pretty-print (top-level layout, blank
# and comment lines, here-documents, POSIX mode).
pp() { printf '%s\n' "$1" > in.sh; "$BASH" ${2:+"$2"} --pretty-print in.sh; echo "[$?]"; }
pp 'a; b
c
{ d; e; }
{ f
g; }
if x; then y; fi
( h; i )
j & k
f() { x; }
# comment
for i in 1; do :; done; echo $({ a
b; })
l &'
pp 'if a; then b; c; elif d; then e; else f; g; fi
if a; then { b; c; }; ( d; e ); fi
case x in a) b; c;; d) ;; esac
for ((i=0;i<1;i++)); do a; b; done
select x in a; do b; done
until a; do if b; then c; fi; d; done
{ if a; then b; fi; c; }
( while a; do b; done )
a | while b; do c; done | d
coproc { a; b; }
time { a; }
[[ a ]] && (( b ))
f() { a; } > x
function g { a; }
a=(1 2) b=3'
pp 'while a; do b; c; done
while a; do b
c; d
e
done
echo $(while a; do b; c; done)
echo $(while a; do b
c; d
e
done)
echo "$(a; b
c; d
e)"'
pp 'a

# c1
b # c2


c
#!x
d; # e
if x; then # y
  z # w
fi'
pp ''
pp '#c'
pp 'a'
pp 'f() { g() { :; }; }
echo $(h() { :; })
{ i() { :; }; }
j() ( k() { :; } )'
pp 'f() { g() { :; }; }' --posix
pp 'cat <<A; b; c
1
A
{ cat <<A; b; c; }; d
1
A
if cat <<A; then b; c; fi
1
A
while :; do cat <<A; b; c; done
1
A
( cat <<A ); x
1
A
cat <<A && b; c
1
A
cat <<A | b
1
A
cat <<A &
1
A
x
echo $(cat <<A; b; c
1
A
)'
pp '{ cat <<A; }; b; c
1
A
if :; then cat <<A; fi; b; c
1
A
while cat <<A; do x; done; y; z
1
A
case x in a) cat <<A;; esac; b; c
1
A'
pp 'if :; then if :; then while cat <<A; do x; done; fi; fi
1
A
if :; then if :; then cat <<A | until y; do x; done; fi; fi
1
A'
pp 'a ('
pp 'echo $x
exit 3
b'
