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

## Fallback applets

When a command is found nowhere, azsh runs a small built-in version
instead, busybox style, so a host without coreutils (or without
`/pkg/main`) still has the basics: `basename`, `cat`, `cp`, `dirname`,
`head`, `ln`, `ls`, `mkdir`, `mv`, `rm`, `rmdir`, `sleep`, `touch`, `wc`.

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

Options: `-c`, `-s`, `-i`, `-e`, `-u`, `-x`, `-f`, `-C`, `-n`, `-o name`,
`--system-path`, `--applet`, `--applets`, `--version`.

## What works

- Simple commands, pipelines (`|`, `|&`), lists (`;`, `&`, `&&`, `||`, `!`)
- `if`, `while`, `until`, `for ... in`, `case` (with `;;`, `;&`, `;;&`),
  `{ }`, `( )`, functions (`f() {}`, `function f {}`) with `local`
- `[[ ]]` (no `=~` yet), `(( ))`, `$(( ))` with the full C operator set
- Quoting: `'...'`, `"..."`, `$'...'`, backslashes
- Expansions: `$var`, `${var}`, `${#var}`, `${var:-w}`, `:=`, `:?`, `:+`,
  `#`, `##`, `%`, `%%`, special parameters, `~`, `$(...)`, `` `...` ``,
  field splitting on `IFS`, globbing (`*`, `?`, `[...]`, classes)
- Redirections: `<`, `>`, `>>`, `>|`, `<>`, `<&`, `>&`, `&>`, `&>>`,
  `<<`, `<<-`, `<<<`, `N>&-`
- Builtins: `:`, `.`/`source`, `[`/`test`, `break`, `builtin`, `cd`,
  `command`, `continue`, `echo`, `eval`, `exec`, `exit`, `export`, `false`,
  `hash`, `local`, `printf`, `pwd`, `read`, `readonly`, `return`, `set`,
  `shift`, `trap` (`EXIT` only), `true`, `type`, `umask`, `unset`, `wait`
- `set -e`, `-u`, `-x`, `-f`, `-C`, `-n`, `-o pipefail`

## Not yet

Arrays, `+=`, brace expansion, aliases, job control (`fg`, `bg`, `jobs`,
process groups), signal traps, `=~`, `for ((;;))`, `${var/pat/rep}` and
substring expansion, `getopts`, line editing and history, `$LINENO`, local
time zones in `ls -l` (times are UTC).

## Design

azsh is a library with a thin binary: `azsh::main` is the whole program
and `azsh::Shell` can be embedded. Every system call goes through oscall
(raw system calls on Linux); the `sys` module holds the few a shell needs
that oscall has no portable wrapper for (`dup3` onto a chosen descriptor,
`execve`, `wait4`). azsh never starts a thread, which is what makes running
Rust code after `fork` sound under fullrust.

| Module | |
|---|---|
| `parser`, `ast` | recursive-descent parser, one complete command at a time |
| `shell`, `expand`, `redir` | execution, word expansion, redirections |
| `builtins`, `test`, `arith` | builtin commands, `test`/`[[ ]]`, arithmetic |
| `path`, `apkg` | `PATH` rewrite, lookup, apkg ioctl client |
| `applets` | fallback utilities |
| `sys` | the system layer over oscall |

## License

MIT
