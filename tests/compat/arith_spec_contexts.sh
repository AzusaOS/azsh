# docs/spec/arith.md, sections 1, 6.2-6.4, 7.5-7.6, 9 and 10: where
# arithmetic is evaluated, what each context returns, and what happens
# after an error (command fails, line abandoned, back to top level, exit).
# Each case runs in a shell of its own, named x; most have several lines.
t() { (exec -a x "$BASH" -c "$1"); echo "[$?]"; }
nl='
'
c() { local IFS=$nl; t "$*"; }

# Status of let, (( )), for (( )). Loops carry a guard (G) that needs no
# arithmetic, so that a broken evaluator cannot make them run forever.
t 'let 1; echo $?; let 0; echo $?; let 5 0; echo $?; let 0 5; echo $?; let -1; echo $?'
t 'let; echo $?; let --; echo $?; let -- 1; echo $?; let ""; echo $?; let " "; echo $?'
t 'let -x; echo $?; x=1; let -x; echo $?; let -1+2; echo $?; let 2\>1; echo $?'
t 'let "a = 1 + 2"; echo $a; let a = 1; echo $? $a'
t 'let a=1 b=a+1 c=1/0 d=4; echo $? $a $b $c $d'
t '((1)); echo $?; ((0)); echo $?; ((-1)); echo $?; (( )); echo $?; ((  0,1 )); echo $?; ((""));  echo $?'
t 'x=; let x; echo $?; ((x)); echo $?'
t 'n=0; for ((;;)); do G+=x; case ${#G} in 2000) break;; esac; ((n++ >= 2)) && break; done; echo $n $?'
t 'for ((i=0; i<3; i++)); do G+=x; case ${#G} in 2000) break;; esac; echo $i; done; echo st $?; for ((i=5; i<3; i++)); do G+=x; case ${#G} in 2000) break;; esac; echo $i; done; echo st $?'
t 'for (( i=0 ; i<2 ; i++ )) ; do G+=x; case ${#G} in 2000) break;; esac; false; done; echo st $?'
t 'for ((i=0, j=10; i<j; i+=4, j--)); do G+=x; case ${#G} in 2000) break;; esac; echo $i $j; done; for ((i=0; ; i++)); do G+=x; case ${#G} in 2000) break;; esac; ((i>1)) && break; echo $i; done'
t 'for ((i=0;i<2;i++)) { G+=x; case ${#G} in 2000) break;; esac; echo b$i; }; for ((   ;  i<3  ;  )); do G+=x; case ${#G} in 2000) break;; esac; echo once; i=3; done'
t 'set -e; ((0)); echo not-reached'
t 'x=3; [[ x+1 -eq 4 ]]; echo $?; a=(1 2); [[ a[1] -lt 3 ]]; echo $?; [ x -eq 3 ]; echo $?'
t "printf '%d\n' 1+1"

# Errors: the command fails, the next command runs.
c '((1/0)); echo same $?' 'echo next $?'
c 'let 1/0 2; echo same $?' 'echo next'
c 'for ((i=0; i<1/0; i++)); do G+=x; case ${#G} in 2000) break;; esac; echo body; done; echo same $?' 'echo next'
c 'for ((i=0; i<2; i+=1/0)); do G+=x; case ${#G} in 2000) break;; esac; echo body $i; done; echo same $?' 'echo next'
c 'for ((i=08;;)); do G+=x; case ${#G} in 2000) break;; esac; :; done; echo same $?' 'for (( ; 1+ ; )); do G+=x; case ${#G} in 2000) break;; esac; :; done; echo same $?'
c '[[ 1/0 -eq 1 ]]; echo same $?' 'echo next'
c 'x="1/0"; ((x+=2)); echo same $? $x'
c 'eval "((1/0)); echo in \$?"; echo same $?' 'echo next $?'

