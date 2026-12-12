#!/bin/sh
# Run bash's own test suite (the tests/ dir of a bash source tarball) under
# azsh, the way bash's tests/run-* scripts do, and print a pass/fail table.
#
# usage: tools/bash-suite.sh [-n] [-s SHELL] [-j JOBS] [-t SECS] TESTS_DIR DIFF_DIR [run-NAME...]
#
#   TESTS_DIR  the tests/ dir of an extracted bash source tree (bash-5.3).
#              Its sibling support/ dir supplies recho.c, zecho.c, printenv.c
#              and xcase.c, built here with cc. Nothing else is built.
#   DIFF_DIR   where each failing test's diff against its .right file goes,
#              as NAME.diff (created; old *.diff files in it are removed).
#   -s SHELL   the shell under test (default: target/release/azsh, else
#              target/debug/azsh). Run it with -s /bin/bash once to see which
#              tests fail for reasons of this machine, not of the shell.
#   -j JOBS    tests run at once (default 1; timing-sensitive tests may
#              fail when the machine is busy).
#   -t SECS    time limit for one run-* script (default 120).
#   -n         no sandbox: by default, with bwrap installed, each test
#              runs with / read-only, a private /tmp, and only its own
#              work dir writable.
#   run-NAME   only these tests (default: every run-* but run-all,
#              run-minimal and run-gprof).
#
# Each run-* script runs with `sh`, in its own fresh copy of TESTS_DIR, with
# THIS_SH, BASH_TSTOUT, BUILD_DIR, TMPDIR and PATH=.:$PATH set as run-all
# sets them. THIS_SH is a link named bash to the shell, as the tests print
# the shell's name; AZSH_SYSTEM_PATH=1 keeps /usr/bin in azsh's PATH. A test passes when its run-* script prints nothing to stdout
# (bash's own rule: "any output indicates a possible anomaly"); what it does
# print, the diff, is saved to DIFF_DIR.
#
# Tests listed in ENV_DEPENDENT fail under bash 5.3 itself on the machine
# the list was made on; they show as FAIL(env) and are not counted.

# Made with bash 5.3 (Gentoo) on Linux, no controlling tty, no bash build
# tree: builtins (no loadable builtins), execscript and history (no tty for
# job control), glob-bracket and heredoc (want the build dir), intl (older
# Unicode tables), printf (libc %ls), quotearray (bash patch level), read and
# vredir (/dev/tty), trap (SIGCHLD timing).
ENV_DEPENDENT="builtins execscript glob-bracket heredoc history intl printf quotearray read trap vredir"

set -u
shell=
jobs=1
limit=120
use_bwrap=yes
while getopts s:j:t:n opt; do
	case $opt in
	n) use_bwrap=no ;;
	s) shell=$OPTARG ;;
	j) jobs=$OPTARG ;;
	t) limit=$OPTARG ;;
	*) sed -n '4,5p' "$0" >&2; exit 2 ;;
	esac
