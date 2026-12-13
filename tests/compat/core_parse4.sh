# for (( )) with too few or too many parts: two lines of error.
eval 'for ((i=0;i<3)); do :; done'; echo $?
eval 'for ((  i=0 ; i<3;;; )) do :; done'; echo $?
# In name=(...), a ) in a [...] starting an element is text; errors
# there give status 1 and only skip the rest of the line.
eval '((X=([))]'; echo $?
eval 'X=([))'
X=([a)b]x c); declare -p X
eval 'a=(1 (2) 3); echo not run
echo next'; echo $?
a=(1 (2) 3)
echo after
a=(1 2); echo $((a[1]+1)) $((a[ (1) ]))
# [[ ( ... at the end of the input.
eval '[[ ( -n xx'; echo $?
# =~: quoted text in a bracket expression goes in as is.
[[ "\\" =~ ["."] ]] && echo bad 1
[[ "\\" =~ [\.] ]] && echo bad 4
[[ "\\" =~ [\\] ]] || echo bad 5
[[ dog =~ ['[=d=]'].. ]] && echo ok 3
[[ ']' =~ [']'] ]] && echo ok 11
[[ a =~ ['a]'] ]] || echo ok 12
[[ "\\" =~ [^]"."] ]] || echo unexpected
[[ a.b =~ a"."b ]] && echo dot
[[ axb =~ a"."b ]] || echo nodot
# Patterns: [:ascii:], and a range to an invalid collating element.
case abc in [[:alpha:]][[=b=]][[:ascii:]]) echo ok ascii;; esac
case p in [[.a.]-[.zz.]p]) echo ok 12;; *) echo bad range 2;; esac
case p in [[.aa.]-[.z.]p]) echo ok 13;; *) echo bad range 3;; esac
