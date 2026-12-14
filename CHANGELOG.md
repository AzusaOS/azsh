# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.4.0](https://github.com/AzusaOS/azsh/compare/v0.3.0...v0.4.0) - 2026-12-14

### Other

- Respect escaped apostrophes in ANSI-C strings during history expansion
- Document script history, EXIT traps and redirection behavior
- Replace existing history files after a successful write and preserve other hard links
- Allocate named descriptors with fcntl and report descriptor limits
- Create history files with private permissions and narrow regular files on rewrite
- Preserve scope, export state and readonly checks for declaration prefixes
- Expand and record script history with Bash event, word and modifier handling
- Restore descriptors and signal handlers after a failed exec returns
- Compare logical here-document delimiters and isolate pending substitutions
- Apply history filters to inserted entries and expand against preceding commands
- Keep IGNOREEOF and the ignoreeof option in sync across scope changes
- Run EXIT traps while the terminating function frame is still active
- Document Bash compatibility changes and the function location API migration
- Resolve global declaration targets separately from local arithmetic inputs
- Respect nameref attributes, whole-array expansion and invalid array destinations
- Honor errexit for readonly coprocess destinations
- Preserve coprocess cleanup on assignment errors and label named descriptor failures
- Match indexed and associative array expansion and bind BASH_CMDS and BASH_ALIASES to live tables
- Resolve local self-references against global variables and honor declaration scope
- Track command locations across multi-line substitutions
- Preserve associative keys in expansion and handle empty and readonly tables
- Respect multibyte IFS and Big5 character boundaries in parsing and escape output
- Distinguish function declaration and body locations in traps and diagnostics
- Track expanded builtin destinations and correct POSIX special builtin failures
- Align invocation diagnostics and select the logout file by invocation name
- Handle job specification shorthand and align job selection and diagnostics
- Recognize POSIX collating symbols and ranges in glob patterns
- Match control-byte handling in star slices and array subscripts
- Keep redirects for command exec and honor command lookup flags
- Expose BASH_TRAPSIG in trap actions and preserve return status by frame
- Fix nameref defaults, array unset behavior and invalid declaration diagnostics
- Combine repeated time and negation prefixes on a single pipeline
- Preserve editing mode and restore shopt flags after temporary POSIX mode
- Honor prefix values in function locals and expand declaration subscripts once
- Diagnose unfinished here-documents at EOF and correct exec usage output
- List cached commands in Bash bucket order, including hash -l

### Changed

