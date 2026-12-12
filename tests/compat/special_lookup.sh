# Functions hide special builtins, except in POSIX mode.
eval() { echo myeval; }
type eval
eval echo hi
set -o posix
type eval
command -v eval
eval echo hi2
unset -f eval
f=x; set +o posix
cd() { echo mycd; }
set -o posix
cd /
type cd