# Errors: the line is abandoned.
c 'echo $((1/0)); echo same-line' 'echo next-line $?'
c 'x=$((1/0)) ; echo same $?' 'echo next $?'
c 'echo $[1/0]; echo same' 'echo next $?'
c 'x=abcdef; echo ${x:1:2/0}; echo same' 'echo next $?'
c 'x=abcdef; echo ${x:1+}; echo same' 'a=(1 2); echo ${a[@]:1/0}' 'set -- a; echo ${@:1/0}' 'echo ${a[1]:1/0}' 'echo next $?'
c 'echo "[${unset_var:1/0}]"'
c 'f() {' '  echo $((1/0))' '  echo in-f' '}' 'f; echo same $?' 'echo next $?'
c 'for i in 1 2; do' '  echo $((i/0))' '  echo in-loop' 'done' 'echo next $?'
c '{ echo $((1/0)); echo in-group; }; echo same $?' 'if echo $((1/0)); then echo then; fi; echo same' 'while echo $((1/0)); do break; done; echo same' 'echo next'
c 'eval "echo \$((1/0)); echo in-eval"; echo same $?' 'echo next $?'
c 'x=$(echo $((1/0)); echo in-cs); echo "same [$x] $?"' '(echo $((1/0)); echo in-sub); echo same $?' 'echo $((1/0)) | { read -r l; echo "piped [$l]"; }; echo same $?' 'echo next'
c 'readonly r=1' 'echo $((r=2)); echo same $?' 'echo next $? $r'
c 'echo $((1/0))'

# Errors in a subscript or in an integer assignment: back to top level.
c 'a=(1 2); a[1/0]=2; echo same $?' 'echo next'
c 'a=(1 2); echo ${a[1/0]}; echo same $?' 'echo next'
c 'a=(1 2); unset "a[1/0]"; echo same $?' 'echo next'
c 'a=(1 2); ((a[1/0] + 1)); echo same $?' 'echo next'
c 'a=(1 2); let "a[1/0]"; echo same $?' 'echo next'
c 'a=(1 2); echo $((a[1/0] + 1)); echo same' 'echo next'
c 'a=(1 2); x="a[1/0]"; ((x)); echo same $?' 'echo next'
c 'a=(1 2); [[ a[1/0] -eq 1 ]]; echo same $?' 'echo next'
c 'a=(1 2); readonly r=1; ((a[r=2])); echo same $?' 'echo next'
c 'a=(1 2); let "x=a[2#3]"; echo same $?' 'echo next'
c 'a=(1); eval "a[1/0]=1; echo in"; echo same $?' 'echo next'
c 'a=(1); eval "echo \$((a[1/0])); echo in"; echo same $?' 'echo next'
c 'declare -i i=5; i=1/0; echo same $?' 'echo next $i'
c 'declare -i i=5; i=08; echo same $?' 'echo next $i'
c 'declare -i j=3; j+=1+; echo same $?' 'echo next $j'
c 'declare -i i=1/0; echo same $?' 'echo next'
c 'f() { local -i n=1/0; echo in-f $?; }; f; echo same $?' 'echo next'
c 'declare -i i; export i=1/0; echo same $?' 'echo next'
c 'declare -i i; eval "i=1/0; echo in"; echo same $?' 'echo next'

# Read-only variables.
c 'readonly r=1' '((r=2)); echo same $?' 'let r=2 s=3; echo same $? $s' '((r++)); echo same $?' 'echo $((r+1)) $((r)) ok'
c 'readonly r=1' 'for ((r=0; r<1; r++)); do G+=x; case ${#G} in 2000) break;; esac; echo body; done; echo same $?' '((s=1, r=2, t=3)); echo same $? $s $t'
c 'readonly -a ra=(1 2)' '((ra[0]=5)); echo same $?' 'readonly r=1' 'declare -i r=2; echo same $?'

# POSIX mode: an error in $(( )) makes the shell exit.
c 'set -o posix' 'echo $((1/0)); echo same' 'echo next'
c 'set -o posix' '((1/0)); echo same $?' 'let 1/0; echo same $?' 'declare -i i; i=1/0; echo same $?' 'echo next'
c 'set -o posix' 'a=(1); a[1/0]=1; echo same $?' 'echo next'
c 'set -o posix; readonly r=1' '((r=2)); echo same $?' 'echo $((r=2)); echo same' 'echo next'

