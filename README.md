# azsh

[![CI](https://github.com/AzusaOS/azsh/actions/workflows/ci.yml/badge.svg)](https://github.com/AzusaOS/azsh/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/azsh.svg)](https://crates.io/crates/azsh)
[![docs.rs](https://img.shields.io/docsrs/azsh)](https://docs.rs/azsh)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

A Bash-compatible Linux shell written in Rust with one dependency,
[oscall](https://crates.io/crates/oscall). Built with
[fullrust](https://github.com/KarpelesLab/fullrust) it is one static binary
that needs nothing but the Linux kernel.

## Command lookup

On regular Linux systems, azsh searches the inherited `PATH` in order.
An explicitly empty `PATH` stays empty. If the environment omits `PATH`,
azsh uses `/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin`.
Running `unset PATH` later clears the command cache. It leaves only
the current directory in the shell's file search. Builtins and fallback
applets remain available.

### With apkg

When the system apkg mount at `/pkg/main` answers queries at startup,
azsh takes the host's own binary directories out of `PATH`
(`/bin`, `/sbin`, `/usr/bin`, `/usr/sbin`, `/usr/local/bin`,
`/usr/local/sbin`) and puts `@/bin:@/sbin` where the first of them was:

```console
$ PATH=/home/me/bin:/usr/local/bin:/usr/bin:/bin azsh -c 'echo $PATH'
/home/me/bin:@/bin:@/sbin
```

An ordinary directory at `/pkg/main` keeps the regular Linux behavior.
If only `~/pkg/main` is mounted, add `@/bin` or `@/sbin` to `PATH` explicitly
to search it.

An `@/<dir>` entry selects apkg. A command `foo` is looked up there
by asking the apkg daemon which package provides `<dir>/foo`, through the
ioctl interface on its mount (`/pkg/main`, or `~/pkg/main`; see apkg's
`docs/ioctl.md`). The host platform is asked first, then `linux.any` and
`any.any`, and the command runs from `/pkg/main/<package>/<dir>/foo`:

```console
$ azsh -c 'type ls'
ls is /pkg/main/sys-apps.coreutils.core.9.3.linux.amd64/bin/ls
```

Lookups are cached as in Bash. Use `hash -r` to clear the cache. A
temporary `PATH=... command` bypasses the cache for that invocation.
Enable `shopt -s checkhash` to repeat the search if a cached executable
disappears. POSIX mode enables that check automatically.
Use `azsh --system-path` to keep the incoming search path. Set
`AZSH_SYSTEM_PATH=1` in the environment to apply the same choice to
nested azsh processes. Any nonempty value enables it.

External programs receive real directories. Each `@/<dir>` expands to the
removed directories whose final component is `<dir>`, in their original
order within that group. With `@/bin:@/sbin`, all `bin` entries therefore
come before the `sbin` entries. When no system directories were removed,
the fallback is `/usr/local/<dir>:/usr/<dir>:/<dir>`.

```console
$ PATH=/usr/local/sbin:/usr/bin:/sbin:/bin azsh -c '/usr/bin/printenv PATH'
/usr/bin:/bin:/usr/local/sbin:/sbin
```

## Fallback applets

If command lookup fails, azsh can run a bundled utility. To select one
directly, run `azsh --applet NAME ARGS...` or invoke a link to azsh named
after that utility. `azsh --applets` lists the available names. See the
[applet reference](docs/applets.md) for flags, examples and limitations.

<!-- applets:start -->
`[`, `basename`, `cat`, `chmod`, `clear`, `cmp`, `comm`, `cp`,
`cut`, `date`, `df`, `dirname`, `du`, `echo`, `env`, `expr`,
`false`, `find`, `grep`, `head`, `hostname`, `id`, `install`, `kill`,
`ln`, `logname`, `ls`, `mkdir`, `mkfifo`, `mktemp`, `mv`, `nproc`,
`od`, `paste`, `printenv`, `printf`, `pwd`, `readlink`, `realpath`, `rm`,
`rmdir`, `sed`, `seq`, `sleep`, `sort`, `stat`, `sync`, `tac`,
`tail`, `tee`, `test`, `touch`, `tr`, `true`, `tty`, `uname`,
`uniq`, `wc`, `which`, `whoami`, `xargs`, `yes`.
<!-- applets:end -->

## Building

```console
$ cargo build --locked --release        # ordinary development build
```

Build a static, libc-free binary with the fullrust toolchain or its Docker image.

```console
$ cargo +fullrust-1.100 build --locked --release --target x86_64-unknown-linux-fullrust
$ docker run --rm -v "$PWD":/src ghcr.io/karpeleslab/fullrust:latest build --release
```

Rust 1.95 is the minimum for ordinary Linux builds. For static builds,
use fullrust 1.100 with one of these targets.

- `x86_64-unknown-linux-fullrust`
- `i686-unknown-linux-fullrust`
- `aarch64-unknown-linux-fullrust`
- `armv7-unknown-linux-fullrusteabihf`

ARMv7 with fullrust 1.95 can fail assembling `oscall` with `bx` or `blx`
diagnostics during a release build. Disable link-time optimization for
that build only.

```console
$ CARGO_PROFILE_RELEASE_LTO=false cargo +fullrust-1.95 build --locked --release --target armv7-unknown-linux-fullrusteabihf
```

## Usage

```
azsh [options] [script [args...]]
azsh [options] -c command [name [args...]]
azsh --applet name [args...]
```

| Options | Effect |
|---|---|
| `-c`, `-s`, `-i` | Read a command string, read standard input, or force interactive mode. After the command string the first operand becomes `$0` and the rest become positional arguments. |
| `-e`, `-u`, `-x`, `-n`, `-o NAME`, `+o NAME` | Set or unset [shell options](docs/builtins.md). `--verbose` is `-v`. |
| `-O NAME`, `+O NAME` | Set or unset a `shopt` option before parsing. Use `-O extglob` for extended patterns in the first command. |
| `-l`, `--login`, `--noprofile` | Start a login shell or suppress profiles. |
| `--norc`, `--rcfile FILE`, `--init-file FILE`, `--noediting` | Suppress or replace the interactive rc file, or turn off line editing. |
| `-r`, `--restricted`, `--posix` | Enable restricted shell behavior or POSIX mode. |
| `--pretty-print` | Print formatted shell commands and exit. |
| `-D`, `--dump-strings`, `--dump-po-strings` | Print localizable strings in plain or gettext format and exit. |
| `--debugger`, `--debug` | Load bashdb and enable `extdebug` if installed. `--debug` alone is accepted for compatibility and has no effect. |
| `--system-path`, `--applet NAME`, `--applets` | Keep the incoming `PATH`, run a bundled utility, or list them. |
| `--help`, `--version`, `--` | Show CLI help, print the version, or end option processing. |

Interactive non-login shells read `$HOME/.azshrc`. Login shells read
`/etc/profile` then the first of `$HOME/.azsh_profile` and `$HOME/.profile`.
On explicit exit or logout, and when an interactive login session ends,
a login shell reads `$HOME/.azsh_logout`. When invoked as `bash` or
`rbash` it reads `$HOME/.bash_logout` instead.
Interactive POSIX shells use `$ENV`
for the rc file. Noninteractive shells outside POSIX mode read `$BASH_ENV`
before the script. Startup files see the invocation's arguments. Printing
and string extraction skip startup files and execute no input commands,
whether input comes from `-c`, a file or standard input.

Interactive history defaults to `$HOME/.azsh_history`. Scripts have no
default history file. To load and save history in a script, set `HISTFILE`
before `set -o history`. Use `set -H` on a separate line to enable history
expansion in subsequent commands. For example, `!!` repeats the previous
command and `!$` selects its last word. Here-document bodies skip history
expansion. New history files use mode `0600`, subject to your umask.

## Compatibility and tests

```console
$ cargo test --locked --no-fail-fast
$ cargo test --locked --test compat
$ cargo clippy --locked --all-targets -- -D warnings
```

The compatibility tests run each `tests/compat/*.sh` script in a fresh
directory with a controlled environment. They compare combined output
and exit status against the checked-in Bash 5.3 results. A script has
20 seconds and 512 KiB of output. The runner reports the first difference
for every failing script. `AZSH_COMPAT_BASH=/bin/bash cargo test --test compat`
**rewrites** the expected results. Use that command only when updating
the reference with a known Bash version.

To run the separate upstream suite, pass an extracted Bash 5.3 test
directory to `tools/bash-suite.sh TESTS_DIR DIFF_DIR`. The script runs
the `run-*` tests with `THIS_SH` set to azsh and records differences from
the `.right` files. Results depend on the terminal, locales and Bash build
tree. Run both shells in the same environment and use separate output
directories. Each run clears the old diff files in its output directory.

```sh
cargo build --locked --release
results=$(mktemp -d)
sh tools/bash-suite.sh -s /bin/bash "$tests" "$results/bash"
sh tools/bash-suite.sh -s "${CARGO_TARGET_DIR:-target}/release/azsh" "$tests" "$results/azsh"
```

Set `tests` to the extracted Bash `tests` directory before running these
commands. A run exits with status 1 when a counted group differs. Compare
individual group results against the reference run. The driver's fixed
list of environment-dependent groups can differ from a local Bash run.
A group can fail over a single diagnostic. The help text, login files
and version strings differ from Bash.

`AZSH_REGEN_DOCS=1 cargo test --test docs` updates the builtin reference
and the applet list in this README. The same tests check coverage of the
applet reference.

## What works

- **Arithmetic** uses the [behavior specification](docs/spec/arith.md)
  for `$((...))`, `((...))`, `let`, integer assignments, array subscripts,
  numeric comparisons and arithmetic loops.
- **Grammar** includes pipelines (`|`, `|&`), lists, `!`, `time [-p]`,
  `if`, `while`, `until`, `for`, `select`, `case` (`;;`, `;&`, `;;&`),
  groups, subshells, functions, `coproc`, `[[ ]]` with `=~`, aliases,
  here-documents and here-strings.
- **Expansions** include braces, tildes, parameter operators, substitutions,
  field splitting and pathname expansion. Bash 5.3's `${ list; }` captures
  output in the current shell and `${| list; }` takes the local `REPLY`.
  Bracket expressions support POSIX character classes, collating symbols
  such as `[[.hyphen.]]` and ranges such as `[[.a.]-[.z.]]`.
  Pattern options include `extglob`, `globstar`, `nullglob`, `failglob`,
  `dotglob`, `nocaseglob` and `GLOBIGNORE`.
- **Variables** support indexed and associative arrays, `+=`, attributes,
  namerefs and local scope. Special variables include `RANDOM`, `SECONDS`,
  `LINENO`, `FUNCNAME`, `BASH_SOURCE`, `PIPESTATUS`, `BASH_REMATCH` and
  `DIRSTACK`. `BASH_VERSION` reports `5.3.0(1)-release` for compatibility.
  `AZSH_VERSION` gives azsh's own version. The associative arrays
  `BASH_ALIASES` and `BASH_CMDS` expose aliases and cached command paths.
- **Job control and traps** cover process groups, terminal handoff,
  Ctrl-Z, `jobs`, `fg`, `bg`, `disown`, `suspend`, `wait -n/-f/-p`,
  signal traps, `EXIT`, `ERR`, `DEBUG` and `RETURN`. During a trap,
  `BASH_TRAPSIG` holds the signal or event number.
  When a function exits the shell, its arguments and local variables
  remain visible to the `EXIT` trap.
- **Interactive features** include Emacs and vi editing, `bind`, inputrc,
  search, undo, UTF-8 and wide characters, history and programmable
  completion. Command completion includes apkg providers.
- **Builtins** include `printf` with `%(fmt)T`, `getopts`, `read`,
  `mapfile`, `declare`, `let`, `shopt`, `pushd`, `popd`, `dirs`, `ulimit`,
  `times`, `enable` and `caller`. Run `help NAME` or see the
  [builtin reference](docs/builtins.md).

### Tracing and process substitution

Set `BASH_XTRACEFD` to an open, writable descriptor to send `set -x`
output to a separate file. Unsetting the variable or assigning a new
descriptor closes the old one. Use a dedicated descriptor so standard
error stays open.

```bash
exec {trace}>trace.log
BASH_XTRACEFD=$trace
set -x
echo "hello"
set +x
unset BASH_XTRACEFD
```

After a process substitution, `$!` identifies the last producer or
consumer. Save it before starting another background command. For
example, `cat <(exit 23)` succeeds when it reads the empty stream, and
the following `wait "$!"` returns 23.

## Limits and embedding

Sorting is byte-oriented. Locale-sensitive collation and general
non-UTF-8 locale handling remain incomplete. Big5 support covers
character boundaries in shell words, `read`, length, slicing and Unicode
escapes. The mapping in `src/big5.txt` can be regenerated with
`python3 tools/big5-table.py`. Building azsh uses the checked-in table.

The bundled utilities implement subsets of their GNU counterparts.
The upstream suite also exercises build-specific behavior such as
loadable Bash builtins, interactive history and terminal access.

The library exposes `azsh::main` and `azsh::Shell`. See the
[embedding example](docs/embedding.md) for handling `Flow`, exit status
and shared process state. Use a single-threaded process for shell
execution because commands can run Rust code after `fork`.

## Design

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
