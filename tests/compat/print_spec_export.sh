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
for fn in f g h k m n; do (export -f $fn; show); done
set -o posix
(export -f n; show)
