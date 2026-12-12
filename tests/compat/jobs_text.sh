# The text jobs shows for compound commands: bash's layout.
while :; do :; done &
if :; then while :; do :; done; fi &
for i in 1; do while :; do :; done; done &
case x in x) while :; do :; done;; esac &
{ while :; do :; done; } &
jobs
kill %1 %2 %3 %4 %5
wait 2>/dev/null
echo done
