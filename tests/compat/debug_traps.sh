# DEBUG and RETURN traps with extdebug: a function the DEBUG trap calls
# runs no RETURN trap; a sourced file runs without the DEBUG trap unless
# set -T; backquotes count lines as the text around them.
shopt -s extdebug
pd() { echo "debug $1 ${FUNCNAME[1]}"; }
pr() { echo "return $1 ${FUNCNAME[1]}"; }
f() {
  echo in f
  echo `caller foo`
}
echo 'echo sourced $LINENO' > sub.sh
set -o functrace
trap 'pd $LINENO' DEBUG
trap 'pr $LINENO' RETURN
f
set +T
source ./sub.sh
set -T
source ./sub.sh
set +T
trap - DEBUG RETURN
echo `echo $LINENO` "`echo $LINENO`" $(echo $LINENO)
echo `
echo $LINENO`
