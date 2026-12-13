# `!` and `time` repeated at the start of a pipeline, `set +o vi` in
# emacs mode, `set -e` in `${ }`.
TIMEFORMAT='timed'
!; echo "!: $?"
! !; echo "! !: $?"
! ! ! true; echo "! ! ! true: $?"
time time :; echo "time time: $?"
time ! time true; echo "time ! time: $?"
time time -p : 2>&1 | { read -r l; echo "time time -p: $l"; }
time -p time : 2>&1 | { read -r l; echo "time -p time: $l"; }
time -- : 2>&1 | { read -r l; echo "time --: $l"; }
set -o emacs; set +o vi; shopt -po emacs vi
set -o vi; set +o emacs; shopt -po emacs vi
set +o vi; shopt -po emacs vi
set -e
x=${ false; echo "went on: $-"; }; echo "$x"
x=${ set +e; }; echo "after: $-"
set -o posix
x=${ echo "posix: $-"; }; echo "$x"
