# The M4sh prologue and helpers autoconf puts at the top of configure.
if test -n "${ZSH_VERSION+set}" && (emulate sh) >/dev/null 2>&1
then :
  emulate sh
else case e in #(
  e) case `(set -o) 2>/dev/null` in #(
  *posix*) :
    set -o posix ;; #(
  *) :
     ;;
esac ;;
esac
fi
as_nl='
'
export as_nl
IFS=" ""	$as_nl"
(unset CDPATH) >/dev/null 2>&1 && unset CDPATH
as_fn_set_status () { return $1; }
as_fn_exit () { set +e; as_fn_set_status $1; exit $1; }
if (eval "as_var=1; as_var+=2; test x\$as_var = x12") 2>/dev/null
then :
  eval 'as_fn_append () { eval $1+=\$2; }'
else
  as_fn_append () { eval $1=\$$1\$2; }
fi
if (eval "test \$(( 1 + 1 )) = 2") 2>/dev/null
then :
  eval 'as_fn_arith () { as_val=$(( $* )); }'
else
  as_fn_arith () { as_val=`expr "$@" || test $? -eq 1`; }
fi
as_fn_append LIBS " -lm"; as_fn_append LIBS " -lz"; echo "LIBS=$LIBS"
as_fn_arith 6 \* 7; echo "as_val=$as_val"
as_fn_set_status 3; echo "status=$?"
case `echo -n x` in #(((((
-n*) case `echo 'xy\c'` in *c*) ECHO_T='	';; xy) ECHO_C='\c';; *) echo `echo ksh88 bug on AIX 6.1` > /dev/null; ECHO_T='	';; esac;;
*) ECHO_N='-n';;
esac
echo "ECHO_N=$ECHO_N"
as_me=configure
# No external commands here: expr (an azsh fallback applet, missing for
# bash) is a function doing what this check needs.
expr() { echo $(($1 + $3)); }
as_lineno_1=$LINENO as_lineno_1a=$LINENO
as_lineno_2=$LINENO as_lineno_2a=$LINENO
eval 'test "x$as_lineno_1'$as_run'" != "x$as_lineno_2'$as_run'" &&
  test "x`expr $as_lineno_1'$as_run' + 1`" = "x$as_lineno_2'$as_run'"' 2>/dev/null && echo "lineno works"
# ac_cv caching, quoting of values into confdefs, and the config.status
# substitution idioms.
ac_cv_header_stdio_h=yes
ac_header=stdio.h
as_ac_Header=`printf "%s\n" "ac_cv_header_$ac_header" | { IFS= read -r l; printf '%s\n' "${l//./_}"; }`
if eval test \"x\$"$as_ac_Header"\" = x"yes"
then :
  echo "#define HAVE_STDIO_H 1"
fi
ac_configure_args=
for ac_arg in --prefix=/usr "CFLAGS=-O2 -g" "it's"
do
  case $ac_arg in
  *\'*) ac_arg=`printf "%s\n" "$ac_arg" | { IFS= read -r l; printf '%s\n' "${l//\'/\'\\\\\'\'}"; }` ;;
  esac
  as_fn_append ac_configure_args " '$ac_arg'"
done
echo "args:$ac_configure_args"
eval "set x $ac_configure_args"; shift; printf '[%s]' "$@"; echo
ac_subst_vars='exec_prefix
prefix
CFLAGS'
prefix=/usr CFLAGS=-O2 exec_prefix='${prefix}'
for ac_var in $ac_subst_vars; do
  eval ac_val=\$$ac_var
  case $ac_val in *\'*) ac_val=x;; esac
  echo "S[\"$ac_var\"]=\"$ac_val\"" | { IFS= read -r l; printf '%s\n' "${l//\/\//\/}"; }
done
set --
${1+"$@"} echo "empty \${1+\"\$@\"} is fine"
(exit 77); ac_status=$?; test $ac_status = 77 && echo "skip status kept"
as_fn_exit 0