done
shift $((OPTIND - 1))
if [ $# -lt 2 ]; then
	sed -n '4,5p' "$0" >&2
	exit 2
fi
tests=$1
diffs=$2
shift 2

here=$(cd "$(dirname "$0")/.." && pwd)
if [ -z "$shell" ]; then
	for d in "${CARGO_TARGET_DIR:-$here/target}"/release "${CARGO_TARGET_DIR:-$here/target}"/debug; do
		if [ -x "$d/azsh" ]; then shell=$d/azsh; break; fi
	done
fi
case $shell in
'') echo "bash-suite: no azsh binary; build it or pass -s" >&2; exit 2 ;;
/*) ;;
*) shell=$(cd "$(dirname "$shell")" && pwd)/$(basename "$shell") ;;
esac
tests=$(cd "$tests" && pwd) || exit 2
[ -f "$tests/run-all" ] || { echo "bash-suite: $tests has no run-all" >&2; exit 2; }
mkdir -p "$diffs" && diffs=$(cd "$diffs" && pwd) || exit 2
rm -f "$diffs"/*.diff

work=$(mktemp -d "${TMPDIR:-/tmp}/bash-suite.XXXXXX") || exit 2
trap 'rm -rf "$work"' 0
trap 'exit 130' 1 2 3 15

# The helper programs the tests call, built once.
mkdir -p "$work/bin"
: > "$work/bin/config.h"
for h in recho zecho printenv xcase; do
	if ! cc -O -w -I"$work/bin" -o "$work/bin/$h" "$tests/../support/$h.c" 2>"$work/bin/$h.err"; then
		echo "bash-suite: cannot build $h:" >&2
		cat "$work/bin/$h.err" >&2
		exit 2
	fi
done

# The tests use the shell's name (`\s` in prompts, `type bash`, `$0` of
# `-c`): run it under the name bash.
this_sh=$shell
if [ "$(basename "$shell")" != bash ]; then
	ln -s "$shell" "$work/bin/bash"
	this_sh=$work/bin/bash
fi

if [ $# -eq 0 ]; then
	set -- $(cd "$tests" && for x in run-*; do
		case $x in
		run-all | run-minimal | run-gprof | *.orig | *~) ;;
		*) echo "$x" ;;
		esac
	done)
fi

# The tests write and delete files (some outside TMPDIR, as /tmp/x): with
# bwrap, each runs with the whole file system read-only but for the work
# dir, and a private /tmp. -n turns that off.
sandbox=
if [ "$use_bwrap" = yes ] && command -v bwrap >/dev/null 2>&1; then
	sandbox="bwrap --ro-bind / / --tmpfs /tmp --bind $work $work --dev /dev --proc /proc --die-with-parent"
	# The shell itself may be under /tmp.
	shelldir=$(dirname "$(readlink -f "$shell")")
	case $shelldir in /tmp/*) sandbox="$sandbox --ro-bind $shelldir $shelldir" ;; esac
	sandbox="$sandbox --"
elif [ "$use_bwrap" = yes ]; then
	echo "bash-suite: bwrap not found, running the tests unsandboxed" >&2
fi

# Run one test: $1 is the run-* name. Writes $work/res/NAME (PASS/FAIL/TIME).
run_one() {
	name=${1#run-}
	dir=$work/t-$name
	mkdir -p "$dir/tmp"
	cp -R "$tests" "$dir/tests"
	cp "$work/bin/recho" "$work/bin/zecho" "$work/bin/printenv" "$work/bin/xcase" "$dir/tests/"
	(
		cd "$dir/tests" || exit 2
		unset BASH_ENV ENV CDPATH GLOBIGNORE POSIXLY_CORRECT OLDPWD
		# azsh keeps the host's /usr/bin in PATH, as the tests want awk
		# and others from it.
		AZSH_SYSTEM_PATH=1 THIS_SH=$this_sh BASH_TSTOUT=$dir/tstout BUILD_DIR=$dir TMPDIR=$dir/tmp \
			PATH=.:$dir/tests:$PATH timeout -k 5 "$limit" $sandbox sh "./run-$name" </dev/null >"$dir/out" 2>"$dir/err"
	)
	st=$?
	if [ $st -eq 124 ] || [ $st -eq 137 ]; then
		r=TIME
		echo "(timed out after ${limit}s)" >>"$dir/out"
	elif [ -s "$dir/out" ]; then
		r=FAIL
	else
		r=PASS
	fi
	if [ $r != PASS ]; then
		# `diff` calls output with a NUL in it binary: show it as text.
		sed -n 's/^Binary files \(.*\) and \(.*\) differ$/\1\n\2/p' "$dir/out" | {
			read -r a && read -r b && (cd "$dir/tests" && diff -a "$a" "$b") >>"$dir/out"
		}
		cp "$dir/out" "$diffs/$name.diff"
	fi
	echo $r >"$work/res/$name"
	rm -rf "$dir"
}

mkdir -p "$work/res"
if [ "$jobs" -le 1 ]; then
	for t; do run_one "$t"; done
else
	# Job control on, so background tests do not start with SIGINT and
	# SIGQUIT ignored (trap.tests and others print the trap list).
	set -m
	running=0
	for t; do
		run_one "$t" &
		running=$((running + 1))
		if [ $running -ge "$jobs" ]; then
			wait
			running=0
		fi
	done
	wait
fi

pass=0 fail=0 envf=0
for t; do
	name=${t#run-}
	r=$(cat "$work/res/$name" 2>/dev/null || echo FAIL)
	case " $ENV_DEPENDENT " in
	*" $name "*)
		if [ "$r" != PASS ]; then r="$r(env)"; envf=$((envf + 1)); else pass=$((pass + 1)); fi
		;;
	*)
		if [ "$r" = PASS ]; then pass=$((pass + 1)); else fail=$((fail + 1)); fi
		;;
	esac
	lines=
	[ -f "$diffs/$name.diff" ] && lines=" ($(wc -l <"$diffs/$name.diff") diff lines)"
	printf '%-16s %s%s\n' "$name" "$r" "$lines"
done
echo
echo "passed $pass of $((pass + fail)) (plus $envf failing under bash too on this machine)"
echo "shell: $shell"
[ $fail -eq 0 ]