# set -u: reading an unset variable makes the shell exit.
c 'set -u' 'echo $((y)); echo after'
c 'set -u' '((y)); echo after'
c 'set -u' 'let y; echo after'
c 'set -u' '((y=1)); echo $y' '((z+=1)); echo after'
c 'set -u' '((y++)); echo after'
c 'set -u' '((++y)); echo after'
c 'set -u' 'x=y' 'echo $((x)); echo after'
c 'set -u' 'a=(1)' 'echo $((a[5])) $((a[0]+a[3])); echo yes' 'echo $((a[0]+b[3])); echo after'
c 'set -u' 'declare -A h' 'echo $((h[k])); echo after'
c 'set -u' 'unset a; echo $((a[0])); echo after'
c 'set -u' 'echo $((0 && u)) $((0 ? u : 1)) $((1 ? 1 : u++)); echo after'
c 'set -u' 'x="  "; echo $((x)); y=; echo $((y+1))'
c 'set -u' '(echo $((y))); echo st $?' '( ((y)) ); echo st $?' 'x=$( ((y)) ); echo st $?' 'echo $((y)) | { read -r l; echo "piped [$l]"; }; echo st $?' 'echo end'
c 'set -u' 'declare -i z; z=y; echo after'
c 'set -u' 'x=abcdef; echo ${x:y}; echo after'
c 'set -u' 'for ((i=0;i<y;i++)); do G+=x; case ${#G} in 2000) break;; esac; :; done; echo after'
c 'set -u' 'echo $((y)) 2>/dev/null; echo after'

# Integer variables.
t 'declare -i i=3; i+=2*2; echo $i; i+=x; echo $i; x=4; i+=x; echo $i'
t 'declare -i i; i="2 + 3"; echo $i; i=abc; echo $i; abc=7; i=abc; echo $i; i=; echo "[$i]"; i=" "; echo "[$i]"'
t 'declare -i i=10; i=i+1; echo $i; read i <<< "1+1"; echo $i; printf -v i "%s" "3*3"; echo $i'
t 'declare -i i; for i in 1+1 2*3; do echo $i; done'
t 'declare -ia a; a=(1+1 2*3); a[2]=x; x=9; a+=(4/2); echo ${a[@]}'
t 'declare -iA h; h[k]=2+3; echo ${h[k]}'
t 'declare -i i; i=1/0 echo cmd; echo same $?'
t 'declare -l l; ((l=10)); declare -p l; declare -u u=ab; ((u=0x1f)); declare -p u'
t 'x=5; export x; ((x++)); declare -p x'
t 'f() { local x=1; ((x++)); echo $x; }; x=9; f; echo $x'

# Bad subscripts are warnings.
c 'a=(1 2)' 'echo $((a[@])) $?' 'echo $((a[*])) $?' 'echo $((a[]+5)) $?' 'echo $((a[ ]+5)) $?'
c 'a=(1 2)' '((a[]=3)); echo st $?; declare -p a' '((a[@]=3)); echo st $?; declare -p a' 'let "a[@]=4"; echo st $?' 'echo $((a[*]++)) $?'
c 'a=(1 2)' 'echo $((a[-9])) $?' '((a[-9]=1)); echo st $?' '((a[-9]++)); echo st $?' '((a[-9]+=1)); echo st $?' 'echo $((a[-9]+=1)) $?' 'echo $((a[-9]=7)) $?'
c 'b=()' 'echo $((b[-1])); ((b[-1]=2)); echo st $?'
c 'declare -A h' '((h[]=1)); echo $?; echo $((h[])) $?' '((h[@]++)); declare -p h'

# Nesting depth: 1024 levels, the outermost included.
t 'for ((i=0;i<1022;i++)); do G+=x; case ${#G} in 2000) break;; esac; eval v$i=v$((i+1)); done; v1022=42; echo $((v0))'
t 'for ((i=0;i<1022;i++)); do G+=x; case ${#G} in 2000) break;; esac; eval v$i=v$((i+1)); done; v1022="40+2"; echo $((v0))'
t 'for ((i=0;i<1023;i++)); do G+=x; case ${#G} in 2000) break;; esac; eval v$i=v$((i+1)); done; v1023=42; echo $((v0))'
t 'for ((i=0;i<1023;i++)); do G+=x; case ${#G} in 2000) break;; esac; eval v$i=v$((i+1)); done; echo $((v0)); v1023="  "; echo $((v0)); v1023=5; echo $((v0=3)) $v0'
t 'a=(0); s=0; for ((i=0;i<1023;i++)); do G+=x; case ${#G} in 2000) break;; esac; s="a[$s]"; done; echo $(($s))'
t 'a=(0); s=0; for ((i=0;i<1024;i++)); do G+=x; case ${#G} in 2000) break;; esac; s="a[$s]"; done; ( echo $(($s)) ) 2>/dev/null; echo st $?'
t 'a=(0); s=0; for ((i=0;i<1100;i++)); do G+=x; case ${#G} in 2000) break;; esac; s="a[$s]"; done; echo $(($s))'
