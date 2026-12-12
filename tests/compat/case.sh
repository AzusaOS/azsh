# case patterns from configure and init scripts.
for host in x86_64-pc-linux-gnu i686-w64-mingw32 arm-linux-gnueabihf aarch64-apple-darwin20 sparc-sun-solaris2.11 ''; do
  case $host in
    *-*-linux*) os=linux ;;
    *-*-mingw* | *-*-cygwin*) os=windows ;;
    *-apple-darwin*) os=mac ;;
    *-solaris2.[0-9] | *-solaris2.1[0-1]) os=solaris ;;
    '') os=empty ;;
    *) os=other ;;
  esac
  case $host in
    x86_64*|i?86*) cpu=x86 ;;
    arm*|aarch64*) cpu=arm ;;
    *) cpu=other ;;
  esac
  echo "$host: $os $cpu"
done
for w in 'a b' '*' '[x]' 'x]' '-v' '--' '\' 'ab*' ; do
  case $w in
    "a b") r=quoted-space ;;
    \*) r=star ;;
    \[x\]) r=bracket ;;
    *\]) r=close ;;
    -[a-z]) r=short ;;
    --) r=dashdash ;;
    \\) r=backslash ;;
    "ab"*) r=prefix ;;
  esac
  echo "$w -> $r"
done
pat='*.c'
for f in a.c a.h 'x*.c'; do
  case $f in $pat) echo "$f matches unquoted pattern";; esac
  case $f in "$pat") echo "$f matches quoted pattern";; esac
done
# fall-through and continue-testing
for v in 1 2 3; do
  case $v in
    1) echo one ;&
    2) echo one-or-two ;;&
    [23]) echo two-or-three ;;
  esac
done
# character classes and negation
for c in a Z 5 _ ' '; do
  case $c in
    [[:upper:]]) echo "$c upper" ;;
    [[:digit:]]) echo "$c digit" ;;
    [![:alnum:]_]) echo "'$c' not alnum" ;;
    *) echo "$c other" ;;
  esac
done
case x in (x) echo paren-pattern ;; esac
case "" in "") echo empty-matches ;; esac
shopt -s extglob
for f in foo.tar.gz foo.zip README; do
  case $f in
    *.@(tar.gz|tgz)) echo "$f tarball" ;;
    !(*.*)) echo "$f no dot" ;;
    *) echo "$f other" ;;
  esac
done
