# ulimit: values taken as bash takes them, errors, units.
ulimit -S -c 0
ulimit -Sc 3 -c; echo "set and show: $?"
ulimit -c -Sc 4; echo "show and set: $?"
ulimit -Sc; ulimit -Sc5; ulimit -Sc
ulimit -Scn; echo "-cn: $?"
ulimit -Sc 0x10; ulimit -Sc 010; ulimit -Sc; ulimit -Sc 1k; ulimit -Sc +5; ulimit -Sc ' 5'; ulimit -Sc ''
ulimit -Sc 99999999999999999999999; echo "range: $?"
ulimit -Sc 0 -p 5 -c 7; echo "stops at -p: $?"; ulimit -Sc
ulimit -z; echo "-z: $?"
ulimit -c -1; echo "-c -1: $?"
ulimit -S -f 10; ulimit -S -f
set -o posix; ulimit -S -f; ulimit -S -f 10; ulimit -S -f; set +o posix; ulimit -S -f
ulimit -Sf -- 3; ulimit -Sf
ulimit -S 4; ulimit
ulimit -p; ulimit -a 5 >/dev/null; echo "-a 5: $?"
ulimit -- -n; echo "-- -n: $?"
