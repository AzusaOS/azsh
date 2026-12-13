# Fallback applets

An applet is a utility bundled with azsh. The shell checks its builtins
and searches `PATH` (including `@/bin`) before falling back to an applet.
Use `azsh --applet NAME ARGS...` to select an applet explicitly, even if
a program or builtin has the same name. A link named after the utility
also selects it. Run `azsh --applets` to list the names in your build.

```sh
azsh --applet ls -la
azsh --applet grep -nF 'TODO' README.md
printf 'a,10\nb,20\n' | azsh --applet cut -d, -f2
azsh --applet find . -type f -name '*.rs' -print0 | azsh --applet xargs -0 -r wc -l
```

## Reading the table

The options column lists short flags together for brevity. For example,
`-qv` lists `-q` and `-v` as choices. Capitals such as `N` and `FILE`
stand for values. Brackets around a value mean it is optional. Attach
optional values directly, as in `-i.bak` or `--color=auto`. Many commands
also accept long names for short flags, `--help`, `--version` and a
`--` separator. These conventions vary by command. In particular,
`echo` and `yes` treat `--help` as text.

Text filters generally read standard input when no file is given.
NUL-delimited records let filenames contain spaces and newlines. The
applets use azsh's own pattern matching, date parsing and formatting.
For commands shared with [shell builtins](builtins.md), applet execution
has its own shell state. Use the builtin for changes to the calling shell.

