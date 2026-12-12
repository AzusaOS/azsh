# set -u with set -e: an unbound variable ends the script with status 1.
set -eu
echo "${maybe_unset:-default}"
arr=()
echo "count ${#arr[@]}"
echo "$really_unset"
echo "not reached"
