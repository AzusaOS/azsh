# BASH_XTRACEFD: checked when set; set -x writes there; unset closes it.
BASH_XTRACEFD=4
BASH_XTRACEFD=' 5x'
exec 4>trace.out
exec 5<trace.out
BASH_XTRACEFD=5
BASH_XTRACEFD=4
set -x
echo 1
[[ a == b ]]
for i in 1; do :; done
x=2
unset BASH_XTRACEFD
echo 2 >&4
echo 3
set +x
while IFS= read -r l; do printf "%s\n" "$l"; done < trace.out
declare BASH_XTRACEFD=9; BASH_XTRACEFD=; set -x; : ok
