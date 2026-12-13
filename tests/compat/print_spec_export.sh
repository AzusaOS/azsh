# Spec docs/spec/print.md: the value of BASH_FUNC_name%% in the
# environment of a child (export -f): one space of indentation.
show() { /usr/bin/env -0 | while IFS= read -r -d '' e; do case $e in BASH_FUNC_*) printf '%s\n' "$e";; esac; done; }
f() { a; if b; then c; fi; { d; }; ( e; f ); cat <<E
x
E
echo $(g;h
i) & }
g() ( y )
h() if a; then b; fi > /dev/null
k() { :; } 2>/dev/null
m() { case a in x) if b; then c; fi;; esac; echo $(if a; then b; fi) $(g() { x; }); for ((;;)); do :; done; cat <<-E | x
	y
	E
z; }
n() { n2() { :; }; }
p() { if cat <<A; then x; fi; cat <<B && y; while cat <<C | z; do w; done
1
A
2
B
3
C
}
p2() { while cat <<A; do x; done; cat <<B | if y; then x; fi
1
A
2
B
}
p3() {
if :; then if :; then while cat <<A; do x; done; fi; fi
1
A
if :; then if :; then cat <<A | until y; do x; done; fi; fi
1
A
}
for fn in f g h k m n p p2 p3; do (export -f $fn; show); done
set -o posix
(export -f n; show)
