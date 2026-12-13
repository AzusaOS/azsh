# Spec docs/spec/print.md: redirections as declare -f prints them.
r1() { >x echo a; a=1 >x; 2>&1 >y b; c 10>x 99<y 3<>z 4>>w 5>|v; d >& 2 2>& 1 ; d 1>x 0<y; }
r2() { a >x <y >>z 2>e 2>>e2 <>rw >|cl &>both &>>both2 >&2 2>&- <&0 3<&- 4>&3- 5<&6- {v}>f {w}<&- 10>x; }
r3() { b > "q u" 2> $f; c >&$fd; e >&file; e2 <&file2; h &>/dev/null; h 2&>x; h >&- <&- 2<&- 3>&-; h 3>&1- 4<&0-; }
r4() { h <&3; h >&3; h 2<&3; h 3>&2; h &>> x; h >&x; h 2>&x; h <> x; h 0<>x; h 1<>x; h 1>|x; }
r5() { e 3<<<"s" 0<<<t <<<"$(u;v)" <<< 'a  b'; }
r6() { h {v}>&3 {w}<&3 {x}>&3- {y}<&4- {z}>&$q {u}<&"$p" 3>&"$p" 3<&$p >"$f" <'a b' 2>>"${x}"; }
r7() { h >&3- <&3- 1>&$fd 0<&$fd <&$fd 2>&$fd >&"x" 7>&- 7<&-; }
r8() { g {fd}<<<x {f3}>>x {f4}<>y {f5}>|z {f6}&>x 2>/dev/null; }
r9() { { a; } >x; ( b ) 2>&1; if c; then :; fi <y; while d; do :; done >>z; [[ x ]] >q; (( 1 )) 2>/dev/null; }
declare -f
