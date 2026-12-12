# compgen: reserved words in bash's order, help topics, shopt names, and
# command names as bash orders them (aliases, reserved words, functions,
# builtins).
join() { local IFS='|'; echo "$*"; }
join $(compgen -k)
mapfile -t t < <(compgen -A helptopic); join "${t[@]}"
join $(compgen -A shopt)
shopt -s expand_aliases
alias untx=1 unsetx=2
unty() { :; }
join $(compgen -c unt) $(compgen -c uns)
