# Specification: `test`, `[` and `[[ ]]`

This document specifies the conditional commands of azsh: the `test` and `[`
builtins, and the `[[ ... ]]` compound command. It is written for whoever
implements `src/test.rs`, and is meant to be enough on its own.

Every behaviour here was observed by running GNU bash 5.3 (`/bin/bash`), or
comes from POSIX (XCU, "test"). Nothing was taken from bash's sources or
manuals. The tables were produced by running bash with `LC_ALL=C.UTF-8` and
stdin from `/dev/null`. File-creating experiments ran in a bubblewrap
sandbox, as an ordinary user, unless a table says otherwise.

Conventions used in the tables:

- The **Input** column is a shell snippet run with `bash -c`.
- The **Output** column is stdout and stderr together. `⏎` separates lines.
  Every diagnostic is printed with the shell's usual prefix (`azsh: line 3: `,
  or `SCRIPT: line 3: ` in a script). The prefix is left out of the tables.
- The **St** column is the exit status of the whole snippet.

Contents:

1. [Interface in azsh](#1-interface-in-azsh)
2. [`test` and `[`: how the arguments are read](#2-test-and--how-the-arguments-are-read)
3. [`test` and `[`: the operators](#3-test-and--the-operators)
4. [`test` and `[`: errors](#4-test-and--errors)
5. [`[[ ]]`](#5--)
6. [Shared helpers](#6-shared-helpers)
   - [Tests](#tests)
7. [Points not pinned down](#7-points-not-pinned-down)

---

## 1. Interface in azsh

`src/test.rs` exports four functions:

```rust
pub fn unary_shell(sh: &mut Shell, op: &[u8], arg: &[u8]) -> Result<Option<bool>, Flow>;
pub fn test(sh: &mut Shell, args: &[Vec<u8>]) -> Exec;
pub fn test_named(sh: &mut Shell, name: &str, args: &[Vec<u8>]) -> Exec;
pub fn cond(sh: &mut Shell, toks: &[CondToken]) -> Exec;
```

All take the shell mutably and can fail with a `Flow`: `-v NAME[SUB]`
evaluates SUB, which may assign variables, run command substitutions and
end the shell on an arithmetic error (§3.8).

- `test` is the `test` builtin, and also the `test` applet
  (`src/applets/sysinfo.rs`). It receives the arguments after the command
  name. It is `test_named(sh, "test", args)`.
- `[` is `bracket()` in `src/builtins.rs`. It checks for the closing `]` and
  prints `` [: missing `]' `` with status 2 when that argument is missing (see
  §4). Otherwise it calls `test_named(sh, "[", args)` with the arguments
  between `[` and `]`. **Note:** bash's `[` still "sees" the `]` in one
  message: `` [: `)' expected, found ] `` (§4). When `name` is `[`, the
  implementation must print `found ]` where `test` would print nothing.
- `cond` runs `[[ ... ]]`. The parser (`parse_cond` in `src/parser.rs`)
  has already checked the syntax (see §5.8), so `toks` is always well
  formed. See §5.1 for the token layout.
- `unary_shell` is described in §6.

Return values: 0 is true, 1 is false, and 2 means an error (a message has been
printed). For all of them, errors that exit the shell (unbound variables, a fatal
arithmetic error) go through the `Exec` error path, as they do elsewhere in
the shell.

---

## 2. `test` and `[`: how the arguments are read

Arguments are never expanded again. They arrive as plain byte strings, and
quoting no longer matters: `[ "-n" ]` is the same as `[ -n ]`.

In this section, *N* is the number of arguments (without the command name and
without the closing `]`).

### 2.1 Operator sets

- **Unary operators** (two-character words): `-a -b -c -d -e -f -g -h -k -p
  -r -s -t -u -w -x -z -n -G -L -N -O -R -S -o -v`.
  No other word is a unary operator. `-l`, `-q`, `--`, `-` are plain strings.
- **Binary operators**: `= == != < > -eq -ne -lt -le -gt -ge -nt -ot -ef`.
  `=~` and `===` are **not** binary operators in `test` (`[ x =~ x ]` is an
  error).
- **Connectives**: `!`, `-a` (and), `-o` (or), `(`, `)`. Note that `-a` and
  `-o` are also unary operators. What they mean depends on where they are
  (see below).

### 2.2 Dispatch on the argument count

The rules for N ≤ 4 are those of POSIX. Bash adds `-a` and `-o` as binary
operators in the three-argument form, and uses a general expression parser
(§2.3) for the cases POSIX leaves unspecified.

**N = 0**: false (status 1).

**N = 1**: true if the argument is not empty. Any word counts, including
`-n`, `-z`, `!`, `(`, `)`, `-a`, `=` and `--help`. Neither builtin has a
`--help` option.

**N = 2**: arguments `$1 $2`.

1. If `$1` is `!`: the negation of the one-argument test of `$2`.
2. Else, if `$1` is a unary operator: that unary test, with operand `$2`.
3. Else: error `` $1: unary operator expected ``, status 2.

**N = 3**: arguments `$1 $2 $3`. The rules are tried in this order:

1. If `$2` is a binary operator: that binary test of `$1` and `$3`, whatever
   `$1` and `$3` are (`[ ! = x ]` compares the strings `!` and `x`).
2. If `$2` is `-a`: true if `$1` and `$3` are both non-empty. If `$2` is `-o`:
   true if at least one of them is non-empty. `$1` and `$3` are plain strings
   here: `[ -a -a -a ]` is true.
3. If `$1` is `!`: the negation of the two-argument test of `$2 $3`. Errors
   are those of the two-argument test.
4. If `$1` is `(` and `$3` is `)`: the one-argument test of `$2`.
5. Else: error `` $2: binary operator expected ``, status 2. This is the only
   message. The general parser is not tried: `[ -n x y ]` reports
   `` x: binary operator expected ``.

**N = 4**: arguments `$1 $2 $3 $4`.

1. If `$1` is `!`: the negation of the three-argument test of `$2 $3 $4`.
2. Else, if `$1` is `(` and `$4` is `)`: the two-argument test of `$2 $3`.
3. Else: the general parser (§2.3) on all four arguments.

**N ≥ 5**: the general parser (§2.3).

| Input | Output | St |
|---|---|---|
| `` test `` |  | 1 |
| `` [ ] `` |  | 1 |
| `` [ "" ] `` |  | 1 |
| `` [ x ] `` |  | 0 |
| `` [ -n ] `` |  | 0 |
| `` [ -z ] `` |  | 0 |
| `` [ ! ] `` |  | 0 |
| `` [ "(" ] `` |  | 0 |
| `` [ ")" ] `` |  | 0 |
| `` [ -a ] `` |  | 0 |
| `` [ = ] `` |  | 0 |
| `` [ -- ] `` |  | 0 |
| `` [ --help ] `` |  | 0 |
| `` [ ! x ] `` |  | 1 |
| `` [ ! "" ] `` |  | 0 |
| `` [ -n "" ] `` |  | 1 |
| `` [ -z "" ] `` |  | 0 |
| `` [ ! ! ] `` |  | 1 |
| `` [ ! -n ] `` |  | 1 |
| `` [ -n -n ] `` |  | 0 |
| `` [ x y ] `` | `` [: x: unary operator expected `` | 2 |
| `` [ -q x ] `` | `` [: -q: unary operator expected `` | 2 |
| `` [ x -n ] `` | `` [: x: unary operator expected `` | 2 |
| `` [ "(" x ] `` | `` [: (: unary operator expected `` | 2 |
| `` [ = x ] `` | `` [: =: unary operator expected `` | 2 |
| `` [ "" "" ] `` | `` [: : unary operator expected `` | 2 |
| `` [ -eq 1 ] `` | `` [: -eq: unary operator expected `` | 2 |

Three arguments:

| Input | Output | St |
|---|---|---|
| `` [ x = x ] `` |  | 0 |
| `` [ x == x ] `` |  | 0 |
| `` [ x != x ] `` |  | 1 |
| `` [ ! = x ] `` |  | 1 |
| `` [ ! = ! ] `` |  | 0 |
| `` [ "(" = ")" ] `` |  | 1 |
| `` [ -n = -n ] `` |  | 0 |
| `` [ ! -eq 1 ] `` | `` [: !: integer expected `` | 2 |
| `` [ x -a y ] `` |  | 0 |
| `` [ x -a "" ] `` |  | 1 |
| `` [ "" -o x ] `` |  | 0 |
| `` [ -a -a -a ] `` |  | 0 |
| `` [ -o -o -o ] `` |  | 0 |
| `` [ ! -a x ] `` |  | 0 |
| `` [ "(" -a x ] `` |  | 0 |
| `` [ ! -n x ] `` |  | 1 |
| `` [ ! -z x ] `` |  | 0 |
| `` [ ! x y ] `` | `` [: x: unary operator expected `` | 2 |
| `` [ ! "(" ")" ] `` | `` [: (: unary operator expected `` | 2 |
| `` [ "(" x ")" ] `` |  | 0 |
| `` [ "(" "" ")" ] `` |  | 1 |
| `` [ "(" ! ")" ] `` |  | 0 |
| `` [ "(" "(" ")" ] `` |  | 0 |
| `` [ x y z ] `` | `` [: y: binary operator expected `` | 2 |
| `` [ "(" x y ] `` | `` [: x: binary operator expected `` | 2 |
| `` [ -n x y ] `` | `` [: x: binary operator expected `` | 2 |
| `` [ -z -n x ] `` | `` [: -n: binary operator expected `` | 2 |
| `` [ x =~ x ] `` | `` [: =~: binary operator expected `` | 2 |
| `` [ x === x ] `` | `` [: ===: binary operator expected `` | 2 |

Four arguments:

| Input | Output | St |
|---|---|---|
| `` [ ! x = x ] `` |  | 1 |
| `` [ ! x = y ] `` |  | 0 |
| `` [ ! ! x = x ] `` |  | 0 |
| `` [ ! "(" x ")" ] `` |  | 1 |
| `` [ ! x -a "" ] `` |  | 0 |
| `` [ ! -a -n x ] `` | `` [: -n: binary operator expected `` | 2 |
| `` [ ! = x y ] `` | `` [: x: binary operator expected `` | 2 |
| `` [ ! ! ! ! ] `` |  | 1 |
| `` [ "(" -n x ")" ] `` |  | 0 |
| `` [ "(" ! x ")" ] `` |  | 1 |
| `` [ "(" x y ")" ] `` | `` [: x: unary operator expected `` | 2 |
| `` [ "(" "(" x ")" ] `` | `` [: (: unary operator expected `` | 2 |
| `` [ "(" = = ")" ] `` | `` [: =: unary operator expected `` | 2 |
| `` [ -n x -a y ] `` |  | 0 |
| `` [ x -o -n "" ] `` |  | 0 |
| `` [ -a -a -a -a ] `` |  | 1 |
| `` [ x = x -a ] `` | `` [: argument expected `` | 2 |
| `` [ "(" x = x ] `` | `` [: `)' expected, found ] `` | 2 |
| `` [ x y z w ] `` | `` [: too many arguments `` | 2 |
| `` [ = = = = ] `` | `` [: too many arguments `` | 2 |
| `` [ "(" x ")" x ] `` | `` [: too many arguments `` | 2 |

### 2.3 The general expression parser (N = 4 fallback, N ≥ 5)

This is a recursive-descent parser over the argument list. It evaluates as it
parses. **There is no short-circuit**: every primary is evaluated, so an error
in the right operand of a `-o` whose left side is true is still reported
(`[ x -o x -eq y ]` → `` x: integer expected ``, status 2). The first error
ends the command with status 2.

Precedence, from loosest to tightest: `-o`, then `-a`, then `!` (prefix, binds
to the single following term), then terms. `-a` and `-o` are left
associative. Evaluation is the plain boolean value.

```
expr  := and ( "-o" and )*
and   := term ( "-a" term )*
term  := see below
```

`term`, at position *i*:

1. If there is no argument at *i*: error `argument expected`. Examples:
   `[ x = x -a ]`, `[ x = x -a ! ]`, `[ x = x -a "(" ]`, `[ ! ! ! ! ! ]`.
2. If `args[i]` is `!`: parse a `term` at *i+1* and negate it.
3. If `args[i]` is `(`:
   - **Bash quirk, one-word group.** If `args[i+2]` exists and is `)`, the
     group is three words `( W )`. Its value is **not** the test of `W`. It is
     the one-argument test of **the first argument of the whole command**
     (`args[0]`), which is true when `args[0]` is non-empty. `W` is not looked
     at. The term covers the three words. Because `args[0]` is the first
     operand, `[ "(" "" ")" -a x ]` is true (`args[0]` is `(`) and
     `[ "" -o "(" x ")" ]` is false (`args[0]` is empty). Examples are in
     the table below. azsh must reproduce this to match bash. It only shows
     in expressions of four or more words.
   - Else, if `args[i+3]` exists and is `)`: the value is the **two-argument
     test** (§2.2, N = 2) of `args[i+1] args[i+2]`, with its errors
     (`[ "(" x y ")" -a x ]` → `` x: unary operator expected ``). The term
     covers the four words.
   - Else: parse an `expr` from *i+1* (an empty rest gives `argument expected`).
     The next argument must then be `)`. If it is not, the error is
     `` `)' expected, found WORD ``, with WORD the argument found. When the
     arguments run out, the error is `` `)' expected `` for `test` and
     `` `)' expected, found ] `` for `[`.
   - The lookahead in the first two cases does not nest. `( ( x ) )` takes
     the four-word path with operands `( x`, so it fails with
     `` (: unary operator expected ``. `( ( x = x ) )` works.
4. If `args[i+1]` is a binary operator (§2.1, not `-a`/`-o`) **and**
   `args[i+2]` exists: the binary test of `args[i]` and `args[i+2]`. The term
   covers the three words. This is checked after `!` and `(`:
   `[ ! = x -a x ]` reads `!` then the word `=`, then fails on `x` (too many
   arguments).
5. If `args[i]` is a unary operator and `args[i+1]` exists: the unary test
   with operand `args[i+1]`, whatever that word is (`-n -a` tests the string
   `-a`). The term covers the two words.
6. Otherwise `args[i]` is a plain string, true when non-empty. This includes
   a unary operator that is the last argument (`[ x = x -a -n ]` is true),
   and `)`.

When `expr` returns at top level and arguments are left over, the error
depends on the first one left:

- if it starts with `-`: `` syntax error: `WORD' unexpected ``
  (`[ x -a x -eq ]`, `[ x -a x -foo ]`, `[ x -a x - ]`);
- otherwise: `too many arguments` (`[ x y z w ]`, `[ x -a x = ]`,
  `[ x -a x "(" ]`).

Errors raised while a primary is evaluated (such as `integer expected`) happen
when that primary is reached, so they come before the check for leftover
arguments: `[ x -a x -eq 1 2 ]` → `` x: integer expected ``.

| Input | Output | St |
|---|---|---|
| `` [ ! x -a "" -a x ] `` |  | 1 |
| `` [ ! "" -a "" -a x ] `` |  | 1 |
| `` [ x -o x -a "" ] `` |  | 0 |
| `` [ ! x = x -a x ] `` |  | 1 |
| `` [ x = x -a y = y ] `` |  | 0 |
| `` [ "(" x -o "" ")" -a "" ] `` |  | 1 |
| `` [ ! "(" x = y ")" ] `` |  | 0 |
| `` [ "(" "(" x = x ")" ")" ] `` |  | 0 |
| `` [ -n = -n -a x ] `` |  | 0 |
| `` [ ! = x -a x ] `` | `` [: too many arguments `` | 2 |
| `` [ "(" = x -a x ] `` | `` [: `)' expected, found x `` | 2 |
| `` [ x -a -n -a x ] `` | `` [: too many arguments `` | 2 |
| `` [ x -a ! -a x ] `` |  | 0 |
| `` [ x = x -a -n ] `` |  | 0 |
| `` [ x = x -a ! ] `` | `` [: argument expected `` | 2 |
| `` [ x = x -a "(" ] `` | `` [: argument expected `` | 2 |
| `` [ x -a x = ] `` | `` [: too many arguments `` | 2 |
| `` [ x -a x -eq ] `` | `` [: syntax error: `-eq' unexpected `` | 2 |
| `` [ x -a x -foo ] `` | `` [: syntax error: `-foo' unexpected `` | 2 |
| `` [ x -a x - ] `` | `` [: syntax error: `-' unexpected `` | 2 |
| `` [ x -a x "(" ] `` | `` [: too many arguments `` | 2 |
| `` [ x -a x == ] `` | `` [: too many arguments `` | 2 |
| `` [ ! ! ! ! ! ] `` | `` [: argument expected `` | 2 |
| `` [ x -a "(" x ] `` | `` [: `)' expected, found ] `` | 2 |
| `` test x -a "(" x `` | `` test: `)' expected `` | 2 |
| `` test "(" x = x y `` | `` test: `)' expected, found y `` | 2 |
| `` [ "(" x y ")" -a x ] `` | `` [: x: unary operator expected `` | 2 |
| `` [ x -a "(" -z x ")" ] `` |  | 1 |
| `` [ "(" "(" x ")" ")" ] `` | `` [: (: unary operator expected `` | 2 |
| `` [ "(" x ")" ")" ")" ] `` | `` [: too many arguments `` | 2 |
| `` [ "" -a x -eq y ] `` | `` [: x: integer expected `` | 2 |
| `` [ x -o x -eq y ] `` | `` [: x: integer expected `` | 2 |

The one-word group quirk:

| Input | Output | St |
|---|---|---|
| `` [ "(" "" ")" -a x ] `` |  | 0 |
| `` [ x -a "(" "" ")" ] `` |  | 0 |
| `` [ "" -o "(" x ")" ] `` |  | 1 |
| `` [ "" -o "(" "" ")" ] `` |  | 1 |
| `` [ y -a "" -o "(" "" ")" ] `` |  | 0 |
| `` [ ! "(" "" ")" -a x ] `` |  | 1 |
| `` [ "(" "" ")" -o "" ] `` |  | 0 |
| `` test "" -o "(" x ")" `` |  | 1 |

---

## 3. `test` and `[`: the operators

### 3.1 String tests

| Operator | True when |
|---|---|
| `-n S` | S is not empty |
| `-z S` | S is empty |
| `S` (alone) | S is not empty |
| `A = B`, `A == B` | the byte strings are equal (no pattern matching) |
| `A != B` | the byte strings differ |
| `A < B`, `A > B` | A sorts before / after B (see below) |

`<` and `>` compare the strings **byte by byte as unsigned values** (like
`memcmp` with the shorter string sorting first when it is a prefix). The
locale does not matter, with one exception: when the shell is in POSIX mode
(`set -o posix`), they use the locale's collation order. In the C and
C.UTF-8 locales this is again byte order. Under `en_US.UTF-8`, for example,
`[ a "<" B ]` is false normally but true in POSIX mode. `nocasematch` has no
effect on `test`.

| Input | Output | St |
|---|---|---|
| `` [ abc = abc ] `` |  | 0 |
| `` [ abc = "a*" ] `` |  | 1 |
| `` [ abc == a* ] `` |  | 1 |
| `` [ a != b ] `` |  | 0 |
| `` [ a "<" b ] `` |  | 0 |
| `` [ b "<" a ] `` |  | 1 |
| `` [ a ">" B ] `` |  | 0 |
| `` [ B "<" a ] `` |  | 0 |
| `` [ ab "<" abc ] `` |  | 0 |
| `` [ "" "<" a ] `` |  | 0 |
| `` [ a "<" a ] `` |  | 1 |
| `` [ "$(printf '\xff')" ">" a ] `` |  | 0 |

### 3.2 Integer comparisons

`-eq -ne -lt -le -gt -ge` compare two signed 64-bit integers. Each operand
must be a decimal integer in this form:

- optional leading whitespace (space, tab, newline, vertical tab, form feed,
  carriage return);
- an optional single sign, `+` or `-`, right before the digits;
- one or more ASCII digits `0`–`9`, always in base 10 (`010` is ten);
- optional trailing whitespace (same set).

Anything else is an error, `` WORD: integer expected `` with status 2, where
WORD is the operand exactly as given. This includes the empty string, blanks
only, a lone sign, two signs, a sign followed by a blank, `0x10`, `1.0`,
`1e3` and `2#10`. A value outside the range −2⁶³ … 2⁶³−1 is also an error;
it does not wrap. The left operand is checked first.

| Input | Output | St |
|---|---|---|
| `` [ 1 -eq 1 ] `` |  | 0 |
| `` [ 1 -ne 1 ] `` |  | 1 |
| `` [ 1 -lt 2 ] `` |  | 0 |
| `` [ 2 -le 2 ] `` |  | 0 |
| `` [ 3 -gt 2 ] `` |  | 0 |
| `` [ 2 -ge 3 ] `` |  | 1 |
| `` [ " 1" -eq 1 ] `` |  | 0 |
| `` [ "1 " -eq 1 ] `` |  | 0 |
| `` [ "$(printf '\t1\n')" -eq 1 ] `` |  | 0 |
| `` [ "+1" -eq 1 ] `` |  | 0 |
| `` [ -0 -eq 0 ] `` |  | 0 |
| `` [ 010 -eq 10 ] `` |  | 0 |
| `` [ 00000000000000000000000000001 -eq 1 ] `` |  | 0 |
| `` [ 9223372036854775807 -gt 0 ] `` |  | 0 |
| `` [ -9223372036854775808 -lt 0 ] `` |  | 0 |
| `` [ 9223372036854775808 -gt 0 ] `` | `` [: 9223372036854775808: integer expected `` | 2 |
| `` [ -9223372036854775809 -lt 0 ] `` | `` [: -9223372036854775809: integer expected `` | 2 |
| `` [ "" -eq 0 ] `` | `` [: : integer expected `` | 2 |
| `` [ " " -eq 0 ] `` | `` [:  : integer expected `` | 2 |
| `` [ - -eq 0 ] `` | `` [: -: integer expected `` | 2 |
| `` [ "- 1" -eq -1 ] `` | `` [: - 1: integer expected `` | 2 |
| `` [ +-1 -eq -1 ] `` | `` [: +-1: integer expected `` | 2 |
| `` [ --1 -eq 1 ] `` | `` [: --1: integer expected `` | 2 |
| `` [ 0x10 -eq 16 ] `` | `` [: 0x10: integer expected `` | 2 |
| `` [ 1.0 -eq 1 ] `` | `` [: 1.0: integer expected `` | 2 |
| `` [ 1e3 -eq 1000 ] `` | `` [: 1e3: integer expected `` | 2 |
| `` [ 2#10 -eq 2 ] `` | `` [: 2#10: integer expected `` | 2 |
| `` [ "1 2" -eq 1 ] `` | `` [: 1 2: integer expected `` | 2 |
| `` [ x -eq y ] `` | `` [: x: integer expected `` | 2 |
| `` [ 1 -eq y ] `` | `` [: y: integer expected `` | 2 |

### 3.3 File tests

The operand is a path, used as is: no tilde expansion, and an empty path
names no file. Except for `-h`/`-L`, symbolic links are followed (stat, not
lstat). A path that cannot be examined (missing, permission denied, `ENOTDIR`,
...) makes every file test false, with no message.

| Op | True when the file exists and ... |
|---|---|
| `-a`, `-e` | (exists) |
| `-f` | is a regular file |
| `-d` | is a directory |
| `-b` | is a block device |
| `-c` | is a character device |
| `-p` | is a FIFO (named pipe) |
| `-S` | is a socket |
| `-h`, `-L` | is a symbolic link (not followed; a dangling link counts) |
| `-s` | has a size greater than zero |
| `-g` | has its set-group-ID bit set |
| `-u` | has its set-user-ID bit set |
| `-k` | has its sticky bit set |
| `-r` | is readable by the shell, checked with its effective IDs |
| `-w` | is writable by the shell (effective IDs) |
| `-x` | is executable (searchable, for a directory) by the shell (effective IDs) |
| `-O` | is owned by the effective user ID |
| `-G` | has the effective group ID as its group (supplementary groups do **not** count) |
| `-N` | was modified since it was last read: modification time strictly later than access time, with sub-second precision |

`-r`, `-w` and `-x` give what the kernel's access check gives for the
effective IDs (`faccessat` with `AT_EACCESS`). The result depends on who runs
the shell. For root, `-r` and `-w` are true for any existing file, even one
with mode 000, and `-x` is true only when at least one execute bit is set, or
for a directory. A read-only mount makes `-w` false.

Here are results from bash as a normal user (uid 1000) on these files: `empty`
(regular, size 0), `full` (regular, size 3), `dir` (empty directory), `lnk`
(link to `full`), `dangling` (link to nothing), `dlnk` (link to `dir`),
`fifo`, `suid` (u+s), `sgid` (g+s), `sticky` (file, +t), `stdir` (directory,
+t), `nor` (mode 000), `exe` (mode 755), `sock` (a Unix socket),
`/dev/null`, `""` (empty path), `nonexist`. 0 means true.

| op | empty | full | dir | lnk | dangling | dlnk | fifo | suid | sgid | sticky | stdir | nor | exe | sock | /dev/null | "" | nonexist |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| -a | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 |
| -b | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 |
| -c | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 0 | 1 | 1 |
| -d | 1 | 1 | 0 | 1 | 1 | 0 | 1 | 1 | 1 | 1 | 0 | 1 | 1 | 1 | 1 | 1 | 1 |
| -e | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 |
| -f | 0 | 0 | 1 | 0 | 1 | 1 | 1 | 0 | 0 | 0 | 1 | 0 | 0 | 1 | 1 | 1 | 1 |
| -g | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 0 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 |
| -h | 1 | 1 | 1 | 0 | 0 | 0 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 |
| -k | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 0 | 0 | 1 | 1 | 1 | 1 | 1 | 1 |
| -p | 1 | 1 | 1 | 1 | 1 | 1 | 0 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 |
| -r | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 1 | 1 |
| -s | 1 | 0 | 1 | 0 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 |
| -u | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 0 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 |
| -w | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 1 | 1 |
| -x | 1 | 1 | 0 | 1 | 1 | 0 | 1 | 1 | 1 | 1 | 0 | 1 | 0 | 0 | 1 | 1 | 1 |
| -G | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 1 |
| -L | 1 | 1 | 1 | 0 | 0 | 0 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 |
| -O | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 1 |
| -S | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 0 | 1 | 1 | 1 |
| -N | 1 | 0 | 1 | 0 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 |
id: 1000

(`-s dir` depends on the filesystem: an empty directory has size 0 on btrfs
but not on ext4. As root, checked in a user namespace: a file of mode 000 is
readable and writable but not executable; files of mode 100, 010 or 001 are
executable; a directory of mode 000 is searchable (`-x` true).)

### 3.4 Binary file tests

| Op | True when |
|---|---|
| `A -ef B` | both exist and are the same file (same device and inode, after following links) |
| `A -nt B` | A exists and is newer than B (modification time, with sub-second precision), **or** A exists and B does not |
| `A -ot B` | A is older than B, **or** B exists and A does not |

When neither file exists, all three are false. A file is neither newer nor
older than itself.

Bash results (`old` is dated 2020-01-01, `new` 2021-01-01, `oldhard` is a hard
link to `old`, `oldsym` a symbolic link to `old`, `half` is dated
2020-01-01 00:00:00.5):

| Input | St |
|---|---|
| `test old -ef oldhard` | 0 |
| `test old -ef oldsym` | 0 |
| `test old -ef new` | 1 |
| `test old -ef old` | 0 |
| `test old -ef nonexist` | 1 |
| `test nonexist -ef nonexist` | 1 |
| `test dangling -ef dangling` | 1 |
| `test new -nt old` | 0 |
| `test old -nt new` | 1 |
| `test old -nt old` | 1 |
| `test old -nt nonexist` | 0 |
| `test nonexist -nt old` | 1 |
| `test nonexist -nt nonexist` | 1 |
| `test new -ot old` | 1 |
| `test old -ot new` | 0 |
| `test old -ot nonexist` | 1 |
| `test nonexist -ot old` | 0 |
| `test nonexist -ot nonexist` | 1 |
| `test new -nt oldsym` | 0 |
| `test half -nt old` | 0 |

`-N` examples: atime 2020 / mtime 2021 → 0; atime 2021 / mtime 2020 → 1;
both equal → 1; atime `…:00.0` / mtime `…:00.5` → 0; a symbolic link to a
file with mtime later than atime → 0 (the link is followed).

### 3.5 `/dev/fd/N`, `/dev/stdin`, `/dev/stdout`, `/dev/stderr`

Bash 5.3 on Linux does **not** treat these names specially in `test` or
`[[ ]]`. They are passed to the operating system like any other path, so
they work only through the system's `/dev/fd` → `/proc/self/fd` links. The
builtin runs in the shell process, so `/dev/fd/N` refers to the shell's own
descriptor N. In a sandbox where `/dev` is an empty tmpfs, all of the tests
below give 1.

| Input (normal `/dev`, stdin from `/dev/null`) | St |
|---|---|
| `test -e /dev/fd/0` | 0 |
| `test -e /dev/fd/7` (7 closed) | 1 |
| `exec 7</dev/null; test -e /dev/fd/7` | 0 |
| `exec 7</dev/null; test -c /dev/fd/7` | 0 |
| `test -e /dev/stdin`, `-e /dev/stdout`, `-e /dev/stderr` | 0 |
| `test -e /dev/fd/01` | 1 (procfs has no entry `01`) |
| `test -e "/dev/fd/1 "` | 1 |
| `test -p /dev/fd/0` (stdin is `/dev/null`) | 1 |
| `exec 8<.; test -d /dev/fd/8` | 0 |
| `test /dev/fd/0 -ef /dev/stdin` | 0 |
| `test -h /dev/stdin` | 0 (it is a symbolic link) |
| `test -t /dev/fd/0` | 2, `` /dev/fd/0: integer expected `` |

The implementation needs nothing special here: just call stat/lstat/access
on the path.

### 3.6 `-t FD`

True if file descriptor FD is open and refers to a terminal. FD must be an
integer in the form of §3.2 (blanks and a sign are allowed). Otherwise the
error is `` FD: integer expected ``, status 2. Negative numbers, and numbers
above the range of a C `int` (such as 4294967297), are simply false. Note that
`[ -t ]` (one argument) is the string test and is true.

### 3.7 `-o OPTNAME`

True if OPTNAME is the exact long name of a `set -o` option that is currently
on. Unknown names, abbreviations, other letter cases and the empty string give
false with no message. `shopt` options are not `set -o` options:
`shopt -s extglob; [ -o extglob ]` is false. The names in bash 5.3 are
`allexport braceexpand emacs errexit errtrace functrace hashall histexpand
history ignoreeof interactive-comments keyword monitor noclobber noexec noglob
nolog notify nounset onecmd physical pipefail posix privileged verbose vi
xtrace`.

### 3.8 `-v NAME` and `-R NAME`

`-v NAME` is true if the shell variable NAME is **set**, that is, it has a
value. The rules:

- A plain name is set if it has a value, even an empty one. `declare x` and
  `local v` without a value are not set. `export E` alone is not set.
- For an indexed array, the name alone means element 0. For an associative
  array, it means the key `0`.
- `NAME[SUB]`: for an indexed array (or a scalar, which acts as an array of
  one element at index 0), SUB is an **arithmetic expression** (with
  `$(...)`, `` `...` ``, `$var` and side effects like `i++`). The test is
  whether that element is set. A negative index counts from the end. `@` and
  `*` mean "the array has at least one element". For an associative array,
  SUB is expanded like a key (`$k` is substituted) and checked as a key.
  `@` and `*` are then ordinary keys.
- A negative index before the start of the array prints
  `` NAME: bad array subscript `` and is false (status 1). The command goes
  on. A scalar has no negative indexes: `x=1; [ -v "x[-1]" ]` prints the
  message too, and so does any negative index of an unset variable or an
  empty array.
- In `test` and `[`, SUB is expanded as a word first: quotes are removed
  (`[ -v 'h["k"]' ]` and `[ -v "h['k']" ]` test the key `k`), and `$x` and
  `$(...)` are substituted. In `[[ ]]` the operand has already been
  expanded, and SUB is not expanded again: `[[ -v "a[\$i]" ]]` evaluates
  the text `$i` and fails with an arithmetic syntax error.
- An arithmetic error in SUB (`1/0`, `x+`) is fatal like an error in
  `$(( ))`. The message is `` 1/0: division by 0 (error token is "0") ``, and
  a non-interactive shell exits with status 1, even inside `if` or `||`.
- Positional parameters: `-v 1`, `-v 10`, `-v 01` are true when that
  parameter exists. Any integer of the form of §3.2 counts: `-v " 1"`,
  `-v "1 "` and `-v +1` test `$1`, `-v -0` is `-v 0`, and a negative number
  is false. `-v 0` is true. Special parameters `@ * # ? - $ !` are
  always false. `_` is true once set.
- A name that is not valid (`""`, `1x`, `a b`, `a[0`, `a[]`, and `a[0]]`,
  whose brackets do not pair up) is false, with no message.
- With a nameref, `-v r` tests the variable it points to.
- `set -u` does not make `-v` fail.

`-R NAME` is true if NAME is a nameref variable that has a value (a target
name). `declare -n r` with no value is false, and so is a subscripted name.

| Input | Output | St |
|---|---|---|
| `` set -e; [ -o errexit ] `` |  | 0 |
| `` [ -o errexit ] `` |  | 1 |
| `` [ -o hashall ] `` |  | 0 |
| `` [ -o nosuch ] `` |  | 1 |
| `` [ -o "" ] `` |  | 1 |
| `` [ -o Errexit ] `` |  | 1 |
| `` shopt -s extglob; [ -o extglob ] `` |  | 1 |
| `` set -e; [ x -a -o errexit ] `` |  | 0 |
| `` [ -t 0 ] `` |  | 1 |
| `` [ -t " 1" ] `` |  | 1 |
| `` [ -t +1 ] `` |  | 1 |
| `` [ -t -1 ] `` |  | 1 |
| `` [ -t 4294967297 ] `` |  | 1 |
| `` [ -t "" ] `` | `` [: : integer expected `` | 2 |
| `` [ -t x ] `` | `` [: x: integer expected `` | 2 |
| `` [ -t 0x1 ] `` | `` [: 0x1: integer expected `` | 2 |
| `` [ -t /dev/fd/0 ] `` | `` [: /dev/fd/0: integer expected `` | 2 |
| `` [ -t ] `` |  | 0 |
| `` x=1; [ -v x ] `` |  | 0 |
| `` x=; [ -v x ] `` |  | 0 |
| `` declare x; [ -v x ] `` |  | 1 |
| `` [ -v nosuch ] `` |  | 1 |
| `` a=(1 2); [ -v a ] `` |  | 0 |
| `` a=([1]=2); [ -v a ] `` |  | 1 |
| `` a=([1]=2); [ -v "a[1]" ] `` |  | 0 |
| `` a=([1]=2); [ -v "a[0]" ] `` |  | 1 |
| `` a=(x); [ -v "a[-1]" ] `` |  | 0 |
| `` a=(x); i=0; [ -v "a[i]" ] `` |  | 0 |
| `` a=(x); [ -v "a[1-1]" ] `` |  | 0 |
| `` a=(x); [ -v "a[ 0 ]" ] `` |  | 0 |
| `` a=(x); [ -v "a[@]" ] `` |  | 0 |
| `` a=(); [ -v "a[@]" ] `` |  | 1 |
| `` a=([3]=x); [ -v "a[*]" ] `` |  | 0 |
| `` a=(x); [ -v "a[i++]" ]; echo $? i=$i `` | `` 0 i=1 `` | 0 |
| `` a=(x); [ -v "a[\$(echo hi >&2; echo 0)]" ] `` | `` hi `` | 0 |
| `` x=1; [ -v "x[0]" ] `` |  | 0 |
| `` x=1; [ -v "x[1]" ] `` |  | 1 |
| `` declare -A h=([k]=v); [ -v "h[k]" ] `` |  | 0 |
| `` declare -A h=([k]=v); [ -v "h[z]" ] `` |  | 1 |
| `` declare -A h=([k]=v); [ -v h ] `` |  | 1 |
| `` declare -A h=([0]=v); [ -v h ] `` |  | 0 |
| `` declare -A h=([k]=v); [ -v "h[@]" ] `` |  | 1 |
| `` declare -A h=([@]=v); [ -v "h[@]" ] `` |  | 0 |
| `` declare -A h=([k]=v); k=k; [ -v "h[\$k]" ] `` |  | 0 |
| `` set -- a; [ -v 1 ] `` |  | 0 |
| `` set -- a; [ -v 2 ] `` |  | 1 |
| `` set -- a; [ -v 01 ] `` |  | 0 |
| `` [ -v 0 ] `` |  | 0 |
| `` set -- a; [ -v @ ] `` |  | 1 |
| `` [ -v "#" ] `` |  | 1 |
| `` [ -v "" ] `` |  | 1 |
| `` [ -v "1x" ] `` |  | 1 |
| `` [ -v "a b" ] `` |  | 1 |
| `` a=(x); [ -v "a[0" ] `` |  | 1 |
| `` a=(x); [ -v "a[]" ] `` |  | 1 |
| `` declare -n r=x; x=1; [ -v r ] `` |  | 0 |
| `` declare -n r=x; [ -v r ] `` |  | 1 |
| `` f() { local v; [ -v v ]; }; f `` |  | 1 |
| `` a=(x); [ -v "a[-2]" ]; echo after $? `` | `` a: bad array subscript ⏎ after 1 `` | 0 |
| `` a=(x); [ -v "a[1/0]" ]; echo after $? `` | `` 1/0: division by 0 (error token is "0") `` | 1 |
| `` declare -n r=x; [ -R r ] `` |  | 0 |
| `` declare -n r; [ -R r ] `` |  | 1 |
| `` x=1; [ -R x ] `` |  | 1 |
| `` [ -R nosuch ] `` |  | 1 |
| `` declare -n r=x; [ -R "r[0]" ] `` |  | 1 |

---

## 4. `test` and `[`: errors

Every error message is printed to stderr with the usual shell prefix, then
the command name and a colon: `test: ` or `[: `. The status is then 2. For a
script `s.sh`, line 3: `s.sh: line 3: [: x: unary operator expected`.

| Message (after `test: ` / `[: `) | When |
|---|---|
| `` missing `]' `` | `[` whose last argument is not `]` (`[`, `[ x`, `[ ] x`). Printed by `[` itself; `[ x ] ]` is the test of `x ]`. |
| `` WORD: unary operator expected `` | N = 2 and `$1` is not `!` or a unary operator; also from the inner two-argument tests of §2.2 and §2.3 |
| `` WORD: binary operator expected `` | N = 3, none of the rules applies (WORD is `$2`) |
| `` WORD: integer expected `` | a bad operand of `-eq` … `-ge` or `-t` |
| `argument expected` | the general parser needs a term and there is none |
| `` `)' expected `` | (`test`) a `(` group runs to the end of the arguments |
| `` `)' expected, found WORD `` | a `(` group is followed by WORD instead of `)`. For `[`, running out of arguments gives `found ]` |
| `` syntax error: `WORD' unexpected `` | a leftover argument starting with `-` |
| `too many arguments` | any other leftover argument |

There is no other diagnostic. A missing file, an unknown `-o` option or an
invalid `-v` name are just false.

---

## 5. `[[ ]]`

### 5.1 What `cond` receives

The parser (`parse_cond` in `src/parser.rs`) has already checked the
expression. It gives a flat list of `CondToken`s in source order:

- `Not` for `!`, `Open`/`Close` for `(` `)`, `And` for `&&`, `Or` for `||`;
- `Word(w)` for each operand and operator word, not yet expanded.

The parser only accepts these primaries, so `cond` can rely on their shape:

- **unary**: `Word(op) Word(arg)`, where `op` is an unquoted literal unary
  operator: `-a -b -c -d -e -f -g -h -k -n -o -p -r -s -t -u -v -w -x -z
  -G -L -N -O -R -S` (the parser's `is_cond_unop`);
- **binary**: `Word(lhs) Word(op) Word(rhs)`, where `op` is an unquoted literal
  `= == != =~ < > -eq -ne -lt -le -gt -ge -nt -ot -ef` (`is_cond_binop`);
- **single word**: `Word(w)` alone, followed by `And`, `Or`, `Close` or the
  end. It means `-n w`.

To tell them apart, look at the token after a `Word`. If the first word is an
unquoted unary operator and another `Word` follows, the primary is unary. If
another `Word` follows otherwise, it is binary (three words). If not, it is a
single word. A quoted operator is an ordinary operand: `[[ "-n" ]]` is the
single word `-n`, and `[[ "-f" = "-f" ]]` compares two strings. Grammar and
precedence: `||` is loosest, then `&&`, then prefix `!`, then `( )` and
primaries. `&&` and `||` are left associative.

### 5.2 Expansion of the operands

Each operand word is expanded when it is evaluated, in order from left to
right, and only if its primary is reached (see short-circuiting in §5.7).
The expansions are tilde expansion, parameter and variable expansion, command
substitution, process substitution, arithmetic expansion, and quote
removal. There is **no word splitting, no pathname expansion and no brace
expansion**. Each operand stays exactly one string.

- `"$@"`, `$@`, `$*` and `${a[@]}` join the elements with a single space
  (`$*` uses the first character of IFS as usual). `IFS=-; set -- a b` gives
  `a-b` for `$*` and `a b` for `$@`.
- A tilde at the start of a word expands. It also expands after an `=` in the
  word (`x=~` → `x=/home`), but not after `:`. A quoted `~` stays literal.
- An expansion error behaves as in any other command. `set -u` with an
  unset variable, `${x?msg}` and a bad substitution (`${x!}`) print the
  error and make a non-interactive shell exit. The status is 1 in a script.
  Under `bash -c` the first two give 127, as the tables below show; this is
  the shell's general rule, not something specific to `[[`.

| Input | Output | St |
|---|---|---|
| `` x="a b"; [[ $x = "a b" ]] `` |  | 0 |
| `` x="*"; [[ $x = "*" ]] `` |  | 0 |
| `` x=""; [[ -n $x ]] `` |  | 1 |
| `` x=""; [[ $x ]] `` |  | 1 |
| `` set -- a b; [[ $@ == "a b" ]] `` |  | 0 |
| `` IFS=-; set -- a b; [[ $* == a-b ]] `` |  | 0 |
| `` a=(1 2); [[ ${a[@]} == "1 2" ]] `` |  | 0 |
| `` [[ {a,b} == "{a,b}" ]] `` |  | 0 |
| `` : > f1; [[ f* == "f*" ]] `` |  | 0 |
| `` HOME=/h; [[ ~ == /h ]] `` |  | 0 |
| `` HOME=/h; [[ x=~ == x=/h ]] `` |  | 0 |
| `` HOME=/h; [[ x:~ == x:/h ]] `` |  | 1 |
| `` HOME=/h; [[ /h == ~ ]] `` |  | 0 |
| `` HOME=/h; [[ "~" == ~ ]] `` |  | 1 |
| `` [[ $(echo a b) == "a b" ]] `` |  | 0 |
| `` [[ <(:) == /dev/fd/* ]] `` |  | 0 |
| `` [[ "" \|\| $(echo side >&2) ]] `` | `` side `` | 1 |
| `` [[ x \|\| $(echo side >&2) ]] `` |  | 0 |
| `` [[ "" && $(echo side >&2) ]] `` |  | 1 |
| `` set -u; [[ -n $nosuch ]]; echo after `` | `` nosuch: unbound variable `` | 127 |
| `` [[ ${x?oops} ]]; echo after `` | `` x: oops `` | 127 |
| `` [[ a == ${x!} ]]; echo after `` | `` ${x!}: bad substitution `` | 1 |

### 5.3 Pattern matching: `==`, `=`, `!=`

The right operand of `=`, `==` and `!=` is a **pattern** (as in `case`). The
left operand is a plain string. `=` and `==` are the same. `!=` is the
negation.

- Unquoted parts of the right operand are pattern syntax: `*`, `?`,
  `[...]` (with `!` or `^` for negation, `[:class:]`), and backslash escapes.
  Quoted parts (`'...'`, `"..."`, `$'...'`, and a backslash-escaped
  character) match literally, even inside a bracket expression
  (`[[ - == [a"-"c] ]]` is true and `b` does not match it).
- The result of an unquoted expansion (`$p`) is pattern syntax. The result
  of a quoted one (`"$p"`) is literal. A backslash that came from an unquoted
  expansion escapes the next character (`p='a\*'`: `a*` matches, `ab` does
  not).
- `*` and `?` match `/` and a leading `.` (unlike pathname expansion).
- **Extended patterns** (`?(...)`, `*(...)`, `+(...)`, `@(...)`, `!(...)`)
  are always recognized on the right of `==`/`!=`, **even when
  `shopt extglob` is off**, and even when they come from a variable.
- **`nocasematch`**: when set, the match ignores case. It affects `==`, `=`,
  `!=` and `=~`, but not `<`, `>` or `test`. `nocaseglob` has no effect.
- An invalid bracket expression (`[[ a == [ ]]`) is matched literally: `[`
  matches only the string `[`.

| Input | Output | St |
|---|---|---|
| `` [[ abc == a* ]] `` |  | 0 |
| `` [[ abc = a?c ]] `` |  | 0 |
| `` [[ abc != a* ]] `` |  | 1 |
| `` [[ abc == "a*" ]] `` |  | 1 |
| `` [[ "a*" == "a*" ]] `` |  | 0 |
| `` [[ abc == a\* ]] `` |  | 1 |
| `` [[ "a*" == a\* ]] `` |  | 0 |
| `` [[ a* == abc ]] `` |  | 1 |
| `` p="a*"; [[ abc == $p ]] `` |  | 0 |
| `` p="a*"; [[ abc == "$p" ]] `` |  | 1 |
| `` p="a\\*"; [[ "a*" == $p ]] `` |  | 0 |
| `` p="a\\*"; [[ ab == $p ]] `` |  | 1 |
| `` [[ a/b == a*b ]] `` |  | 0 |
| `` [[ .x == * ]] `` |  | 0 |
| `` [[ "" == * ]] `` |  | 0 |
| `` [[ a == [[:alpha:]] ]] `` |  | 0 |
| `` [[ a == [!b] ]] `` |  | 0 |
| `` [[ a == [^b] ]] `` |  | 0 |
| `` [[ "]" == []] ]] `` |  | 0 |
| `` [[ a == [ ]] `` |  | 1 |
| `` [[ "[" == [ ]] `` |  | 0 |
| `` [[ b == [a"-"c] ]] `` |  | 1 |
| `` [[ - == [a"-"c] ]] `` |  | 0 |
| `` [[ b == ["!"a] ]] `` |  | 1 |
| `` shopt -u extglob; [[ abc == @(abc\|x) ]] `` |  | 0 |
| `` shopt -u extglob; [[ abc == !(x) ]] `` |  | 0 |
| `` shopt -u extglob; p="+(a\|b\|c)"; [[ abc == $p ]] `` |  | 0 |
| `` shopt -s nocasematch; [[ ABC == abc ]] `` |  | 0 |
| `` shopt -s nocasematch; [[ ABC == "abc" ]] `` |  | 0 |
| `` shopt -s nocasematch; [[ ABC != a* ]] `` |  | 1 |
| `` shopt -s nocasematch; [[ abc < ABC ]] `` |  | 1 |
| `` shopt -s nocasematch; [ ABC = abc ] `` |  | 1 |
| `` shopt -s nocaseglob; [[ A == a ]] `` |  | 1 |

### 5.4 Regular expressions: `=~`

The right operand is a **POSIX extended regular expression**. The left operand
is the string. The result is true if the regex matches some substring. Use
`^`/`$` to anchor.

Building the regex from the operand word:

- Unquoted text, and the results of unquoted expansions, are regex syntax.
- Quoted text (`'...'`, `"..."`, `$'...'`, the result of `"$var"`) matches
  literally. A backslash-escaped character (`\.`, `\1`, `\<`) is also a
  literal character, so `\1` is not a back-reference: it matches a `1`.
  To get regex escapes, put them in a variable and use it unquoted
  (`r='(abc)\1'; [[ $s =~ $r ]]`).
- The literal effect is applied by putting a backslash before each quoted
  character that is special in an ERE. That set is `` * ? [ \ ^ ( ) | + . { $ ``.
  Other quoted characters are copied unchanged. **Inside a bracket
  expression** opened by an unquoted `[`, quoted characters are copied
  unchanged, so they keep their bracket meaning: `[a"-"c]` is still a range,
  `["^"a]` is a negated set, and `["."]` matches only `.`.
- An empty regex matches everything (`BASH_REMATCH=("")`).
- The match is done in the current locale, character by character: in
  C.UTF-8, `.` matches `é`. `.` matches a newline. `^` and `$` only match at
  the very start and end of the string.
- With `nocasematch` the match ignores case.
- `shopt -s compat31` (or `BASH_COMPAT=31`) makes quoted parts regex syntax
  again.

The regex engine is glibc's `regcomp`/`regexec` (`REG_EXTENDED`). Besides
POSIX ERE it accepts the GNU extensions. azsh's engine has to support those
an implementer is likely to meet:

- back-references `\1`…`\9` in an ERE;
- `\<`, `\>`, `\b`, `\B` (word boundaries), `\w`, `\W`, `\s`, `\S`,
  `` \` `` and `\'`;
- `a{,n}` (0 to n);
- `[[=a=]]` equivalence classes (in C.UTF-8 they match just the character);
- an unmatched `)` is a literal `)`; `a**` is accepted; `()` is an empty
  group.
- `\d` is **not** a digit class: it matches `d`.

Matching follows POSIX leftmost-longest for the whole match. For
sub-expressions, glibc's choices are those shown in the table
(`(a|ab)(b?)` on `ab` gives `a` and `b`, and `(y|yz)?z` on `xyz` gives `yz`
and `y`).

**`BASH_REMATCH`**:

- On a match, it is set to an indexed array. Element 0 is the whole match.
  Element *n* is the text of group *n*, and a group that did not take part
  is set to the empty string, not left unset. The array has one element per
  group, plus one.
- On no match it is emptied: `declare -p` shows `declare -a BASH_REMATCH=()`.
  Before the first `=~`, it does not exist.
- On an invalid regex it is not changed.
- The assignment honours a local `BASH_REMATCH` of the calling function
  (dynamic scope). If `BASH_REMATCH` is read-only, the shell prints
  `` BASH_REMATCH: readonly variable `` and the test result is unchanged
  (0 for a match).

**Errors**: if the regex does not compile, the shell prints
`` [[: invalid regular expression `RE': MESSAGE `` and the primary's status
is **2** (see §5.7 for how this combines). RE is the regex as passed to the
engine, with the escapes added for quoted parts. MESSAGE is glibc's text.
These were observed:

| Regex | MESSAGE |
|---|---|
| `(` | `Unmatched ( or \(` |
| `[`, `a[`, `[^` (the expression ends right after them) | `Invalid regular expression` |
| `[a`, `[[:alpha:` | `Unmatched [, [^, [:, [., or [=` |
| `a{1`, `a{` | `Unmatched \{` |
| `*`, `^*`, `{`, `+a`, `a\|*`, `(*)` | `Invalid preceding regular expression` |
| `[[:foo:]]` | `Invalid character class name` |
| `\` | `Trailing backslash` |
| `a{2,1}`, `a{1,x}` | `Invalid content of \{\}` |
| `[b-a]` | `Invalid range end` |
| `(a)\2` | `Invalid back reference` |
| `[[.foo.]]` | `Invalid collation character` |
| `a{99999}` | `Regular expression too big` |

The other glibc messages, should another case produce one, are:
`Premature end of regular expression`, `Unmatched ) or \)` and
`Memory exhausted`. `\{1\}` in an ERE is a literal `{1}`, not an interval.

| Input | Output | St |
|---|---|---|
| `` [[ abc =~ b ]]; echo $? "${BASH_REMATCH[@]}" `` | `` 0 b `` | 0 |
| `` [[ abc =~ ^a(b)(c)$ ]]; declare -p BASH_REMATCH `` | `` declare -a BASH_REMATCH=([0]="abc" [1]="b" [2]="c") `` | 0 |
| `` [[ ab =~ (a)\|(x) ]]; declare -p BASH_REMATCH `` | `` declare -a BASH_REMATCH=([0]="a" [1]="a" [2]="") `` | 0 |
| `` [[ x =~ "" ]]; declare -p BASH_REMATCH `` | `` declare -a BASH_REMATCH=([0]="") `` | 0 |
| `` BASH_REMATCH=(old); [[ abc =~ x ]]; echo $? ${#BASH_REMATCH[@]} `` | `` 1 0 `` | 0 |
| `` [[ ab =~ (a\|ab)(b?) ]]; declare -p BASH_REMATCH `` | `` declare -a BASH_REMATCH=([0]="ab" [1]="a" [2]="b") `` | 0 |
| `` [[ xyz =~ (y\|yz)?z ]]; declare -p BASH_REMATCH `` | `` declare -a BASH_REMATCH=([0]="yz" [1]="y") `` | 0 |
| `` [[ ab =~ a* ]]; echo $BASH_REMATCH `` | `` a `` | 0 |
| `` [[ abc =~ "a.c" ]] `` |  | 1 |
| `` [[ a.c =~ "a.c" ]] `` |  | 0 |
| `` [[ abc =~ a"."c ]] `` |  | 1 |
| `` [[ abc =~ 'a.c' ]] `` |  | 1 |
| `` [[ abc =~ a\.c ]] `` |  | 1 |
| `` r="a.c"; [[ abc =~ $r ]] `` |  | 0 |
| `` r="a.c"; [[ abc =~ "$r" ]] `` |  | 1 |
| `` [[ "a b" =~ a\ b ]] `` |  | 0 |
| `` [[ "a b" =~ (a b) ]] `` |  | 0 |
| `` [[ "a\|b" =~ a\|b ]]; echo $BASH_REMATCH `` | `` a `` | 0 |
| `` [[ ab =~ ^(a\|b)+$ ]]; echo ${BASH_REMATCH[1]} `` | `` b `` | 0 |
| `` [[ a =~ \a ]] `` |  | 0 |
| `` [[ abcabc =~ (abc)\1 ]] `` |  | 1 |
| `` r="(abc)\\1"; [[ abcabc =~ $r ]] `` |  | 0 |
| `` r="\\<b"; [[ "a b" =~ $r ]] `` |  | 0 |
| `` r="\\w+"; [[ ab =~ $r ]] `` |  | 0 |
| `` r="\\d"; [[ d =~ $r ]] `` |  | 0 |
| `` r="a{,2}"; [[ aa =~ ^$r$ ]] `` |  | 0 |
| `` [[ x =~ ["^"a] ]] `` |  | 0 |
| `` [[ b =~ [a"-"c] ]] `` |  | 0 |
| `` [[ "\\" =~ ["."] ]] `` |  | 1 |
| `` [[ é =~ ^.$ ]] `` |  | 0 |
| `` [[ $'a\nb' =~ a.b ]] `` |  | 0 |
| `` [[ $'a\nb' =~ ^b ]] `` |  | 1 |
| `` shopt -s nocasematch; [[ aB =~ ^[a-z]b$ ]] `` |  | 0 |
| `` shopt -s compat31; [[ abc =~ "a.c" ]] `` |  | 0 |
| `` f() { local BASH_REMATCH; [[ ab =~ b ]]; echo in=$BASH_REMATCH; }; f; echo out=$BASH_REMATCH `` | `` in=b ⏎ out= `` | 0 |
| `` readonly BASH_REMATCH; [[ a =~ a ]]; echo $? `` | `` BASH_REMATCH: readonly variable ⏎ 0 `` | 0 |
| `` r="("; [[ x =~ $r ]]; echo $? `` | `` [[: invalid regular expression `(': Unmatched ( or \( ⏎ 2 `` | 0 |
| `` r="["; [[ x =~ $r ]] `` | `` [[: invalid regular expression `[': Invalid regular expression `` | 2 |
| `` r="a{1"; [[ x =~ $r ]] `` | `` [[: invalid regular expression `a{1': Unmatched \{ `` | 2 |
| `` r="*"; [[ x =~ $r ]] `` | `` [[: invalid regular expression `*': Invalid preceding regular expression `` | 2 |
| `` r="^*"; [[ x =~ $r ]] `` | `` [[: invalid regular expression `^*': Invalid preceding regular expression `` | 2 |
| `` r="{"; [[ x =~ $r ]] `` | `` [[: invalid regular expression `{': Invalid preceding regular expression `` | 2 |
| `` r="[[:foo:]]"; [[ x =~ $r ]] `` | `` [[: invalid regular expression `[[:foo:]]': Invalid character class name `` | 2 |
| `` r="\\"; [[ x =~ $r ]] `` | `` [[: invalid regular expression `\': Trailing backslash `` | 2 |
| `` r="a{2,1}"; [[ x =~ $r ]] `` | `` [[: invalid regular expression `a{2,1}': Invalid content of \{\} `` | 2 |
| `` r="a{1,x}"; [[ x =~ $r ]] `` | `` [[: invalid regular expression `a{1,x}': Invalid content of \{\} `` | 2 |
| `` r="[b-a]"; [[ x =~ $r ]] `` | `` [[: invalid regular expression `[b-a]': Invalid range end `` | 2 |
| `` r="(a)\\2"; [[ x =~ $r ]] `` | `` [[: invalid regular expression `(a)\2': Invalid back reference `` | 2 |
| `` r="[[.foo.]]"; [[ x =~ $r ]] `` | `` [[: invalid regular expression `[[.foo.]]': Invalid collation character `` | 2 |
| `` r="a{99999}"; [[ x =~ $r ]] `` | `` [[: invalid regular expression `a{99999}': Regular expression too big `` | 2 |
| `` r="a)"; [[ "a)" =~ $r ]] `` |  | 0 |
| `` BASH_REMATCH=(old); r="("; [[ x =~ $r ]]; declare -p BASH_REMATCH `` | `` [[: invalid regular expression `(': Unmatched ( or \( ⏎ declare -a BASH_REMATCH=([0]="old") `` | 0 |

### 5.5 String ordering: `<` and `>`

`[[ A < B ]]` and `[[ A > B ]]` compare with the **locale's collation order**
(`strcoll`). Neither side is a pattern, and `nocasematch` does not apply. In
the C, POSIX and C.UTF-8 locales this is plain byte order (unsigned, the
shorter string first when it is a prefix), so `[[ A < a ]]` is true. The
compat tests run in C.UTF-8. In `en_US.UTF-8`, `[[ a < B ]]` is true and
`[[ A < a ]]` false. With `BASH_COMPAT=40` (or `shopt -s compat40`) and
below, `[[` uses byte order whatever the locale.

### 5.6 Arithmetic comparisons

For `-eq -ne -lt -le -gt -ge` in `[[ ]]`, **each operand is an arithmetic
expression**, evaluated as in `$(( ))`, left operand first. So `x` means the
value of the variable `x` (recursively), `""` and blank strings are 0,
`0x10`, `010` (octal) and `2#101` are accepted, assignments and `++` have
side effects, and values wrap at 64 bits.

An arithmetic error prints `` [[: EXPR: MESSAGE (error token is "TOK") ``,
with the arithmetic evaluator's message. The comparison is then **false with
status 1**, and the shell goes on (the error is not fatal here, unlike `$(( ))`).
`set -u` with an unset name in the expression is fatal, as elsewhere (the
shell exits: status 1 in a script, 127 under `bash -c`).

`-t FD` in `[[` uses the integer rules of `test` (§3.6), not arithmetic:
`[[ -t 1+0 ]]` → `` [[: 1+0: integer expected ``, status 2.

| Input | Output | St |
|---|---|---|
| `` [[ 1+1 -eq 2 ]] `` |  | 0 |
| `` x=3; [[ x -eq 3 ]] `` |  | 0 |
| `` x=y; y=7; [[ x -eq 7 ]] `` |  | 0 |
| `` [[ "" -eq 0 ]] `` |  | 0 |
| `` [[ abc -eq 0 ]] `` |  | 0 |
| `` [[ 0x10 -eq 16 ]] `` |  | 0 |
| `` [[ 010 -eq 8 ]] `` |  | 0 |
| `` [[ 2#101 -eq 5 ]] `` |  | 0 |
| `` [[ 1,2 -eq 2 ]] `` |  | 0 |
| `` [[ a=5 -eq 5 ]]; echo a=$a `` | `` a=5 `` | 0 |
| `` i=0; [[ i++ -eq 0 && i -eq 1 ]] `` |  | 0 |
| `` [[ 9223372036854775808 -eq 0 ]] `` |  | 1 |
| `` [[ 1/0 -eq 1 ]]; echo $? `` | `` [[: 1/0: division by 0 (error token is "0") ⏎ 1 `` | 0 |
| `` [[ 1.5 -eq 1 ]]; echo $? `` | `` [[: 1.5: arithmetic syntax error: invalid arithmetic operator (error token is ".5") ⏎ 1 `` | 0 |
| `` [[ "(1" -eq 1 ]]; echo $? `` | `` [[: (1: missing `)' (error token is "1") ⏎ 1 `` | 0 |
| `` [[ "x+" -eq 1 ]]; echo $? `` | `` [[: x+: arithmetic syntax error: operand expected (error token is "+") ⏎ 1 `` | 0 |
| `` [[ 1/0 -eq 1 \|\| x ]]; echo $? `` | `` [[: 1/0: division by 0 (error token is "0") ⏎ 0 `` | 0 |
| `` [[ ! 1/0 -eq 1 ]]; echo $? `` | `` [[: 1/0: division by 0 (error token is "0") ⏎ 0 `` | 0 |
| `` set -e; [[ 1/0 -eq 1 ]]; echo after `` | `` [[: 1/0: division by 0 (error token is "0") `` | 1 |
| `` set -u; [[ nosuch -eq 0 ]]; echo after `` | `` nosuch: unbound variable `` | 127 |
| `` [[ 5 < 10 ]] `` |  | 1 |
| `` [[ 5 -lt 10 ]] `` |  | 0 |

### 5.7 `!`, `&&`, `||`, `( )` and the status

Each primary gives a status: 0 (true), 1 (false), or 2 (error: invalid regex,
`-t` with a bad number). An arithmetic error gives 1. These combine like the
shell's own `&&`, `||` and `!` on exit statuses:

- `A && B`: if A is 0, the result is B. Otherwise it is A's status and **B is
  not evaluated or expanded**.
- `A || B`: if A is 0, the result is 0 and B is not evaluated. Otherwise the
  result is B.
- `! A`: 1 if A is 0, else 0. So `! (error 2)` is 0.
- `( A )`: A.

Examples: `[[ -t x || y ]]` → message, then 0. `[[ y && -t x ]]` → message,
then 2. `[[ ! -t x ]]` → message, then 0.

The other unary operators mean the same as in `test` (§3): file tests, `-o`,
`-v`, `-R`, `-n`, `-z`, `-t`. The binary file operators are the same too.
`[[ -a FILE ]]` is the file test. In `[[ ]]`, `-a` and `-o` are never
connectives: `[[ x -a y ]]` is a syntax error. The `-v` subscript errors
behave as in `test`: a fatal arithmetic error exits the shell, and a bad
negative index prints `` NAME: bad array subscript `` and is false.

`errexit`: a `[[ ]]` that returns non-zero triggers `set -e` like any command.

| Input | Output | St |
|---|---|---|
| `` [[ x ]] `` |  | 0 |
| `` [[ "" ]] `` |  | 1 |
| `` [[ -n x && -z "" ]] `` |  | 0 |
| `` [[ x \|\| "" && "" ]] `` |  | 0 |
| `` [[ ( x \|\| "" ) && "" ]] `` |  | 1 |
| `` [[ ! "" && ! "" ]] `` |  | 0 |
| `` [[ ! x \|\| x ]] `` |  | 0 |
| `` [[ ! ( x = x ) ]] `` |  | 1 |
| `` [[ ! ! x ]] `` |  | 0 |
| `` [[ (x) ]] `` |  | 0 |
| `` [[ = ]] `` |  | 0 |
| `` [[ -n = ]] `` |  | 0 |
| `` [[ = = = ]] `` |  | 0 |
| `` [[ -eq ]] `` |  | 0 |
| `` [[ -n ! ]] `` |  | 0 |
| `` [[ "-n" == -n ]] `` |  | 0 |
| `` [[ "-f" = "-f" ]] `` |  | 0 |
| `` [[ ( = ) ]] `` |  | 0 |
| `` [[ x=y ]] `` |  | 0 |
| `` [[ -a / ]] `` |  | 0 |
| `` [[ -t x ]]; echo $? `` | `` [[: x: integer expected ⏎ 2 `` | 0 |
| `` [[ -t x \|\| y ]]; echo $? `` | `` [[: x: integer expected ⏎ 0 `` | 0 |
| `` [[ y && -t x ]]; echo $? `` | `` [[: x: integer expected ⏎ 2 `` | 0 |
| `` [[ ! -t x ]]; echo $? `` | `` [[: x: integer expected ⏎ 0 `` | 0 |
| `` [[ -t " 1 " ]]; echo $? `` | `` 1 `` | 0 |
| `` [[ -o nosuch ]] `` |  | 1 |
| `` a=(x); [[ -v a[0] ]] `` |  | 0 |
| `` a=(x); [[ -v a[1/0] ]]; echo after `` | `` 1/0: division by 0 (error token is "0") `` | 1 |

### 5.8 Syntax errors (parse time)

These are found by the parser (`parse_cond` in `src/parser.rs`), which
checks the expression token by token as it reads it: the error names the
first token that does not fit, even if the `]]` is never reached
(`[[ -n XX & ]` reports the `&`). Each one prints a specific line, then
`` syntax error near `TOKEN' `` and the offending source line. The status is 2,
and a non-interactive shell stops. `&&` and `||` are named by their first
character in the `near` line (`` syntax error near `&' ``).

| Specific message | Example |
|---|---|
| (none, only `` syntax error near `]]' ``) | `[[ ]]`, `[[ ! ]]`, `[[ x && ]]` |
| `` unexpected token `T', conditional binary operator expected `` | `[[ x y ]]`, `[[ x -a y ]]`, `[[ x "==" y ]]`, `[[ x $op y ]]` |
| `` unexpected argument `T' to conditional unary operator `` | `[[ -f ]]`, `[[ -z ( ]]` |
| `` unexpected argument `T' to conditional binary operator `` | `[[ x = ]]`, `[[ x = ( ]]` |
| `` unexpected token `T', expected `)' `` | `[[ ( x ]]` |
| `` syntax error in conditional expression: unexpected token `T' `` | `[[ x ) ]]`, `[[ -n x y ]]`, `[[ -f = x ]]` |
| `` unexpected token `T' in conditional command `` | `[[ && x ]]`, `[[ ( ) ]]` |

Inside a group, an error is followed by a line `` expected `)' `` before the
`syntax error near` line (`[[ ( x y ]]`, `[[ ( && ]]`; `[[ ( ]]` has no
specific message, only that one).

`<` and `>` are operator tokens, never operands: `[[ -n < ]]` reports
`` unexpected argument `<' to conditional unary operator ``.

Newlines: a newline is skipped at the start of an operand or a group, and
after a complete primary or a `)` (`[[ x &&⏎y ]]` and `[[ -n x⏎]]` work).
Where an operator or the operand of one must come, a newline (or the end
of a `-c` string) is the token `newline`, and the `near` line names the
token before it:

| Input | Output |
|---|---|
| `` [[ x⏎]] `` | `` unexpected token `newline', conditional binary operator expected ⏎ syntax error near `x' ⏎ `[[ x' `` |
| `` [[ -n `` | `` unexpected argument `newline' to conditional unary operator ⏎ syntax error near `-n' ⏎ `[[ -n' `` |
| `` [[ x = `` | `` unexpected argument `newline' to conditional binary operator ⏎ syntax error near `=' ⏎ `[[ x =' `` |

The end of the input where an operand or a group may start, or after a
complete primary, gives a message, then the usual end-of-file error
(under `-c`, on line 2):

| Input (`bash -c`) | Output |
|---|---|
| `` [[ x && `` | `` line 2: unexpected token `EOF' in conditional command ⏎ line 2: syntax error: unexpected end of file from `[[' command on line 1 `` |
| `` [[ ( `` | `` line 2: unexpected token `EOF' in conditional command ⏎ line 1: expected `)' ⏎ line 2: syntax error: unexpected end of file ... `` |
| `` [[ ( -n xx `` | `` line 1: unexpected token `EOF', expected `)' ⏎ line 2: syntax error: unexpected end of file ... `` |
| `` [[ ( -n xx ) `` | `` line 1: unexpected EOF while looking for `]]' ⏎ line 2: syntax error: unexpected end of file ... `` |

Only literal, unquoted operators are operators. Operators that come from an
expansion, or are quoted, are operands, and in operator position they are
syntax errors.

| Input | Output | St |
|---|---|---|
| `` [[ ]] `` | `` syntax error near `]]' ⏎ `[[ ]]' `` | 2 |
| `` [[ x y ]] `` | `` unexpected token `y', conditional binary operator expected ⏎ syntax error near `y' ⏎ `[[ x y ]]' `` | 2 |
| `` [[ x -a y ]] `` | `` unexpected token `-a', conditional binary operator expected ⏎ syntax error near `-a' ⏎ `[[ x -a y ]]' `` | 2 |
| `` [[ "-n" x ]] `` | `` unexpected token `x', conditional binary operator expected ⏎ syntax error near `x' ⏎ `[[ "-n" x ]]' `` | 2 |
| `` [[ x "==" y ]] `` | `` unexpected token `"=="', conditional binary operator expected ⏎ syntax error near `"=="' ⏎ `[[ x "==" y ]]' `` | 2 |
| `` op="=="; [[ x $op x ]] `` | `` unexpected token `$op', conditional binary operator expected ⏎ syntax error near `$op' ⏎ `op="=="; [[ x $op x ]]' `` | 2 |
| `` [[ -f ]] `` | `` unexpected argument `]]' to conditional unary operator ⏎ syntax error near `]]' ⏎ `[[ -f ]]' `` | 2 |
| `` [[ x = ]] `` | `` unexpected argument `]]' to conditional binary operator ⏎ syntax error near `]]' ⏎ `[[ x = ]]' `` | 2 |
| `` [[ -f = x ]] `` | `` syntax error in conditional expression: unexpected token `x' ⏎ syntax error near `x' ⏎ `[[ -f = x ]]' `` | 2 |
| `` [[ ! = x ]] `` | `` unexpected token `x', conditional binary operator expected ⏎ syntax error near `x' ⏎ `[[ ! = x ]]' `` | 2 |
| `` [[ ( x ]] `` | `` unexpected token `]]', expected `)' ⏎ syntax error near `]]' ⏎ `[[ ( x ]]' `` | 2 |
| `` [[ x ) ]] `` | `` syntax error in conditional expression: unexpected token `)' ⏎ syntax error near `)' ⏎ `[[ x ) ]]' `` | 2 |
| `` [[ ( ) ]] `` | `` unexpected token `)' in conditional command ⏎ expected `)' ⏎ syntax error near `)' ⏎ `[[ ( ) ]]' `` | 2 |
| `` [[ ! ]] `` | `` syntax error near `]]' ⏎ `[[ ! ]]' `` | 2 |
| `` [[ x && ]] `` | `` syntax error near `]]' ⏎ `[[ x && ]]' `` | 2 |
| `` [[ && x ]] `` | `` unexpected token `&&' in conditional command ⏎ syntax error near `&' ⏎ `[[ && x ]]' `` | 2 |
| `` [[ -n x y ]] `` | `` syntax error in conditional expression: unexpected token `y' ⏎ syntax error near `y' ⏎ `[[ -n x y ]]' `` | 2 |
| `` [[ x = y z ]] `` | `` syntax error in conditional expression: unexpected token `z' ⏎ syntax error near `z' ⏎ `[[ x = y z ]]' `` | 2 |
| `` [[ x = ( ]] `` | `` unexpected argument `(' to conditional binary operator ⏎ syntax error near `(' ⏎ `[[ x = ( ]]' `` | 2 |
| `` [[ -z ( ]] `` | `` unexpected argument `(' to conditional unary operator ⏎ syntax error near `(' ⏎ `[[ -z ( ]]' `` | 2 |
| `` [[ "a b" =~ a b ]] `` | `` syntax error in conditional expression: unexpected token `b' ⏎ syntax error near `b' ⏎ `[[ "a b" =~ a b ]]' `` | 2 |
| `` [[ " x" =~ ^[ ]*x ]] `` | `` syntax error in conditional expression: unexpected token `]*x' ⏎ syntax error near `]*x' ⏎ `[[ " x" =~ ^[ ]*x ]]' `` | 2 |

### 5.9 `xtrace` (`set -x`)

With `set -x`, each primary that is evaluated is traced on its own line,
**after expansion and before it is tested**, as `PS4` followed by
`[[ ... ]]`:

- a unary primary: `[[ OP ARG ]]`; a single word: `[[ -n WORD ]]`;
- a binary primary: `[[ LHS OP RHS ]]`;
- the primary is preceded by `! ` when it is directly preceded by an odd
  number of `!` (a run of `!` with no parenthesis between it and the
  primary). A `!` that applies to a parenthesized group is never shown:
  `! ! x` and `! ( x )` trace `[[ -n x ]]`, while `! ! ! x` and
  `! ( ! x )` trace `[[ ! -n x ]]`. Parentheses, `&&` and `||` are never
  shown. Primaries skipped by short-circuiting are not traced.
- Operands are printed raw, without quoting, except that an **empty** operand
  is printed as `''`.
- For the right side of `==`/`=`/`!=`, characters that were quoted in the
  source and are pattern-special are shown with a backslash. The set is
  `` * ? [ ] \ - ! ^ ( ) | . # % : = `` (but not `@ + { } $ ~ , / & < > ;`,
  space or quotes). Unquoted pattern characters and the results of unquoted
  expansions are shown as they are.
- For the right side of `=~`, quoted characters are shown with the backslash
  that was added to make them literal (§5.4).

| Input | Output | St |
|---|---|---|
| `` set -x; [[ x ]] `` | `` + [[ -n x ]] `` | 0 |
| `` set -x; [[ "" ]] `` | `` + [[ -n '' ]] `` | 1 |
| `` set -x; [[ "a b" ]] `` | `` + [[ -n a b ]] `` | 0 |
| `` set -x; [[ ! x = y && ! -n "" ]] `` | `` + [[ ! x = y ]] ⏎ + [[ ! -n '' ]] `` | 0 |
| `` set -x; [[ ! ! x ]] `` | `` + [[ -n x ]] `` | 0 |
| `` set -x; [[ ( x == y ) ]] `` | `` + [[ x == y ]] `` | 1 |
| `` set -x; [[ "a*" == x ]] `` | `` + [[ a* == x ]] `` | 1 |
| `` set -x; [[ x = "*"? ]] `` | `` + [[ x = \*? ]] `` | 1 |
| `` set -x; p="a*"; [[ x = $p ]] `` | `` + p='a*' ⏎ + [[ x = a* ]] `` | 1 |
| `` set -x; [[ x == "a-b.c" ]] `` | `` + [[ x == a\-b\.c ]] `` | 1 |
| `` set -x; [[ x == "@+{}$~" ]] `` | `` + [[ x == @+{}$~ ]] `` | 1 |
| `` set -x; [[ x =~ a"(.)"b ]] `` | `` + [[ x =~ a\(\.\)b ]] `` | 1 |
| `` set -x; [[ x =~ "]-!}" ]] `` | `` + [[ x =~ ]-!} ]] `` | 1 |
| `` set -x; [[ x =~ ["^"a] ]] `` | `` + [[ x =~ [^a] ]] `` | 0 |
| `` set -x; r=a.b; [[ x =~ $r ]] `` | `` + r=a.b ⏎ + [[ x =~ a.b ]] `` | 1 |
| `` set -x; [[ x =~ "" ]] `` | `` + [[ x =~ '' ]] `` | 0 |
| `` set -x; [[ 1+1 -eq 2 ]] `` | `` + [[ 1+1 -eq 2 ]] `` | 0 |
| `` set -x; [[ "" < x ]] `` | `` + [[ '' < x ]] `` | 0 |
| `` set -x; [[ $'\t' == x ]] `` | `` + [[ 	 == x ]] `` | 1 |
| `` set -x; [[ ! ( x ) ]] `` | `` + [[ -n x ]] `` | 1 |
| `` set -x; [[ ! ! ! x ]] `` | `` + [[ ! -n x ]] `` | 1 |
| `` set -x; [[ ! ( x && ! y ) ]] `` | `` + [[ -n x ]] ⏎ + [[ ! -n y ]] `` | 0 |
| `` set -x; [[ ! ( ! x ) ]] `` | `` + [[ ! -n x ]] `` | 0 |

---

## 6. Shared helpers

`unary_shell(sh, op, arg) -> Result<Option<bool>, Flow>` evaluates one unary primary, with
the shell's view of options and variables. `op` is the operator as bytes
(`b"-f"`, `b"-o"`, `b"-v"`...) and `arg` its operand, already expanded.

- It returns `Ok(Some(result))` for every unary operator of §2.1, and `Ok(None)`
  when `op` is not a unary operator. That lets a caller tell a unary
  operator from a plain word.
- For `-t`, an operand that is not a valid integer (§3.2) gives
  `Some(false)` silently. `test`, `[` and `[[` must check the operand of `-t`
  themselves first, to print `` WORD: integer expected `` and return 2
  (§3.6).
- It prints nothing. Note that `-v` with a subscript may print and even exit
  through arithmetic errors (§3.8). Those go through the shell's arithmetic
  error path, as with `$(( ))`, and come back as the `Err(Flow)`. It
  expands a `-v` subscript as `test` does.

Today `unary_shell` has no callers outside `src/test.rs`. `test`/`[` and
`[[ ]]` share it, since all their unary operators behave the same. Other
shared pieces that both need, and that the implementer should write once:

- the file tests (§3.3, §3.4) on a byte path;
- the integer parser of §3.2 (used by `test`'s comparisons and by `-t` in
  both);
- `-o` (look up a `set -o` name) and `-v`/`-R` (variable lookups,
  §3.8).

Callers of the module elsewhere in the shell: `builtins.rs` (`test`, `[`),
`applets/sysinfo.rs` (the `test` and `[` applets) and `shell.rs` (runs
`Compound::Cond` through `cond`).

---

## Tests

`tests/compat/test_spec_builtin.sh`, `test_spec_unary.sh`,
`test_spec_cond.sh` and `test_spec_regex.sh` exercise this specification.
Their `.out` files come from bash (`AZSH_COMPAT_BASH=/bin/bash cargo test
--test compat`). They avoid results that depend on the user (root or not),
the filesystem, or pids. They do rely on `/dev/fd` being linked to
`/proc/self/fd`, as on any Linux system.

---

## 7. Points not pinned down

- **Locale collation** for `[[ < ]]` and for `test <` in POSIX mode: bash
  uses the C library's `strcoll`. azsh has no locale data. In C, POSIX and
  C.UTF-8 this is byte order, which is all the tests rely on. For other
  locales, the exact order was not specified.
- **Regex engine details**: only the behaviours listed in §5.4 were checked.
  glibc's choice of sub-expression matches in unusual patterns, how
  equivalence classes and collating symbols work outside C.UTF-8, and its
  size limits ("Regular expression too big" from `a{99999}`; the limit is
  RE_DUP_MAX, 32767 on glibc) were not explored further.
- **Interactive shells**: a fatal arithmetic error in a `-v` subscript was only
  observed in non-interactive shells (the shell exits). An interactive shell
  is expected to abandon the command and return to the prompt, as with
  `$(( ))`.
- **`-r`/`-w`/`-x` as root and with ACLs** follow the kernel's access check.
  Root behaviour was checked in a user namespace mapped to uid 0, which may
  differ from real root on filesystems with special permission handling.
- **`-N`** on filesystems mounted `noatime`/`relatime` depends on the
  timestamps the filesystem keeps, not on the shell.
