# Spec docs/spec/print.md: here-documents in declare -f output: where the
# bodies go, the semicolons they swallow, quoted delimiters, <<-.
m1() { cat <<E | grep x && echo ok
a
E
cat <<A <<B; echo two
1
A
2
B
if cat <<C; then echo y; fi
c
C
cat <<D &
d
D
cat 3<<\E1 <<E"x" <<'a b' <<$v
1
E1
2
Ex
3
a b
4
$v
}
m2() { cat <<E
last
E
}
m3() { x=$(cat <<E
in
E
); }
h1() { cat <<A; a; b; c
1
A
}
h2() { cat <<A
1
A
a; b; c; }
h3() { cat <<A && a; b
1
A
}
h4() { a; cat <<A; b
1
A
}
h5() { cat <<A || x; b
1
A
}
h6() { while cat <<A; do b; done; c
1
A
}
h7() { { cat <<A; }; b
1
A
}
h8() { cat <<A | b | c; d
1
A
}
i1() { cat <<A &
1
A
}
i2() { cat <<A | b
1
A
}
i3() { cat <<A & b; c; d
1
A
}
i4() { cat <<A | b; c; d
1
A
}
i5() { cat <<A && b; c; d
1
A
}
i6() { cat <<A; c; d
1
A
}
i7() { cat <<A >x; c
1
A
}
i8() { cat <<A 2>&1; c
1
A
}
e1() { { cat <<A; }; b; c; d
1
A
}
e2() { case x in a) cat <<A;; esac; b; c; d
1
A
}
e3() { if cat <<A; then :; fi; b; c; d
1
A
}
e5() { if :; then cat <<A; fi; b; c; d
1
A
}
e6() { while :; do cat <<A; x; done; b; c; d
1
A
}
e7() { ( cat <<A ); b; c; d
1
A
}
e8() { x=$(cat <<A
1
A
); b; c; d; }
e9() { cat <<A; cat <<B; b; c; d
1
A
2
B
}
a1() { if cat <<A; b; c; then :; fi; d; e
1
A
}
a2() { { cat <<A; b; }; c; d
1
A
}
a3() { ( cat <<A; b ); c; d
1
A
}
a4() { if :; then cat <<A; else x; y; fi; c; d
1
A
}
a5() { if :; then cat <<A; elif x; then y; z; fi; c; d
1
A
}
a6() { until :; do cat <<A; done; c; d
1
A
}
a7() { cat <<A && { x; y; }; c; d
1
A
}
a8() { cat <<A | while x; do y; z; done; c; d
1
A
}
b1() { case x in a) cat <<A; b; c;; d) e; f;; esac; g; h
1
A
}
b2() { cat <<A; x && y; z; w
1
A
}
b3() { cat <<A; x | y; z; w
1
A
}
b4() { cat <<A; x & y; z; w
1
A
}
b5() { cat <<A; for i in 1; do y; done; z; w
1
A
}
b6() { cat <<A; case a in b) ;; esac; z; w
1
A
}
m4() { if :; then if :; then if cat <<A; then cat <<B | x; y; z; fi; fi; fi
1
A
2
B
}
q1() { cat <<''
x

cat <<-E
	a
		b
E
cat <<E
$x `y` $(z) \$ \\ "q"
E
cat <<'E'
$x `y` $(z)
E
cat <<E
E
cat 3<<\E1 <<E"x" <<$v <<"a'b" <<E\ F
1
E1
2
Ex
3
$v
4
a'b
5
E F
}
q2() { case x in a) cat <<E;;
1
E
b) cat <<E
2
E
;; esac; for i in 1; do cat <<E; done
3
E
}
q3() { if :; then
cat <<A | b
1
A
cat <<A && b
1
A
cat <<A &
1
A
cat <<A
1
A
cat <<A |& b
1
A
c
fi; }
q4() { cat <<A &
1
A
}
s1() { cat <<A; b >x; c; d
1
A
}
s2() { cat <<A; b <<<x; c; d
1
A
}
s3() { cat <<A; b 2>&1; c; d
1
A
}
s4() { cat <<A; b $(x); c; d
1
A
}
s5() { cat <<A; { b; } >x; c; d
1
A
}
s6() { cat <<A >x; b; c
1
A
}
w1() {
if :; then if :; then while cat <<A; do x; done; fi; fi
1
A
if :; then if :; then cat <<A | until y; do x; done; fi; fi
1
A
}
w2() { while cat <<A; do x; done
1
A
}
declare -f
