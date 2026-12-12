# Without `set -o history`, `set -H` expands nothing.
set -H
echo a
echo !!
echo '!!' "!x"
