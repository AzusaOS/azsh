# The SIGCHLD trap runs once per child that ended, and not in the middle
# of a wait.
trap 'echo "chld $?"' CHLD
read -t 0.1 <> <(:) & read -t 0.1 <> <(:) &
wait; echo "wait: $?"
(:); echo subshell
true | true; echo pipeline
x=$(:); echo comsub
trap - CHLD
(:); echo untrapped
