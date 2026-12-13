# azsh

[![CI](https://github.com/AzusaOS/azsh/actions/workflows/ci.yml/badge.svg)](https://github.com/AzusaOS/azsh/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/azsh.svg)](https://crates.io/crates/azsh)
[![docs.rs](https://img.shields.io/docsrs/azsh)](https://docs.rs/azsh)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

A bash-compatible shell written entirely in Rust, with a single dependency
([oscall](https://crates.io/crates/oscall)) and no libc. Built with
[fullrust](https://github.com/KarpelesLab/fullrust) it is one static binary
that needs nothing but the Linux kernel.

## Commands come from apkg

On start, azsh takes the host's own binary directories out of `PATH`
(`/bin`, `/sbin`, `/usr/bin`, `/usr/sbin`, `/usr/local/bin`,
`/usr/local/sbin`) and puts `@/bin:@/sbin` where the first of them was:

```console
$ PATH=/home/me/bin:/usr/local/bin:/usr/bin:/bin azsh -c 'echo $PATH'
/home/me/bin:@/bin:@/sbin
```

An `@/<dir>` entry is not a directory. A command `foo` is looked up there
by asking the apkg daemon which package provides `<dir>/foo`, with one
ioctl on its mount (`/pkg/main`, or `~/pkg/main`; see apkg's
`docs/ioctl.md`). The host platform is asked first, then `linux.any` and
`any.any`, and the command runs from `/pkg/main/<package>/<dir>/foo`:

```console
$ azsh -c 'type ls'
ls is /pkg/main/sys-apps.coreutils.core.9.3.linux.amd64/bin/ls
```

Lookups are remembered like bash's `hash` (`hash -r` forgets them). Other
`PATH` entries work as usual. `azsh --system-path` keeps `PATH` as it was.

Other programs know nothing of `@/` entries, so the `PATH` that commands
started by azsh receive has them turned back into real directories: the
system directories taken out on start, in their order, or
`/usr/local/<dir>:/usr/<dir>:/<dir>` when there were none. A child azsh
filters that `PATH` again, which gives the same `@/bin:@/sbin`:

```console
$ PATH=/home/me/bin:/usr/local/bin:/usr/bin:/bin azsh -c 'env | grep ^PATH='
PATH=/home/me/bin:/usr/local/bin:/usr/bin:/bin
```

## Fallback applets

When a command is found nowhere, azsh runs a small built-in version
instead, busybox style, so a host without coreutils (or without
`/pkg/main`) still has the basics, following the GNU tools' output,
messages and exit statuses: `[`, `basename`, `cat`, `chmod`, `clear`,
`cp`, `cut`, `date` (with GNU `-d` date strings), `df`, `dirname`, `du`,
`echo`, `env`, `expr`, `false`, `find`, `grep`, `head`, `id`, `kill`,
`ln`, `ls`, `mkdir`, `mktemp`, `mv`, `od`, `printf`, `pwd`, `readlink`,
`realpath`, `rm`, `rmdir`, `sed`, `seq`, `sleep`, `sort`, `stat`, `tail`
(with `-f`/`-F`), `tee`, `test`, `touch`, `tr`, `true`, `uname`, `uniq`,
`wc`, `which`, `xargs`, `yes`.

They also run when azsh is started under their name (`ln -s azsh ls`) or
with `azsh --applet NAME ARGS...`; `azsh --applets` lists them.

## Building

```console
$ cargo build --release                 # ordinary build, for development
```

The static, libc-free binary, with the fullrust toolchain or its Docker
image:

```console
$ cargo +fullrust-1.95 build --release --target x86_64-unknown-linux-fullrust
$ docker run --rm -v "$PWD":/src ghcr.io/karpeleslab/fullrust:latest build --release
```

Targets: `x86_64`, `aarch64`, `i686` and `armv7` (`-unknown-linux-fullrust`,
`armv7-unknown-linux-fullrusteabihf`). Release binaries for all four are
attached to each GitHub release.

## Usage

```
azsh [options] [script [args...]]
azsh [options] -c command [name [args...]]
azsh --applet name [args...]
```

Options: `-c`, `-s`, `-i`, `-l`/`--login`, every `set` letter and `-o name`,
`--norc`, `--noprofile`, `--rcfile FILE`, `--posix`,
`--system-path`, `--applet`, `--applets`, `--version`.

Interactive shells read `~/.azshrc`; login shells read `/etc/profile`, then
`~/.azsh_profile` or `~/.profile`, and `~/.azsh_logout` on exit. History
goes to `~/.azsh_history`.

## What works

Behaviour is checked against bash 5.3 by differential tests: the expected
outputs in `tests/` come from bash. `tests/compat/*.sh` are idioms taken
from real-world scripts (autoconf, libtool, bash-completion, profile
files), each run under azsh and compared with the `.out` bash produced;
`AZSH_COMPAT_BASH=/bin/bash cargo test --test compat` regenerates them.
Autoconf `configure` runs, libtool, `eselect` and the git completion
script give the same results under azsh as under bash.

Bash's own test suite runs too: `tools/bash-suite.sh TESTS_DIR DIFF_DIR`,
given the `tests/` dir of an extracted bash-5.3 tarball, runs each
`run-*` script with `THIS_SH` set to azsh (in a `bwrap` sandbox when
available), prints a pass/fail table and saves the diffs against the
`.right` files. Currently 28 of the 75 tests that pass under bash 5.3 on
the reference machine pass under azsh (11 more fail under bash itself
there: no tty, no bash build tree); most failures are a few lines of a
long test. Known deliberate differences: `--help` text, `~/.azsh_logout`
instead of `~/.bash_logout`, `BASH_VERSION` and `\v` as azsh sets them.

- **Grammar**: pipelines (`|`, `|&`), lists, `!`, `time [-p]`, `if`,
  `while`, `until`, `for ... in`, `for ((;;))`, `select`, `case` (`;;`,
  `;&`, `;;&`), `{ }`, `( )`, functions, `coproc`, `[[ ]]` (with `=~`),
  `(( ))`, aliases, here-documents and here-strings, `set -v`, bash-style
  syntax errors, bash 5.3's `${ list; }` and `${| list; }`
- **Expansions**: brace expansion, tilde (`~`, `~user`, `~+`, `~-`, after
  `=`/`:` in assignments), every `${...}` operator (substrings,
  `/pat/rep`, case changes, `${!name}`, `${!prefix*}`, `@Q` and the other
  transformations), command substitution, `$(( ))` and `$[ ]`, process
  substitution `<(...)`/`>(...)`, field splitting, pathname expansion with
  extglob, globstar, nullglob, failglob, dotglob, nocaseglob, GLOBIGNORE
- **Variables**: indexed and associative arrays, `+=`, attributes
  (`declare -aAilunrxg`), namerefs, `local`, `RANDOM`, `SECONDS`,
  `LINENO`, `FUNCNAME`, `BASH_SOURCE`, `PIPESTATUS`, `BASH_REMATCH`,
  `DIRSTACK` and the other special variables; `BASH_VERSION` reads as bash
  5.2 for script compatibility, `AZSH_VERSION` is azsh's own
- **Job control**: process groups, terminal handoff, Ctrl-Z, `jobs`, `fg`,
  `bg`, `disown`, `suspend`, `wait -n/-f/-p`, `kill` with job specs,
  `set -b`
- **Traps**: every signal, `EXIT`, `ERR`, `DEBUG` (before simple and
  compound commands, `extdebug`), `RETURN`; `BASH_ARGV`/`BASH_ARGC`,
  `BASH_COMMAND`, `BASH_SUBSHELL`
- **Interactive**: a readline-compatible line editor with emacs and vi
  modes, `bind` (including `-x`) and inputrc, search, kill ring, undo,
  UTF-8 and wide characters; history with `!` expansion, `history`, `fc`,
  `HISTTIMEFORMAT`, `histverify`, `lithist`; programmable completion
  (`complete`, `compgen`, `compopt`) where command names also come from
  apkg (`@/bin` entries are listed through the daemon); bash prompt
  escapes; `read -e`
- **Errors**: messages as bash prints them (`script: line N: ...`),
  `command_not_found_handle`, `set -e`/`-u`/`-k`/`-t`, `-O`/`+O` on the
  command line
- **Builtins**: all of bash's except those listed below, including
  `printf` with every conversion and `%(fmt)T` (local time from TZif
  files), `getopts`, `read` with its options, `mapfile`, `declare`, `let`,
  `shopt`, `pushd`/`popd`/`dirs`, `ulimit`, `times`, `help`, `enable`,
  `caller`; `help` has azsh's own description of each, also in
  [docs/builtins.md](docs/builtins.md)

## Not yet

- `bash --pretty-print`
- Locale-aware collation (sorting is by byte); locales other than UTF-8

## Design

azsh is a library with a thin binary: `azsh::main` is the whole program
and `azsh::Shell` can be embedded. Every system call goes through oscall
(raw system calls on Linux); the `sys` module holds the few a shell needs
that oscall has no portable wrapper for (`dup3` onto a chosen descriptor,
`execve`, `wait4`). azsh never starts a thread, which is what makes running
Rust code after `fork` sound under fullrust.

| Module | |
|---|---|
| `parser`, `ast`, `print` | recursive-descent parser (one complete command at a time, aliases), and the tree printed back as text |
| `shell`, `expand`, `params`, `redir`, `procsub`, `brace` | execution, word expansion, parameters, redirections |
| `vars`, `arith` | variables, arrays and attributes; arithmetic |
| `glob`, `regex` | patterns with extglob, pathname expansion; POSIX extended regular expressions |
| `jobs`, `trap` | job control, signals and traps |
| `edit` | line editor, history, completion, prompts, startup files |
| `builtins*`, `printf`, `test`, `shopt`, `tz` | builtin commands; time zones |
| `path`, `apkg` | `PATH` rewrite, lookup, apkg ioctl client |
| `applets` | fallback utilities |
| `sys` | the system layer over oscall |

## License

MIT
