recho() { local i=1 a; for a; do printf "argv[%d] = <%s>\n" $i "$a"; i=$((i+1)); done; }
set -- ' abc' 'def ghi' 'jkl '
for i in 1 2 3 4 5 6; do
case $i in 1) IFS=:;; 2) unset IFS;; 3) IFS=' :';; 4) IFS=': ';; 5) IFS=$' \t\n';; 6) IFS=;; esac
echo "-- $i"
recho ${var-$@}
recho ${var-$*}
recho ${var-x$@y}
recho ${var-${@}}
recho ${var-"$@"}
done
unset IFS
# ${x?} without a colon: "parameter not set".
(echo ${x?})
# POSIX mode: ${!?} is $! with ?.
(set -o posix; eval 'echo ${!?}')
# $'...' in a pattern in a here-document is expanded; in double quotes
# ${$'x1'} is ${x1}; a bad ${...} shows $'t' as 't'.
x=OK$'a\t\'\tb'
while IFS= read -r l; do echo "$l"; done <<EOF
7: ${x%$'a\t\'\tb'}
8: ${x#$'a\t\'\tb'}
EOF
x=notOK
x1=not
echo "${x#${$'x1'%$'t'}}"
echo "${x#${$'x1'%'t'}}"
echo "${$'x1'}"
(echo "${x#${'x1'%$'t'}}")
(echo ${$'x1'})