| Applet | Options and operands | Behavior and limits |
| --- | --- | --- |
| `[` | `EXPRESSION ]` | Run the `test` checks with a required closing `]` argument. Quote expansions and pass each operator as its own word. |
| `basename` | `NAME [SUFFIX]` or `-a NAME...`, `-s SUFFIX`, `-z` | Print each last path component. `-s` implies multiple names. `-z` ends each result with NUL. |
| `cat` | `-n` number lines, `-b` number nonblank lines, `-s` squeeze blank lines, `-ETv` show ends, tabs or nonprinting bytes, `-Aet` shortcuts | Concatenate files and standard input (`-`). `-b` overrides `-n`. Numbering spans files. `-u` has no effect. |
| `chmod` | `-R` recurse, `-c` report changes, `-f` quiet, `-v` verbose, octal or symbolic `MODE`, `--reference=FILE`, `--preserve-root`, `--no-preserve-root` | Change permissions. `--preserve-root` refuses recursive changes at the root directory. `-HLP`, `--dereference` and `--no-dereference` are accepted without changing traversal. |
| `clear` | No options | Send ANSI sequences for home, clear screen and clear scrollback. Ignores arguments and terminal type. |
| `cmp` | `-bc` show bytes, `-l` list differences, `-s` silent, `-i SKIP1[:SKIP2]`, `-n LIMIT`, `FILE1 [FILE2 [SKIP1 [SKIP2]]]` | Compare bytes, using standard input for a missing second file. Buffers inputs. Status 0 means equal, 1 different, 2 error. |
| `comm` | `-123` suppress columns, `-z`, `--check-order`, `--nocheck-order`, `--output-delimiter=TEXT`, `--total` | Compare two buffered inputs sorted in byte order. Columns show records unique to the first, unique to the second and common to both. |
| `cp` | `-rR` recurse, `-a` archive, `-p` preserve attributes, `-d` preserve links, `-HLP` dereferencing, `-ls` create links, `-f` force, `-i` prompt, `-n` skip existing, `-uvx`, `-t DIR`, `-T`, `--remove-destination`, `--preserve[=LIST]`, `--no-preserve=LIST` | Copy files or trees. Preservation covers mode, timestamps, hard links and ownership as root. `-x` stays on one filesystem. `-S` and `-Z` have no effect. `--update` uses modification times. |
| `cut` | `-b LIST` bytes, `-c LIST` characters, `-f LIST` fields, `-d BYTE`, `-sz`, `--complement`, `--output-delimiter=TEXT` | Select one-based positions such as `1,3-5,8-`. `-c` counts bytes too. Fields default to tabs. `-s` skips undelimited records. `-n` has no effect. |
| `date` | `-d STRING`, `-f FILE`, `-r FILE`, `-u`, `-I[PRECISION]`, `-R`, `--rfc-3339=PRECISION`, `--resolution`, `+FORMAT` | Print times using `TZ` or UTC. Parses epoch seconds, ISO dates, named months, weekdays and relative times. `-s` and clock-setting operands fail. `--debug` has no effect. |
| `df` | `-a` all, `-hHkm` units, `-i` inodes, `-P` portable layout, `-T` show type, `-B SIZE`, `-t TYPE`, `-x TYPE`, `--output[=FIELDS]`, `--total` | Show filesystem space or inodes for mounts or files. `-h` uses powers of 1024 and `-H` powers of 1000. `-lv`, `--sync` and `--no-sync` have no effect. |
| `dirname` | `-z`, `NAME...` | Print each directory component, using `.` for a bare name. `-z` ends each result with NUL. |
| `du` | `-0abcDhHklLmPsSx`, `-B SIZE`, `-d DEPTH`, `-X FILE`, `--exclude=PATTERN`, `--apparent-size`, `--si` | Sum disk use recursively. `-a` includes files, `-s` summarizes, `-c` totals, `-l` counts hard links repeatedly and `-x` stays on one filesystem. `-D` and `-H` follow argument links. |
| `echo` | `-n` omit newline, `-e` expand escapes, `-E` disable escapes | Print arguments separated by spaces. Use `printf` for data that could be read as options. |
| `env` | `-i` or `-` clear, `-u NAME` unset, `-0`, `-C DIR`, `-S STRING`, `[NAME=VALUE]... [COMMAND [ARG]...]` | Print or run with a modified environment. `-S` splits on ASCII whitespace without shell quoting. `-v` produces no debug trace. |
| `expr` | Separate arguments for arithmetic, comparisons, logical operators, parentheses, `:`, `match`, `length`, `index`, `substr` and `+ TOKEN` | Evaluate an expression with signed 128-bit integers and basic regex matching. Quote shell operators. An empty or zero result returns 1. |
| `false` | No options | Ignore arguments and return status 1. |
| `find` | `-L`, paths, `-mindepth`, `-maxdepth`, `-depth`, `-follow`, `-name`, `-path`, `-wholename`, `-lname`, `-regex`, `-regextype`, `-type`, `-xtype`, `-empty`, `-size`, `-perm`, `-user`, `-group`, `-uid`, `-gid`, `-nouser`, `-nogroup`, `-links`, `-inum`, `-samefile`, `-fstype`, `-readable`, `-writable`, `-executable`, `-mtime`, `-mmin`, `-atime`, `-amin`, `-ctime`, `-cmin`, `-newer`, `-anewer`, `-cnewer`, `-newerXY` | Walk paths or `.`. `-xdev` and `-mount` skip descent across device boundaries. Combine tests with `!`, `-a`, `-o` and parentheses. Use `-iname`, `-ipath`, `-ilname` and `-iregex` to ignore case. Actions include `-print`, `-print0`, `-printf`, `-ls` and their file forms, `-exec`, `-ok`, `-execdir`, `-okdir`, `-prune`, `-delete` and `-quit`. `-H`, `-daystart`, leaf, warning and readdir race switches have no effect. |
| `grep` | `-G` basic, `-E` extended, `-F` fixed, `-P` Perl-style, `-e PATTERN`, `-f FILE`, `-iy` ignore case, `-wx` word or line, `-m N` limit, `-o` matches only, `-q` quiet, `-c` count, `-lL` list files, `-Hh` filenames, `-zsvbnaIrRTZ`, `-A N` after, `-B N` before, `-C N` context, `-d ACTION`, `-D ACTION`, `--binary-files`, `--include`, `--exclude`, `--exclude-from`, `--exclude-dir`, `--color[=WHEN]` or `--colour[=WHEN]`, `--label`, `--line-buffered`, `--group-separator`, `--no-group-separator`, `--no-ignore-case`, `--no-line-number`, `-V` version | Search records. `-n` shows numbers, `-v` inverts, `-r` recurses and `-R` follows links. `-P` uses azsh's Perl-style regex subset. `-U` has no effect. Status 0 means match, 1 no match, 2 error. |
| `head` | `-n N` lines, `-c N` bytes, `-N`, `-qv` headers, `-z` NUL records | Print the first ten lines by default. A negative count omits the last N items and can require buffering the input. |
| `hostname` | No options | Read the hostname from `/proc/sys/kernel/hostname`. Changing it is unsupported. |
| `id` | `-u` user, `-g` primary group, `-G` all groups, `-n` names, `-r` real IDs, `[USER]` | Show identity for the current process or one user. Name lookup uses local `/etc/passwd` and `/etc/group` files. |
| `install` | `-d` directories, `-D` create parents, `-C` compare, `-m MODE`, `-o OWNER`, `-g GROUP`, `-pv`, `-s`, `--strip-program=PROGRAM`, `-b`, `--backup[=CONTROL]`, `-S SUFFIX`, `-t DIR`, `-T` | Copy files and set attributes. Backup modes include simple, numbered, existing and disabled. Stripping needs a separate program. `-c` is accepted for compatibility. `-Z`, `--context` and `--preserve-context` have no effect. |
| `kill` | `-s SIGNAL`, `-n NUMBER` or `-SIGNAL`, `PID...`, `-l` or `-L` to list | Send a signal, defaulting to TERM. Use process IDs since the applet has no access to the calling shell's job table. |
| `ln` | `-s` symbolic, `-r` relative, `-finLPv`, `-b`, `--backup[=CONTROL]`, `-S SUFFIX`, `-t DIR`, `-T` | Create hard or symbolic links. `-n` treats a destination symlink to a directory as a link. `-d` and `-F` do not enable directory hard links. |
| `logname` | No options | Resolve the login UID from `/proc/self/loginuid` via `/etc/passwd`. Fails if there is no login identity. |
| `ls` | `-aABdR` selection, `-I PATTERN`, `--hide=PATTERN`, `-1Clmx` layout, `-gGnohiksi` details, `-bNqQ` quoting, `-FHpL`, `-r` reverse, `-S` size, `-t` time, `-v` version, `-X` extension, `-fU` unsorted, `-cu` timestamps, `-w WIDTH`, `-T SIZE`, `--sort`, `--time`, `--time-style`, `--full-time`, `--format`, `--color[=WHEN]` or `--colour[=WHEN]`, `--indicator-style`, `--file-type`, `--quoting-style`, `--show-control-chars`, `--dereference-command-line-symlink-to-dir`, `--group-directories-first`, `--block-size`, `--si`, `--author`, `--zero` | List files and directories. `-l` shows details, `-a` includes hidden names, `-R` recurses and `-L` follows links. Color choices are `always`, `auto` and `never`. Colors use `LS_COLORS` or terminal defaults. `-D`, `-Z` and `--hyperlink` have no effect. |
| `mkdir` | `-p` parents, `-m MODE`, `-v` | Create directories with octal or symbolic permissions. `-Z` and `--context` have no effect. |
| `mkfifo` | `-m MODE`, `NAME...` | Create named pipes. `-Z` has no effect. |
| `mktemp` | `-d` directory, `-p DIR`, `--tmpdir[=DIR]`, `-t`, `-q`, `-u`, `--suffix=TEXT`, `-V` version, `[TEMPLATE]` | Create a temporary file or directory. Use at least three consecutive X characters. `-u` prints a name without reserving it. |
| `mv` | `-f` force, `-i` prompt, `-n` skip existing, `-u` update, `-v`, `-t DIR`, `-T` | Rename paths. A cross-filesystem move copies and removes the source, so it is not atomic. `-Z` has no effect. |
| `nproc` | `--all`, `--ignore=N` | Report available processors, observing `OMP_NUM_THREADS` and `OMP_THREAD_LIMIT` unless `--all` is set. The result is at least one. |
| `od` | `-A RADIX`, `-j SKIP`, `-N COUNT`, `-t TYPE`, `-w[WIDTH]`, `-v`, `-abcdfhilosx` | Dump buffered input in character, integer or float formats. Integer sizes are 1, 2, 4 or 8 bytes and float sizes 4 or 8. |
| `paste` | `-s` serial, `-d LIST` delimiters, `-z` NUL records | Join corresponding lines with tabs or cycle through LIST. Repeated `-` operands take turns reading standard input. Buffers inputs. |
| `printenv` | `-0`, `[NAME...]` | Print all environment entries or selected values. `-0` uses NUL terminators. Missing names give a nonzero status. |
| `printf` | `FORMAT [ARG...]`, `-v NAME` | Format arguments as in the shell builtin, including `%b` escapes and `%q` shell quoting. `-v` only assigns in the applet's local shell. |
| `pwd` | `-L` logical, `-P` physical | Print the physical directory by default. `-L` uses a valid absolute `PWD` that resolves to the same directory. |
| `readlink` | `-f` require parent, `-e` require all, `-m` allow missing, `-n` omit newline, `-qs` quiet, `-v` verbose, `-z` NUL | Print a link target as stored, or canonicalize with `-f`, `-e` or `-m`. Without canonicalization a regular file fails. |
| `realpath` | `-e` require all, `-m` allow missing, `-L` logical, `-P` physical, `-s` skip symlink resolution, `-qz`, `--relative-to=DIR`, `--relative-base=DIR` | Resolve absolute or relative paths. Logical mode processes `..` before following links. `-z` terminates results with NUL. |
| `rm` | `-f` force, `-i` prompt, `-I` prompt once, `-rR` recurse, `-d` empty directories, `-v`, `--interactive[=WHEN]`, `--preserve-root[=all]`, `--no-preserve-root`, `--one-file-system` | Remove files or directories. Recursive removal protects the root by default. `--preserve-root=all` also rejects directory operands on a different device from their parent. `--one-file-system` (azsh shorthand `-x`) skips entries on other devices. |
| `rmdir` | `-p` parents, `-v` verbose, `--ignore-fail-on-non-empty` | Remove empty directories. `-p` also removes empty ancestors. |
| `sed` | `-n` quiet, `-e SCRIPT`, `-f FILE`, `-Er` extended regex, `-i[SUFFIX]` in place, `-l N`, `-suz`, `--follow-symlinks`, `--posix`, `--sandbox` | Edit a stream with addresses, ranges, substitutions, blocks, branches and hold space. `-i` creates a backup when given a suffix. `--sandbox` disables file and command actions. `-b` and `--debug` have no effect. |
| `seq` | `-w` equal width, `-s TEXT` separator, `-f FORMAT`, `[FIRST [STEP]] LAST` | Print a sequence with default start and step of 1. Uses floating-point arithmetic. A custom format needs one floating-point conversion. |
| `sleep` | `NUMBER[SUFFIX]...` | Pause for the sum of nonnegative intervals. Fractions and `s`, `m`, `h` and `d` suffixes are accepted. The default unit is seconds. |
| `sort` | `-n` numeric, `-g` general numeric, `-h` human units, `-M` month, `-V` version, `-R` random, `-r` reverse, `-u` unique, `-s` stable, `-bcCdfimz`, `-k KEY`, `-t BYTE`, `-o FILE`, `--check[=MODE]`, `--sort=TYPE`, `--files0-from=FILE` | Sort in memory with bytewise ordering by default. `-m` merges sorted inputs. `-cC` check order. `-S`, `-T`, `--parallel`, `--batch-size`, `--compress-program`, `--random-source` and `--debug` have no effect. |
| `stat` | `-L` follow links, `-f` filesystem, `-t` terse, `-c FORMAT`, `--printf=FORMAT` | Print file or filesystem metadata. `-c` adds a newline. `--printf` handles escapes. Security contexts are unavailable and `--cached` has no effect. |
| `sync` | `[FILE...]` | Flush globally without operands or call fsync for each file. `-d` and `-f` have no effect. Open failures are reported but syscall results are unchecked. |
| `tac` | `-b`, `-s SEPARATOR` | Reverse records within each file. The separator is literal and follows each record unless `-b` puts it first. Buffers each file. |
| `tail` | `-n N` lines, `-c N` bytes, `-N`, `-f`, `-F`, `--follow[=MODE]`, `--retry`, `-s SECONDS`, `--pid=PID`, `-qvz` | Print the last ten lines by default. `+N` starts at item N. Follow a regular file by descriptor with `-f` or by name with retries using `-F`. `--max-unchanged-stats` has no effect. |
| `tee` | `-a` append, `[FILE...]` | Copy standard input to standard output and each file. Files are truncated by default. `-i`, `-p` and `--output-error` have no effect. |
| `test` | Files use `-a`, `-e`, `-f`, `-d`, `-h`, `-L`, `-b`, `-c`, `-p`, `-S`, `-s`, `-r`, `-w`, `-x`, `-u`, `-g`, `-k`, `-O`, `-G`, `-N`, `-t`, `-nt`, `-ot`, `-ef`. Strings use `-n`, `-z`, `=`, `==`, `!=`, `<`, `>`. Integers use `-eq`, `-ne`, `-lt`, `-le`, `-gt`, `-ge`. Also `-v`, `-R`, `-o`, `!`, `-a` and parentheses. | Test files, strings or integers using the shell builtin's rules. Numeric comparisons require integer operands. Status 0 means true, 1 false, 2 error. |
| `touch` | `-a` access, `-m` modification, `-c` skip missing, `-h` link itself, `-d DATE`, `-t STAMP`, `-r FILE`, `--time=WORD` | Update timestamps, creating missing files by default. `-d` uses the date parser. `-t` expects `[[CC]YY]MMDDhhmm[.ss]`. `-f` has no effect. |
| `tr` | `-cC` complement, `-d` delete, `-s` squeeze, `-t` truncate first set, `SET1 [SET2]` | Translate bytes from standard input. Sets support escapes, ranges, classes and repeats. Multibyte characters are processed byte by byte. |
| `true` | No options | Ignore arguments and return status 0. |
| `tty` | `-s`, `--silent` or `--quiet` | Print the terminal attached to standard input. Silent mode only tests it. Status 1 indicates no terminal. |
| `uname` | `-a` all, `-s` kernel name, `-n` node, `-r` release, `-v` version, `-m` machine, `-p` processor, `-i` platform, `-o` operating system | Print system details. The default is the kernel name. `-a` omits unknown processor and platform values. |
| `uniq` | `-c` count, `-d` repeated, `-u` unique, `-D`, `--all-repeated[=METHOD]`, `--group[=METHOD]`, `-i`, `-f FIELDS`, `-s BYTES`, `-w BYTES`, `-z`, `[INPUT [OUTPUT]]` | Compare adjacent records. Sort first to group duplicates throughout the input. Skipping and comparison widths count bytes. |
| `wc` | `-l` lines, `-w` words, `-c` bytes, `-m` characters, `-L` maximum line length, `--total=WHEN` (auto, always, only, never), `--files0-from=FILE` | Count lines, words and bytes by default. Character counting depends on whether the locale is UTF-8. File lists use NUL separators. |
| `which` | `-a`, `NAME...` | Search `PATH` including apkg entries. `-a` prints distinct matches across path entries. Shell aliases, functions, builtins and fallback applets are outside this search. |
| `whoami` | No options | Print the effective user's name from `/etc/passwd`. A missing entry gives status 1. |
| `xargs` | `-0` NUL, `-d BYTE`, `-a FILE`, `-E END`, `-I REPLACE`, `-L LINES`, `-n ARGS`, `-s BYTES`, `-P PROCS`, `-prtx`, `--process-slot-var=NAME`, `--show-limits`, `[COMMAND [ARG...]]` | Build command batches from input, defaulting to `echo`. `-r` skips empty input, `-t` traces and `-p` prompts. Legacy `-e`, `-i` and `-l` take optional values. `-o` has no effect. |
| `yes` | `[STRING...]` | Repeat the arguments separated by spaces, or `y` if none. All arguments are literal. Output continues until interruption or a write failure. |