- Rust embedders matching `Command::FuncDef` now receive the opening
  line of the function body before the final line. See the
  [migration note](docs/embedding.md#function-locations-in-the-syntax-tree).
- Login shells invoked as `bash` or `rbash` read `~/.bash_logout`.
  Other invocation names keep `~/.azsh_logout`.
- Scripts can opt into history with `set -o history` and use `set -H`
  for event and word expansion. New history files are private. Rewriting
  an existing regular history file preserves other hard links.

### Fixed

- Respect array and nameref targets across local and global declarations,
  arithmetic, builtin destinations and assignments through references.
- Keep the alias and command hash arrays synchronized with shell state.
- Handle job specifications, nested traps, coprocess cleanup and
  redirections on `command exec`.
- Correct substitution locations, incomplete here-document diagnostics,
  repeated `time` prefixes and temporary POSIX option changes.
- Match POSIX collating symbols, preserve multibyte IFS characters in
  `read` and handle Big5 escape output and character boundaries.
- Restore redirections and signal handlers when a failed `exec` returns.
  Respect file limits when allocating named descriptors.
- Honor local option restoration for `IGNOREEOF` and preserve function
  scope for `EXIT` traps. Maintain variable attributes across temporary
  assignments and local declarations.
- Match here-document delimiters after joining continued lines and
  isolate pending documents from nested command substitutions.

## [0.3.0](https://github.com/AzusaOS/azsh/compare/v0.2.0...v0.3.0) - 2026-12-14

### Other

- Match getopts cleanup, caller option errors and POSIX reserved word precedence
- Revalidate relative command paths and honor earlier dot entries after cd
- Document tracing, process substitution status and updated builtin behavior
- Propagate invalid loop counts through enclosing loops and reject excess operands
- Recheck cached executables only when checkhash or POSIX mode requests it
- Defer errors in unused parameter operands and tighten POSIX quoting
- Handle associative declaration words and reject unexportable function names
- Match directory stack options, special builtin listings and invalid coprocess names
- Validate function names at execution and respect POSIX special builtin priority
- Refresh named hash entries, reject directories and compute symbolic umask X from initial permissions
- Evaluate nameref element targets at use and align array and substitution parsing with Bash
- Handle wide printf fields, nested time templates and shared locale selection
- Support array element descriptor variables and parse oversized fd numbers as words
- Respect the C locale for byte lengths, substrings and case operations
- Invalidate closed coprocess ends before their descriptors can be reused
- Assign read and printf destinations through indexed and associative array elements
- Retain waitable process substitution statuses independently of pipe lifetimes
- Implement printf %n byte counts for each format pass
- Handle standalone negation, nested Bash 5.3 substitutions and quotes in parameter words
- Handle explicit end of options for break, continue and return
- Rebind nameref loop variables and honor declaration attributes and POSIXLY_CORRECT
- Avoid redundant cast when validating trace descriptors
- Protect saved descriptors from nested redirects and preserve explicit input in background groups
- Reject readonly wait destinations before collecting a child
- Honor BASH_XTRACEFD and restore nameref targets and POSIX mode across command scopes
- Recover after invalid array assignment operators at the next input line
- Respect unset PATH during command lookup, hashing and completion
- Keep the Linux PATH unless the system apkg mount answers queries

### Changed

- azsh uses the host `PATH` automatically when the system apkg mount is
  absent or cannot answer queries.

### Fixed

- Preserve redirected input in background groups, protect saved output
  descriptors from nested redirections and retain process substitution
  statuses for `wait`.
- Honor `BASH_XTRACEFD`, POSIX special builtin precedence, changes to
  `POSIXLY_CORRECT` and the `checkhash` option.
- Correct nameref assignments and scope restoration, array destinations
  in `read` and `printf -v`, and byte counts in `printf %n`.
- Match Bash quoting in parameter words, recover after malformed array
  assignments, and count bytes in the C locale.
- Handle loop-control options, directory-stack arguments, wide printf
  conversions and descriptor variables stored in arrays.

## [0.2.0](https://github.com/AzusaOS/azsh/compare/v0.1.0...v0.2.0) - 2026-12-13

### Other

- compare recursive copy output independently of filesystem inode order
- diagnose failed system and text output and retire failed tee destinations
- Report failed verbose writes and clean up unreported temporary paths
- Describe filesystem traversal flags, ls colors and applet aliases
- invalidate cached names on PATH prefixes and report resolved command paths
- honor explicit errexit settings, restore lookup scope and use portable test producers
- Respect recursive filesystem boundaries and protect root directory identities
- explain invocation, verified builds and embedding and check applet coverage
- Render ls color modes and LS_COLORS without affecting column widths
- Test POSIX mode isolation across embedded shells and NUL-free external arguments
- Document every fallback applet and embed azsh-specific option help
- return immediately for zero-length pipe suffixes
- Run Bash 5.3 brace substitutions in the current shell with scoped locals and REPLY
- cut and uniq: process delimited records incrementally and check output failures
- retain a rolling tail on pipes and emit long yes arguments
- Report the Bash error token for compound division by zero
- Resolve substring targets before arithmetic and handle maximum array indices
- Stage installs before replacement and honor simple and numbered backups
- assert applet fixture setup and expected final exit statuses
- Keep loop names for runtime checks and parse assignment tildes and quoted offsets
- Resolve negative array indices without overflow and quote special keys
- keep the shell search path through nested calls and expand it at exec
- Fail applet output errors and exercise full-device diagnostics
- evaluate loop names and exit statuses at runtime and keep prefix strings unconverted
- Report standard output failures for common applet responses
- Evaluate shell subscripts, integer assignments and let with their expansion contexts
- Honor cp replacement, link preservation and filesystem boundaries
- set arguments before rc files and skip startup in all printing modes
- Isolate POSIX printing, filter substitution NULs and parse arithmetic subscripts
- implement source -p, eval --, POSIX options and directory checks
- Rebuild shell arithmetic from the observed behavior specification
- Discard failed sed edits, check output errors and follow symlinks on request
- Support seekable anonymous capture and checked close for shell I/O
- read complete UTF-8 characters, preserve REPLY and surface I/O failures
- run plain text executables with fresh shell state and prepared environment
- honor temporary PATH, invalidate restored scopes and distinguish denied matches
- restore closed descriptors, preserve pipeline input and expand in caller scope
- carry extglob and POSIX printing options from each instance
- Protect source entries and nonempty cross-device move targets
- Parse extended glob groups on request and pass POSIX mode to nested printers
- exercise platform fallback and pagination independently of live completion
- bound each compatibility script and recognize short job PIDs
- case in a substitution, function names that read as assignments
- rewrite the command printer from docs/spec/print.md
- what the implementation settled; compat test for it
- test, [ and [[ ]]: a new implementation from docs/spec/test.md
- check [[ ]] token by token, with bash's messages
- a bracket that ends the expression is an invalid pattern, as glibc says
- reword texts that were too close to other shells' wording
- azsh's own documentation of every builtin
- drop the sourced-directory case of a reverted commit
- rustfmt after the reverts
- Revert "declare -f prints functions as bash does: words as written, comsubs laid out again"
- Revert "Builtin errors as bash: write errors, usage lines, source -p, dirs, return/exit"
- drop the restricted case that relied on a reverted line number
- Revert "Parse errors as bash: [[ ]] checked when read, EOF lines, here-documents at EOF"
- Revert "Redirection errors of compound commands on the redirections' line"
- Revert "POSIX mode as bash: the options it sets, POSIXLY_CORRECT, and its parsing"
- Revert "Special builtin errors as bash, in and out of POSIX mode"
- Revert "Patterns as bash: extglob off is a syntax error, collating names, GLOBIGNORE"
- Revert "test and [[ ]] as bash: test.c's grammar, [[ ]] operands and errors"
- drop the cases of reverted behaviour
- Revert "Parser corner cases as bash -n"
- Revert "jobs shows compound commands in bash's layout"
- Revert "Tildes in arguments written as assignments, as bash"
- Revert "${ list; } and ${| list; }: bash 5.3's function substitutions"
- Revert "read reports read errors, . a directory, as bash"
- Revert "A simple command's line is where its first word ends, as bash"
- Revert "Functions hide special builtins outside POSIX mode, as bash"
- Revert "After the rebase: kill -x -l lists again, subshell redirection lines"
- Revert "History: scripts read a line at a time once history or ! expansion is on (expanded, recorded); set -o history reads HISTFILE; bash's ! rules (quoting, $( ), [!], stop characters, comments, histchars, unknown modifiers, tokenizing, ?str? word); stifling and history -c numbering; multi-line history files with times; interactive shells edit input that is not a terminal"
- Revert "! expansion only while history is on; a line that goes on with a quoted string starts in it; here-document bodies are left alone at the prompt too"
- Revert "jobs: fg/bg on jobs without job control, %job as a command, wait on procsubs, BASH_TRAPSIG, lost coproc fds"
- Revert "Pipelines, exec failures and scripts without #!, as bash"
- Revert "Traps: declare -ft functions keep DEBUG/RETURN, return in a function a trap calls, ++ tracing; bare exec redirections undone on failure"
- Revert "declare/readonly: bash's errors for read-only variables"
- Revert "getopts unbinds a read-only OPTARG; "${x+\b}" keeps the backslash"
- Revert "BASH_XTRACEFD: set -x writes to the descriptor it names"
- Revert "${v/pat/rep}: an empty value is replaced when a pattern with * matches it"
- Revert "arith: subscripts as bash expands them; no evaluation in a branch not taken"
- Revert "varenv: locals of the temporary environment, declare -g under a local, unset locals"
- Revert "Redirections of a builtin or function are expanded before its assignments"
- Revert "A syntax error in name=(...) drops only its line of a script"
- specification of how bash prints parsed commands
- the gap before then/do after a here-document, in each layout
- the background function job runs its function, so it stays running
- redirections after a here-document bring the semicolon back
- words as written in substring and identifier errors
- here-documents in --pretty-print compound commands
- exported function text after here-documents in conditions
- compat scripts for the command printer spec (bash 5.3 output)
- fix cross references; test -- on a non-variable
- compat scripts for the arithmetic specification
- specification of shell arithmetic, from observing bash 5.3
- test_spec scripts for test, [ and [[ ]]
- specification of test, [ and [[ ]] from observed bash behaviour
- drop the descriptions and long texts taken from bash
- Remove code derived from bash's sources: arithmetic, test, printing
- Revert "BASH_ARGC and BASH_ARGV outside extdebug, as bash fills them"
- Revert "ls: --color as GNU ls 9.11, LS_COLORS or the built-in defaults"
- Revert "sort: --debug as GNU sort, and keys found as GNU's begfield/limfield"
- sed tests: no second close of the input pipe
- the restricted BASH_CMDS check uses the host's PATH
- words as written in errors, before temporary assignments
- GLOBSORT, and a [ with a / before its ] is not a pattern
- extglob and leading dots, unclosed [ in groups, GLOBIGNORE colons
- globstar after patterns, as bash
- a subscript at a command's start runs to its ], `! !`
- errors on the end line, quoted names, declare -f in POSIX mode
- unquoted $@ with a non-blank IFS, ${IFS:=-}, "${a[@]:+x}"
- here-document limit, end-of-input continuation line
- BASH_ALIASES names, digits ending an alias, redirect targets
- $@ in ${x-word} with IFS set, ${x?}, ${!?}, $'...' quirks
- Compound-assignment errors, arith for errors, =~ brackets, [:ascii:]
- ${x-word} in here-documents follows double-quote rules
- single-quoted spans of "${x-word}" and bad here-doc bodies
- backquote continuations and lines, ${ } empty, EOF) in $(...)
- the word of "${x-word}" follows double-quote rules
- cmp, comm, paste, tac, install, mkfifo, nproc, printenv, tty, hostname, whoami, logname, sync
- grep -P: a Perl mode in the regex engine
- --debug as GNU sort, and keys found as GNU's begfield/limfield
- --color as GNU ls 9.11, LS_COLORS or the built-in defaults
- BASH_ARGC and BASH_ARGV outside extdebug, as bash fills them
- A syntax error in name=(...) drops only its line of a script
- Redirections of a builtin or function are expanded before its assignments
- locals of the temporary environment, declare -g under a local, unset locals
- subscripts as bash expands them; no evaluation in a branch not taken
- an empty value is replaced when a pattern with * matches it
- set -x writes to the descriptor it names
- getopts unbinds a read-only OPTARG; "${x+\b}" keeps the backslash
- bash's errors for read-only variables
- declare -ft functions keep DEBUG/RETURN, return in a function a trap calls, ++ tracing; bare exec redirections undone on failure
- pty tests wait for the state they check, not for time
- Pipelines, exec failures and scripts without #!, as bash
- fg/bg on jobs without job control, %job as a command, wait on procsubs, BASH_TRAPSIG, lost coproc fds
- ! expansion only while history is on; a line that goes on with a quoted string starts in it; here-document bodies are left alone at the prompt too
- scripts read a line at a time once history or ! expansion is on (expanded, recorded); set -o history reads HISTFILE; bash's ! rules (quoting, $( ), [!], stop characters, comments, histchars, unknown modifiers, tokenizing, ?str? word); stifling and history -c numbering; multi-line history files with times; interactive shells edit input that is not a terminal
- reserved words in bash's order, every help topic and shopt name, commands as bash orders them, a fallback applet only when no other command has its name
- Debug traps: no RETURN trap for a function the DEBUG trap calls, a sourced file runs without DEBUG unless set -T; backquotes count lines from where they are
- --pretty-print, -D/--dump-strings, --dump-po-strings, --debugger, --debug, --verbose, --restricted; set -v ends the last line
- \v and \V give the bash version (now 5.3), POSIX mode's ! is the history number; ${var/*/x} replaces an empty value
- Restricted shell (-r, rbash, set -r) with bash's restrictions and messages; ~N/~+N/~-N; dirs -v N; BASH_CMDS/BASH_ALIASES assignments; enable -f/-d as bash
- pids under 5 digits are padded in signal reports
- no directory sizes, link counts or readdir order
- 28 of bash's 75 suite tests pass after the rebase
- bash-suite.sh runs each test in a bwrap sandbox; . reads a pipe once
- ${ list; }: its } ends it whatever follows; let --; more tests
- BASH_ARGV0 from the environment, scripts found in PATH, ${!-word}
- Binary scripts and sourced files refused as bash does; . of a directory
- Prefix assignments see each other; for/select names checked at run time; type fixes
- FUNCNEST; "$x$@" with no parameters; more export -f tests
- Expansion fixes from bash's new-exp tests
- Fixes from bash's test suite: getopts state, assignment-word tildes, set quoting
- run bash's own test suite under azsh
- export -f, lastpipe and the readline functions are done
- vi mode: the first entry to command mode starts the undo list
- downcase-word lowercases; shell words follow quotes; late redraw
- a closed $( ) or backquote stays in its word
- newlines in quotes and here-documents stay when lines are joined
- Redraw on SIGWINCH; leave flow control to the terminal
- Command-name completion: bash's command position, apkg listing tested
- bash's texts for bind, history, fc, complete, compgen, compopt
- skip-completed-text, completion-map-case, menu-complete-display-prefix
- spell-correct-word, dabbrev-expand, dynamic-complete-history, shell-expand-line and more readline functions
- Bracketed paste, show-mode-in-prompt, \M- notation, READLINE_POINT/MARK
- Completion listings as readline; glob-complete-word, glob-expand-word, glob-list-expansions
- complete/compgen/compopt, history and fc as bash 5.3
- After the rebase: kill -x -l lists again, subshell redirection lines
- Functions hide special builtins outside POSIX mode, as bash
- A simple command's line is where its first word ends, as bash
- declare -f of here-documents and word forms
- read reports read errors, . a directory, as bash
- ${ list; } and ${| list; }: bash 5.3's function substitutions
- Tildes in arguments written as assignments, as bash
- jobs shows compound commands in bash's layout
- Parser corner cases as bash -n
- test and [[ ]] as bash: test.c's grammar, [[ ]] operands and errors
- Patterns as bash: extglob off is a syntax error, collating names, GLOBIGNORE
- Special builtin errors as bash, in and out of POSIX mode
- POSIX mode as bash: the options it sets, POSIXLY_CORRECT, and its parsing
- Redirection errors of compound commands on the redirections' line
- Parse errors as bash: [[ ]] checked when read, EOF lines, here-documents at EOF
- Builtin errors as bash: write errors, usage lines, source -p, dirs, return/exit
- declare -f prints functions as bash does: words as written, comsubs laid out again
- PATH passed to other programs has the @/ entries turned back into directories
- the full list of fallback applets
- uname -p/-i from /proc/cpuinfo, as the host's GNU uname
- new du, df, expr and od, as GNU coreutils
- find -printf/-ls/-regex/-newerXY/-user/... ; mktemp, sleep, id as GNU
- wc, sort, uniq, cut, tr, seq, tee, basename, dirname, readlink, realpath, stat as GNU
- grep as GNU grep 3: -r order, context groups, binary files, all options
- sed w/W/e/F/R/v, the M flag, -i with backups, streaming input
- date -d as GNU's parse_datetime, all date conversions and options
- ls as GNU: -L with dangling links, formats, sorts, quoting styles
- xargs as GNU: size limits, -P, -L/-I/-E/-d/-a/-p/-x, exit statuses
- tail -f/-F/--pid on any number of files, head/tail/cat GNU options
- env options and command lookup with PATH unset; printf keeps output/error order
- GNU-style option parsing and messages for mkdir, rmdir, rm, cp, mv, ln, touch, chmod
- $- shows s when commands come from standard input; [[ ]] and (( )) set PIPESTATUS
- wait -n and job specs: bash's statuses and messages
- SIGCHLD trap: once per child that ended, also those a wait reaps
- Jobs killed by signals reported as bash does; the last command of -c or a subshell replaces it
- Coprocs as bash: descriptors under 64, close-on-exec, gone once reaped; ambiguous job specs
- Stopped jobs: kill shows them again, wait warns, CONT runs them
- trap, ulimit and job builtins: bash 5.3's options, operands and errors
- Jobs and traps parity: lastpipe, set -m without a tty, BASH_SUBSHELL, kill, RETURN/EXIT traps, logout order
- "${a[@]+word}" of an empty array or $@ is no word, as bash
- Namerefs in a circle: bash's warning, no value, assignments fail, unset removes the name
- Read-only computed variables refuse assignments; BASH_SUBSHELL can be assigned
- set quotes values as bash: ~ and # only where they would expand or comment
- export and readonly: no subscripts, messages as bash; export -n of an unset name creates nothing; a nameref's subscript is evaluated when used
- %#q and %#Q quote as ${v@Q}, %#a keeps its point, bare . precision for %Q, line-buffered output before errors
- errors after || and && are not lost; no negative exponent error when not evaluated
- Invalid UTF-8 in declare -p, set and printf %q is quoted as bash
- printf output order and escapes, nameref and declare errors as bash
- set -x traces a declaration builtin's array assignments as bash
- $'...' decodes \u, \U and \cX and stops at NUL; unknown @ operators as bash
- printf -v into elements, printf integer ranges, local -p, local -, startup variables
- export -f, function import, and arithmetic ported from bash's expr.c
- what round 2 brought (vi mode, bind, traps, errors)
- the tests/compat harness and the real-world scripts checked
- set -n takes effect at once, not from the next line read
- shopt -o reads the set -o options as they are
- SHELL, when unset, is the user's login shell from /etc/passwd, as bash
- --posix turns POSIX mode on; set -o posix sets POSIXLY_CORRECT
- declare -f lays functions out as bash does
- COMP_WORDBREAKS has bash's default value in every shell
- compgen -W splits the word list at $IFS before expanding it, as bash
- the autoconf M4sh prologue and config.status idioms
- set -x shows array assignments as written, as bash
- set -eu in -c exits 1
- bash -c exits 1, not 127, on a fatal expansion error under set -e
- Command substitutions do not inherit set -e (unless inherit_errexit or POSIX mode)
- a {name} not followed by a redirection operator is left as a word
- sourcing, BASH_SOURCE, caller, $(< file), {fd} redirections
- set and declare with no arguments list function definitions, as bash
- BASH_SOURCE names where functions are defined; . pushes a source frame
- ${x-word}, ${x+word}: the word is split and tilde-expanded
- $(< file) reads the file; a command made only of a substitution takes its status
- Redirections {name}>file: the shell picks a descriptor and names it
- set -x: PS4 is expanded, levels of eval/source/substitution, compound commands
- IFS separators with whitespace around them; one trailing separator dropped
- BASH_SUBSHELL; umask -S, -p and symbolic modes
- $((cmd) ) and ((cmd) ) that are not arithmetic parse as subshells, as in bash
- [[ ]] integer comparisons evaluate their operands as arithmetic
- PS1 and PS2 get their defaults only in interactive shells
- declare -f prints text that re-parses to the same function
- empty values print as name=; POSIX mode uses no $'...' quoting
- $? survives into assignments and the right side of || and &&
- ERR, DEBUG and RETURN traps count $LINENO from the current line
- eval/let name=(...) words; here-document line continuations
- differential harness of real-world idioms against bash
- ask for a stopped job's status instead of racing the notice
- Line editor waits with wait_for_input: set -b reports and traps at the prompt
- History expansion leaves $! and ${!name} alone, as bash does
- Ctrl-C traps over the line, bind -x in place, history files as bash
- Line editor on readline keymaps: vi mode, bind, inputrc
- LINENO of compound commands and functions in traps; declare -F; BASH_SUBSHELL
- Jobs, signals and traps: bash's job rules, DEBUG/ERR everywhere, race-free wait, set -b
- Grammar leftovers: aliases in backquotes, time (...) 2>x, pushd, $[ ], alias lines
- x87 long double floats, as bash's strtold and glibc print them
- ls options and local-time dates, and 30 new fallback utilities
- declare -c, unvalued arrays, source frames, scoped unset, localvar shopts
- set -u names an unset element with its subscript, as bash
- POSIX mode: a function cannot be named after a special builtin
- Assignments before special builtins are temporary outside POSIX mode
- Errors bash reports with report_error end a set -e shell
- error messages and semantics against bash
- command_not_found_handle, exec failures as bash
- set -k, set +B, set +h; $x{a,b} expands as bash
- Bash's error semantics: abandon the command line, or end the shell
- Error messages as bash: name: line N:, syntax errors per input, -O/+O options
- Fix a host-dependent time test; document round 1 features
- coproc and DIRSTACK arrays, caller, hash hit counts; reconcile with shopt/jobs/editor
- Grammar additions and the remaining builtins
- no doc link to a private item
- Arrays, attributes, declare and the full set of ${...} operators
- Set up job control before startup files; use the job table in \j
- Test the line editor on a pseudo-terminal
- keep typed directories as typed, break words at = and :
- Add line editing, history, programmable completion and startup files
- render process substitutions
- Trim prefixes and suffixes in one pass; add Pattern::find
- Add differential tests for patterns, braces, regex, procsub and shopt
- Add shopt, extglob/globstar patterns, brace expansion, POSIX regex =~ and process substitution
- compound commands keep their last pipeline's; keep later pending signals
- Warn of stopped jobs at end of file too; exec a lone background command
- Run the EXIT trap on fatal signals, hang up jobs on SIGHUP; add job tests
- Add job control, signal traps, and process builtins
- Add integration tests driving the azsh binary

### Added

- Initial scaffold: parser, executor, builtins, `PATH` rewrite to
  `@/bin:@/sbin` with lookup through apkg's ioctl protocol, and fallback
  applets.
