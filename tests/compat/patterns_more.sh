# Bracket expressions, classes, collating symbols, GLOBIGNORE, failglob,
# nocasematch, process substitution in [[ ]], and extglob being off.
for c in à é è ê ö a z A Z - . ' ' ß ä ı; do
  r=
  case $c in [à-é]) r+=R1;; esac
  case $c in [[:alpha:]]) r+=A;; esac
  case $c in [[:upper:]]) r+=U;; esac
  case $c in [[:lower:]]) r+=L;; esac
  case $c in [[:punct:]]) r+=P;; esac
  case $c in [[:space:]]) r+=S;; esac
  case $c in [[:blank:]]) r+=B;; esac
  case $c in [[:print:]]) r+=Pr;; esac
  case $c in [[:graph:]]) r+=G;; esac
  case $c in [[:alnum:]]) r+=N;; esac
  case $c in [[=a=]]) r+=Ea;; esac
  case $c in [[=e=]]) r+=Ee;; esac
  case $c in [[.hyphen.]]) r+=H;; esac
  case $c in [[.-.]]) r+=H2;; esac
  case $c in [[.space.]]) r+=Sp;; esac
  case $c in [a-z]) r+=az;; esac
  case $c in [A-Z]) r+=AZ;; esac
  case $c in [!a-z]) r+=naz;; esac
  case $c in [^a]) r+=na;; esac
  [[ $c == [[:alpha:]] ]] && r+=c
  echo "$c: $r"
done
shopt -u globasciiranges
for c in a b B z Z; do case $c in [a-c]) echo "$c in a-c";; esac; case $c in [A-C]) echo "$c in A-C";; esac; done
shopt -s nocasematch
case ABC in abc) echo nocase-case;; esac
[[ ABC == abc ]] && echo nocase-cond
[[ ABC == a* ]] && echo nocase-cond2
[[ ABC =~ ^a ]] && echo nocase-re
[[ ABC != abc ]] || echo nocase-ne
case É in é) echo nocase-utf8;; esac
case x in [[:foo:]]) echo bad;; *) echo badclass;; esac
case '[' in [[]) echo lbr;; esac
case ']' in []]) echo rbr;; esac
case ']' in [!]]) echo nrbr;; *) echo nrbr-no;; esac
case 'a' in [a-]) echo dash1;; esac
case '-' in [a-]) echo dash2;; esac
case '\' in [\\]) echo bs;; esac
case 'b' in [z-a]) echo rev;; *) echo rev-no;; esac
for c in a b c d - . ' ' x; do case $c in [[.a.]-c]) echo "$c in [.a.]-c";; esac; case $c in [[.hyphen.][.period.]]) echo "$c hp";; esac; case $c in [[.space.]-[.hyphen.]]) echo "$c sp-hy";; esac; case $c in [[.foo.]x]) echo "$c foo";; esac; done
: > a.txt; : > b.txt; : > .hidden; : > ab
GLOBIGNORE=a.txt
echo *
shopt dotglob
echo .*
GLOBIGNORE=
echo *
unset GLOBIGNORE
echo *
shopt dotglob
GLOBIGNORE='*.txt:ab'; echo * .*
unset GLOBIGNORE
[[ -n <(echo a) ]] && echo yes
[[ <(echo a) == /dev/fd/* ]] && echo yes2
[[ $(read -r l < <(echo hi); echo "$l") == hi ]] && echo yes4
shopt -s failglob
echo *.nomatch
echo "status $?"
for f in *.nope; do echo $f; done
echo after2 $?
echo *.txt
shopt -u failglob
[[ a == @(a|b) ]] && echo cond-extglob
case x in +(a)) echo y;; esac
echo not-reached
