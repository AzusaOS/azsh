# $? idioms from autoconf/libtool: saving the status in an assignment.
false; ac_status=$?; echo "ac_status=$ac_status"
(exit 3); a=$? b=$?; echo "$a $b"
f() { return 4; }; f; st=$?; echo "st=$st"
a=$(exit 5) b=$?; echo "after subst: $? $b"
false; a=$(true); echo "subst resets: $?"
false; a=1; echo "plain assignment: $?"
try='(exit 6)'
{ (eval $try) 2>&1
  ac_status=$?
  test $ac_status = 0; }
echo "eval in subshell: $ac_status, group: $?"
false
if test $? -ne 0; then echo "test of \$? sees 1"; fi
false || { rc=$?; echo "rc in || group: $rc"; }
