# BASH_SOURCE, FUNCNAME, BASH_LINENO and caller across sourced files, as
# scripts use them to find their own directory or report call stacks.
echo "top: ${BASH_SOURCE[0]} [${FUNCNAME[*]-unset}] ${BASH_LINENO[*]}"
here=$(cd "$(dirname_ "${BASH_SOURCE[0]}" 2>/dev/null || echo .)" && pwd) 2>/dev/null
printf '%s\n' 'echo "in lib: ${BASH_SOURCE[*]} [${FUNCNAME[*]}] ${BASH_LINENO[*]}"' \
  'lib_f() { echo "lib_f: ${BASH_SOURCE[*]} [${FUNCNAME[*]}] ${BASH_LINENO[*]}"; caller 0; }' \
  'lib_err() { no_such_command_xyz; }' > lib.sh
. ./lib.sh
main_f() { lib_f; }
main_f
lib_f
lib_err
g() { . ./lib.sh; }
g
stack() { local i=0 guard=; while caller $i; do ((i++)); guard+=x; [ "$guard" = xxxxx ] && break; done; }
outer() { stack; }
outer
# $(< file) reads the file; {var} redirections choose a descriptor
x=$(< lib.sh); echo "${#x} bytes"
y=$(< missing.txt); echo "status $?"
exec {fd}> out.txt; echo "fd=$fd"; echo via-fd >&$fd; exec {fd}>&-
echo "$(< out.txt)"
# a command that is only a substitution has its status
if $(false); then echo T; else echo F; fi
# ${x-word}: the word is split and tilde-expanded like the rest
IFS=:; for d in ${EDITOR_PATH-/bin:/usr/bin}; do printf '[%s]' "$d"; done; echo; IFS=$' \t\n'
v=1; printf '<%s>' ${v:+-a -b} "${u-~}"; echo
HOME=/home/test; echo ${u-~/x}
