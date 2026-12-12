# Idioms of bash-completion scripts, driven without a terminal.
_mycmd() {
  local cur prev words cword
  words=("${COMP_WORDS[@]}") cword=$COMP_CWORD
  cur=${COMP_WORDS[COMP_CWORD]} prev=${COMP_WORDS[COMP_CWORD-1]}
  COMPREPLY=()
  case $prev in
    --color) COMPREPLY=($(compgen -W 'always never auto' -- "$cur")); return ;;
    -o|--output) COMPREPLY=($(compgen -W 'json yaml "two words"' -- "$cur")); return ;;
  esac
  if [[ $cur == -* ]]; then
    local opts="--color --output --help --version -o -v"
    COMPREPLY=($(compgen -W "$opts" -- "$cur"))
    [[ ${COMPREPLY-} == *= ]] || COMPREPLY=("${COMPREPLY[@]/%/ }")
    return
  fi
  local IFS=$'\n'
  COMPREPLY=($(compgen -W "$(printf '%s\n' start stop status 'sub command')" -- "$cur"))
}
complete -F _mycmd mycmd
t() {
  COMP_WORDS=("$@"); COMP_CWORD=$(( $# - 1 )); COMP_LINE="$*"; COMP_POINT=${#COMP_LINE}
  _mycmd
  printf '%s|' "${COMPREPLY[@]}"; echo " (${#COMPREPLY[@]})"
}
t mycmd ''
t mycmd st
t mycmd --co
t mycmd --color a
t mycmd -o ''
t mycmd -
t mycmd su
compgen -W 'alpha beta gamma' -- b
compgen -W 'x y' -P pre -S suf
compgen -A function -- _my
compgen -W '$HOME ~ "a b"' | { while IFS= read -r l; do printf '<%s>' "$l"; done; echo; }
f1() { :; }; f2() { :; }; compgen -A function f
compgen -v -- COMP_W | { while read -r l; do printf '%s ' "$l"; done; echo; }
compgen -k -- whi; compgen -b -- ech
# ltrim colon completions, as __ltrim_colon_completions does
COMP_WORDBREAKS=${COMP_WORDBREAKS:-$' \t\n"'"'"'><=;|&(:'}
cur=host:pa
COMPREPLY=(host:path host:paste)
if [[ $cur == *:* && $COMP_WORDBREAKS == *:* ]]; then
  colon_word=${cur%"${cur##*:}"}
  i=${#COMPREPLY[*]}
  while [[ $((--i)) -ge 0 ]]; do COMPREPLY[$i]=${COMPREPLY[$i]#"$colon_word"}; done
fi
echo "${COMPREPLY[@]}"
