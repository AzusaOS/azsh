# Here-documents as used by configure (confdefs.h, config.status).
name=world
cat_() { while IFS= read -r line; do printf '%s\n' "$line"; done; }
cat_ <<EOF2
Hello, $name! `echo cmd` $((1+2)) \$name \`x\` \\
continued \
line
EOF2
cat_ <<'EOF2'
Literal $name `echo no` \
EOF2
cat_ <<-EOF2
	tab-stripped $name
		two tabs
	EOF2
cat_ <<"_ACEOF" ; cat_ <<_ACEOF2
/* confdefs.h */
#define PACKAGE "x"
_ACEOF
second $name
_ACEOF2
# here-doc inside command substitution and function
f() {
  cat_ <<END
in function: $1
END
}
f arg
x=$(cat_ <<END
inside subst ${name}
END
)
echo "[$x]"
# here-string, with expansions
cat_ <<< "here $name"
cat_ <<< 'single $name'
# here-doc to a while loop
while read -r a b; do echo "a=$a b=$b"; done <<EOF2
1 2 3
4
EOF2
# here-doc with a quoted delimiter part
cat_ <<E"O"F
$name stays
EOF
# empty here-doc
cat_ <<EOF2
EOF2
echo done
# here-doc in eval
eval 'cat_ <<X
eval $name
X'
# unbalanced quote characters in a body
cat_ <<EOF2
it's "quoted ' text
EOF2
# two here-docs on one line, and a pipeline
cat_ <<A | cat_
piped $name
A
