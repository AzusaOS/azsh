# Option parsing loops as in configure scripts and tools.
parse() {
  prefix=/usr/local verbose=0 files= ac_prev=
  for ac_option
  do
    if test -n "$ac_prev"; then
      eval $ac_prev=\$ac_option
      ac_prev=
      continue
    fi
    case $ac_option in
    *=?*) ac_optarg=`expr "X$ac_option" : '[^=]*=\(.*\)' 2>/dev/null || echo "${ac_option#*=}"` ;;
    *=)   ac_optarg= ;;
    *)    ac_optarg=yes ;;
    esac
    case $ac_option in
    --prefix | -prefix | --prefi* | -p) ac_prev=prefix ;;
    --prefix=* | --prefi=* | -prefix=*) prefix=$ac_optarg ;;
    -v | --verbose) verbose=$((verbose + 1)) ;;
    --enable-*)
      ac_feature=`echo "${ac_option#--enable-}" 2>/dev/null`
      ac_feature=${ac_feature%%=*}
      ac_useropt_orig=$ac_feature
      ac_feature=$(printf %s "$ac_feature" | { IFS= read -r l; printf %s "${l//-/_}"; })
      eval enable_$ac_feature=\$ac_optarg ;;
    --) shift_rest=1 ;;
    -*) echo "unknown option: $ac_option" >&2 ;;
    *) files="$files${files:+ }$ac_option" ;;
    esac
  done
  echo "prefix=$prefix verbose=$verbose files=[$files]"
  echo "enable_foo_bar=${enable_foo_bar-unset} enable_x=${enable_x-unset}"
}
parse --prefix /opt -v --verbose a.c --enable-foo-bar=yes b.c --enable-x -z
parse --prefix=/usr "with space"

# getopts with a leading colon, OPTARG and OPTIND.
g() {
  local OPTIND=1 opt
  while getopts ":ab:c" opt "$@"; do
    case $opt in
      a) echo "a" ;;
      b) echo "b=$OPTARG" ;;
      :) echo "missing arg for -$OPTARG" ;;
      \?) echo "bad -$OPTARG" ;;
    esac
  done
  shift $((OPTIND - 1))
  echo "rest: $*"
}
g -a -b 1 -cx -- x y
g -ab2 z
g -b

# while/shift loop with combined and long options.
while [ $# -gt 0 ]; do :; done
set -- -o out --long=val -- -notopt last
while [ $# -gt 0 ]; do
  case "$1" in
    -o) out=$2; shift 2 ;;
    --long=*) long=${1#--long=}; shift ;;
    --) shift; break ;;
    *) break ;;
  esac
done
echo "out=$out long=$long rest=$*"
