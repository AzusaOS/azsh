# help texts of the interactive builtins, as bash has them.
for b in bind history fc complete compgen compopt; do help "$b"; done
help -s bind fc
help -d complete compgen compopt history
