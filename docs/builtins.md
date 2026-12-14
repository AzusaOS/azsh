# azsh builtins

<!-- Generated from src/help.rs: edit the texts there, then run
`AZSH_REGEN_DOCS=1 cargo test --test docs` to rewrite this file. -->

The commands built into azsh, as `help` describes them. In a
synopsis, `[x]` is optional and `x ...` may be repeated.

| Builtin | What it does |
| --- | --- |
| `.` | Run the commands of a file in the current shell. |
| `:` | Do nothing, successfully. |
| `[` | Check a condition, like `test`, with a closing `]`. |
| `alias` | Define or show aliases. |
| `bg` | Resume stopped jobs in the background. |
| `bind` | Show or change the key bindings and settings of the line editor. |
| `break` | Leave a for, while, until or select loop. |
| `builtin` | Run a builtin, bypassing functions of the same name. |
| `caller` | Tell where the current function or sourced file was called from. |
| `cd` | Change the current directory. |
| `command` | Run a command without looking up functions, or tell what it is. |
| `compgen` | Print the completions that options would give for a word. |
| `complete` | Say how Tab completes the arguments of commands. |
| `compopt` | Change the completion options of a command, or of the running completion. |
| `continue` | Go on to the next turn of a for, while, until or select loop. |
| `declare` | Set variables and their attributes, or show them. |
| `dirs` | Show the directory stack. |
| `disown` | Forget jobs, so the shell no longer tracks or signals them. |
| `echo` | Print the arguments. |
| `enable` | Turn builtins off and on, or list them. |
| `eval` | Join the arguments into a command line and run it. |
| `exec` | Replace the shell with a command, or redirect the shell's own descriptors. |
| `exit` | Leave the shell. |
| `export` | Pass variables to the commands the shell runs. |
| `false` | Fail, doing nothing. |
| `fc` | List, edit and rerun commands from the history. |
| `fg` | Bring a job to the foreground. |
| `getopts` | Read the options of a script or function, one at a time. |
| `hash` | Remember or forget where commands are found. |
| `help` | Describe the builtins. |
| `history` | Show or change the command history. |
| `jobs` | List the jobs. |
| `kill` | Send a signal to processes or jobs. |
| `let` | Do integer arithmetic, mostly on variables. |
| `local` | Create variables local to a function. |
| `logout` | Exit, for login shells only. |
| `mapfile` | Read lines into an array. |
| `popd` | Take a directory off the directory stack. |
| `printf` | Print the arguments under the control of a format. |
| `pushd` | Change directory, saving the current one on the directory stack. |
| `pwd` | Print the current directory. |
| `read` | Read a line and split it into variables. |
| `readarray` | Read lines into an array (another name of mapfile). |
| `readonly` | Make variables or functions read-only. |
| `return` | Leave a function or a sourced file. |
| `set` | Set the shell options or the positional parameters. |
| `shift` | Drop the first positional parameters. |
| `shopt` | Set or show the shell's optional behaviours. |
| `source` | Run the commands of a file in the current shell (same as `.`). |
| `suspend` | Stop the shell until it gets SIGCONT. |
| `test` | Check a condition on strings, numbers or files. |
| `time` | Run a pipeline and report how long it took. |
| `times` | Print the CPU time the shell and its children used. |
| `trap` | Run commands when the shell gets a signal or other events. |
| `true` | Succeed, doing nothing. |
| `type` | Tell what each name would run as a command. |
| `typeset` | Set variables and their attributes (another name of declare). |
| `ulimit` | Show or set the resource limits of the shell and its children. |
| `umask` | Show or set the file creation mask. |
| `unalias` | Remove aliases. |
| `unset` | Remove variables or functions. |
| `wait` | Wait for background jobs to end. |

## `.`

Run the commands of a file in the current shell.

```
. [-p path] filename [arguments]
```

Reads FILENAME and runs its commands in the current shell, not in a child: the variables, functions and options it sets stay set afterwards. A `return` in the file ends it early.

A FILENAME without a slash is looked for in the directories of `PATH` when the `sourcepath` shell option is on (the default), then in the current directory unless the shell is in POSIX mode. The file does not need to be executable.

With ARGUMENTS, the positional parameters are set to them while the file runs, and restored after it.

**Options**

- `-p PATH`: Look for FILENAME in the directories of PATH (separated by colons) instead of `PATH`.

**Operands**

- `filename`: The file to read.
- `arguments`: The positional parameters for the file.

**Exit status**

The status of the last command the file ran, 0 when it ran none. 1 when the file cannot be found or read, 2 for a usage error.

## `:`

Do nothing, successfully.

```
: [arguments]
```

Expands its arguments and ignores them. Handy where the syntax wants a command, or to run expansions only for their side effects, as in `: ${VAR:=default}`.

**Operands**

- `arguments`: Expanded, then ignored.

**Exit status**

Always 0.

## `[`

Check a condition, like `test`, with a closing `]`.

```
[ arg... ]
```

Checks the condition its arguments spell out and answers through the exit status alone: success when it holds, failure when it does not. Every operator and every operand is an argument of its own. The operands below list the conditions and when each one holds.

How the arguments are read depends on how many there are: with one, the test is whether it is not empty; with two or three, a unary or binary operator is looked for first, so `test -f` and `test = = =` do what one would hope. `!` has the highest precedence, then `-a`, then `-o`.

Files given as `/dev/fd/N` name the shell's descriptor N.

**Operands**

- `WORD`: A word on its own: it has at least one character.
- `-n WORD`: WORD has at least one character.
- `-z WORD`: WORD has no characters at all.
- `A = B, A == B`: A and B are the same string.
- `A != B`: A and B are different strings.
- `A < B, A > B`: A comes before (after) B in byte order. Quote the operator, or the shell takes it for a redirection.
- `X -eq Y`: X and Y compared as integers. The other comparisons: `-ne` (not equal), `-lt` (less), `-le` (at most), `-gt` (greater), `-ge` (at least).
- `-e PATH`: Something exists at PATH (`-a PATH` is an older spelling).
- `-f PATH`: PATH leads to a plain file.
- `-d PATH`: PATH leads to a directory.
- `-h PATH, -L PATH`: PATH itself is a symbolic link.
- `-b PATH, -c PATH`: PATH is a block (character) device node.
- `-p PATH`: PATH is a FIFO.
- `-S PATH`: PATH is a socket.
- `-s PATH`: PATH has a size above zero.
- `-r, -w, -x PATH`: The shell may read, write or execute (for a directory: search) PATH.
- `-u, -g, -k PATH`: PATH carries the setuid, setgid or sticky mode bit.
- `-O, -G PATH`: PATH belongs to the shell's effective user (group).
- `-N PATH`: PATH's modification time is later than its access time.
- `-t FD`: Descriptor FD is a terminal.
- `P -nt Q`: P's modification time is later than Q's, or only P exists.
- `P -ot Q`: The other way round: Q is the newer one, or only Q exists.
- `P -ef Q`: P and Q lead to one file: same device, same inode.
- `-o NAME`: The `set -o` option NAME is on.
- `-v NAME`: Variable NAME, or the array element `NAME[KEY]`, has a value.
- `-R NAME`: NAME is a nameref variable.
- `! E`: Inverts E.
- `( E )`: Groups E, to override precedence.
- `E1 -a E2`: Both E1 and E2 hold.
- `E1 -o E2`: At least one of E1 and E2 holds.

**Exit status**

0 if the expression is true, 1 if it is false, 2 if it is not a valid expression.

## `alias`

Define or show aliases.

```
alias [-p] [name[=value] ... ]
```

With `NAME=VALUE`, makes NAME an alias for VALUE: when NAME is the first word of a simple command, VALUE replaces it before the command is parsed. If VALUE ends with a blank, the next word is checked for an alias too.

With a NAME alone, shows that alias. With no operand, shows every alias, in a form that can be read back as input.

Aliases are expanded in interactive shells, and in scripts once `shopt -s expand_aliases` is on.

**Options**

- `-p`: Show every alias as an `alias` command, before handling the operands.

**Operands**

- `name=value`: Define alias NAME.
- `name`: Show alias NAME.

**Exit status**

0, or 1 if some NAME is not an alias. 2 for an invalid option.

## `bg`

Resume stopped jobs in the background.

```
bg [job_spec ...]
```

Lets each job continue, in the background, as if it had been started with `&`. With no JOB_SPEC, the current job.

Job control must be on (`set -m`, the default in interactive shells).

**Operands**

- `job_spec`: A job: `%N` (its number), `%+` or `%%` (the current one), `%-` (the previous one), `%STRING` (the one whose command starts with STRING), `%?STRING` (the one whose command contains it).

**Exit status**

0, or 1 if job control is off or a job cannot be found or resumed.

## `bind`

Show or change the key bindings and settings of the line editor.

```
bind [-lpsvPSVX] [-m keymap] [-f filename] [-q name] [-u name] [-r keyseq] [-x keyseq:shell-command] [keyseq:readline-function or readline-command]
```

Without options, each operand is a line as an inputrc file would have it: `"KEYSEQ": FUNCTION` binds a key sequence to an editing function, `"KEYSEQ": "TEXT"` makes it type TEXT, and `set VARIABLE VALUE` changes a setting. Quote the whole line so it stays one argument:

```
bind '"\C-t": transpose-words'
```

The listing options print the current state; the upper-case ones print it in inputrc form, ready to be read back.

**Options**

- `-m KEYMAP`: Work on KEYMAP (emacs, vi, vi-insert, vi-command...) instead of the current one.
- `-l`: List the names of the editing functions.
- `-p`: List the functions and their bindings, in inputrc form.
- `-P`: List the functions and the keys bound to them.
- `-s`: List the key sequences that type text, in inputrc form.
- `-S`: List the key sequences that type text, and the text.
- `-v`: List the settings, in inputrc form.
- `-V`: List the settings and their values.
- `-X`: List the key sequences bound to shell commands with `-x`, in a form `bind` reads back.
- `-f FILE`: Read bindings from FILE.
- `-q FUNCTION`: Tell which keys run FUNCTION.
- `-u FUNCTION`: Remove every binding of FUNCTION.
- `-r KEYSEQ`: Unbind KEYSEQ: typing it does nothing special any more.
- `-x KEYSEQ:COMMAND`: Run the shell command COMMAND when KEYSEQ is typed. COMMAND sees the line in `READLINE_LINE` and the cursor in `READLINE_POINT`, and may change both.

**Operands**

- `binding`: A key binding or setting, as in an inputrc file.

**Exit status**

0, or 1 for an unknown function, a bad binding or an unreadable file. 2 for a usage error.

## `break`

Leave a for, while, until or select loop.

```
break [n]
```

Ends the innermost enclosing loop, and the shell goes on after its `done`. With N, ends N nested loops at once; a larger N than there are loops ends them all.

**Operands**

- `n`: How many loops to leave, at least 1 (default 1).

**Exit status**

A zero or negative count exits all enclosing loops with status 1. A nonnumeric count fails with status 2. Outside a loop, `break` does nothing and succeeds.

## `builtin`

Run a builtin, bypassing functions of the same name.

```
builtin [shell-builtin [arg ...]]
```

Runs SHELL-BUILTIN with ARGs even if a function has the same name: a function named `cd` can call `builtin cd` to do the real work.

**Operands**

- `shell-builtin`: The builtin to run.
- `arg`: Its arguments.

**Exit status**

That of the builtin; 1 if SHELL-BUILTIN is not one (or was turned off with `enable -n`). 0 with no operand.

## `caller`

Tell where the current function or sourced file was called from.

```
caller [expr]
```

Without EXPR, prints the line number and the file of the current call. With EXPR, prints the line, the function name and the file of the call EXPR frames up the stack: 0 is the current one, 1 its caller, and so on. A loop over increasing values gives a stack trace.

**Operands**

- `expr`: How many frames to go up, from 0.

**Exit status**

0, or 1 outside of any function or sourced file, or when EXPR goes past the top of the stack. 2 if EXPR is not a number.

## `cd`

Change the current directory.

```
cd [-L|[-P [-e]]] [-@] [dir]
```

Makes DIR the current directory, and updates `PWD` and `OLDPWD`. With no DIR, goes to `HOME`; `cd -` goes back to `OLDPWD` and prints it.

A relative DIR that does not start with `.` or `..` is looked for in each directory of `CDPATH` first; when it is found there through a non-empty entry, the new directory is printed.

By default (`-L`), symbolic links are kept in the path: `..` removes the last component of `PWD` rather than going to the real parent.

**Options**

- `-L`: Follow `..` in the logical path, keeping symbolic links (the default).
- `-P`: Resolve symbolic links: `PWD` becomes the physical path. The default when `set -o physical` is on.
- `-e`: Accepted with `-P` for compatibility; azsh ignores it.
- `-@`: Accepted for compatibility; has no effect.

**Operands**

- `dir`: The new directory, or `-` for the previous one.

**Exit status**

0 if the directory changed, 1 if not (or if `HOME` or `OLDPWD` is needed and unset). 2 for an invalid option or too many operands.

## `command`

Run a command without looking up functions, or tell what it is.

```
command [-pVv] command [arg ...]
```

Runs COMMAND with ARGs as a builtin or a program, skipping any function or alias of that name. A special builtin run this way loses its special properties: an error in it does not end the shell.

With `-v` or `-V`, runs nothing and tells instead how COMMAND would be found.

**Options**

- `-p`: Search a default `PATH` that finds the standard utilities, instead of the current one.
- `-v`: Print how the shell would find COMMAND: the path of a program, or the word itself for a builtin, function or keyword, or the definition of an alias.
- `-V`: Same, as a sentence (`cd is a shell builtin`).

**Operands**

- `command`: The command to run or describe.
- `arg`: Its arguments.

**Exit status**

That of COMMAND, 127 if it cannot be found, 126 if it cannot be run. With `-v` or `-V`: 0 if COMMAND was found, 1 if not.

## `compgen`

Print the completions that options would give for a word.

```
compgen [-V varname] [-abcdefgjksuv] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [word]
```

Makes the list of words the options describe, as `complete` would for a command, keeps those that start with WORD, and prints them one per line. It is meant for completion functions, and handy to try out a completion setting.

**Options**

- `-V NAME`: Put the words in the indexed array NAME instead of printing them.
- `-o OPTION`: Set a completion option: `bashdefault` (fall back to the shell's own completion), `default` (fall back to file names), `dirnames` (fall back to directory names), `filenames` (the words are file names: quote them, add `/` to directories), `fullquote`, `noquote`, `nosort`, `nospace` (add no space after a word), `plusdirs` (add directory names).
- `-A ACTION`: Add the words of ACTION: `alias`, `arrayvar`, `binding`, `builtin`, `command`, `directory`, `disabled`, `enabled`, `export`, `file`, `function`, `group`, `helptopic`, `hostname`, `job`, `keyword`, `running`, `service`, `setopt`, `shopt`, `signal`, `stopped`, `user` or `variable`.
- `-a`: Same as `-A alias`; likewise `-b` builtin, `-c` command, `-d` directory, `-e` export, `-f` file, `-g` group, `-j` job, `-k` keyword, `-s` service, `-u` user, `-v` variable.
- `-G GLOB`: Add the file names that match GLOB.
- `-W WORDS`: Add the words of WORDS, split on `IFS` after expansion.
- `-F FUNCTION`: Call shell function FUNCTION with the command name, the word and the word before it; it leaves its words in the `COMPREPLY` array. It also sees `COMP_WORDS`, `COMP_CWORD`, `COMP_LINE` and `COMP_POINT`.
- `-C COMMAND`: Run COMMAND like `-F`; each line of its output is a word.
- `-X PATTERN`: Remove the words that match PATTERN; with a leading `!`, keep only them.
- `-P PREFIX`: Put PREFIX before each word.
- `-S SUFFIX`: Put SUFFIX after each word.

**Operands**

- `word`: Keep only the words that start with it; with none, keep them all.

**Exit status**

0 if some word was produced, 1 if none was. 2 for a usage error.

## `complete`

Say how Tab completes the arguments of commands.

```
complete [-abcdefgjksuv] [-pr] [-DEI] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [name ...]
```

Stores, for each NAME, how the line editor completes the arguments of the command NAME: the options describe the words to offer, as for `compgen`.

With no option and no NAME, or with `-p`, prints the settings as `complete` commands.

**Options**

- `-p`: Print the settings of each NAME, or of all.
- `-r`: Remove the settings of each NAME, or of all.
- `-D`: Set the default completion, for commands that have none.
- `-E`: Set the completion of an empty line.
- `-I`: Set the completion of the first word (the command name).
- `-o OPTION`: Set a completion option: `bashdefault` (fall back to the shell's own completion), `default` (fall back to file names), `dirnames` (fall back to directory names), `filenames` (the words are file names: quote them, add `/` to directories), `fullquote`, `noquote`, `nosort`, `nospace` (add no space after a word), `plusdirs` (add directory names).
- `-A ACTION`: Add the words of ACTION: `alias`, `arrayvar`, `binding`, `builtin`, `command`, `directory`, `disabled`, `enabled`, `export`, `file`, `function`, `group`, `helptopic`, `hostname`, `job`, `keyword`, `running`, `service`, `setopt`, `shopt`, `signal`, `stopped`, `user` or `variable`.
- `-a`: Same as `-A alias`; likewise `-b` builtin, `-c` command, `-d` directory, `-e` export, `-f` file, `-g` group, `-j` job, `-k` keyword, `-s` service, `-u` user, `-v` variable.
- `-G GLOB`: Add the file names that match GLOB.
- `-W WORDS`: Add the words of WORDS, split on `IFS` after expansion.
- `-F FUNCTION`: Call shell function FUNCTION with the command name, the word and the word before it; it leaves its words in the `COMPREPLY` array. It also sees `COMP_WORDS`, `COMP_CWORD`, `COMP_LINE` and `COMP_POINT`.
- `-C COMMAND`: Run COMMAND like `-F`; each line of its output is a word.
- `-X PATTERN`: Remove the words that match PATTERN; with a leading `!`, keep only them.
- `-P PREFIX`: Put PREFIX before each word.
- `-S SUFFIX`: Put SUFFIX after each word.

**Operands**

- `name`: A command name, or a path.

**Exit status**

0, or 1 when `-p` or `-r` finds no setting for a NAME. 2 for a usage error.

## `compopt`

Change the completion options of a command, or of the running completion.

```
compopt [-o|+o option] [-DEI] [name ...]
```

Turns completion options (those of `complete -o`) on or off for each NAME. Without NAME, works on the completion being computed, so a completion function can change how its words are shown. With no `-o` or `+o`, prints the options.

**Options**

- `-o OPTION`: Turn OPTION on.
- `+o OPTION`: Turn OPTION off.
- `-D`: Work on the default completion.
- `-E`: Work on the completion of an empty line.
- `-I`: Work on the completion of the first word.

**Operands**

- `name`: A command that has a completion setting.

**Exit status**

0, or 1 if a NAME has no completion setting, or there is none running. 2 for a usage error.

## `continue`

Go on to the next turn of a for, while, until or select loop.

```
continue [n]
```

Skips the rest of the body of the innermost loop and starts its next turn (a `while` or `until` loop tests its condition again). With N, does so for the Nth enclosing loop, leaving the inner ones.

**Operands**

- `n`: Which loop, counted outwards from 1 (default 1).

**Exit status**

A zero or negative count exits all enclosing loops with status 1. A nonnumeric count fails with status 2. Outside a loop, `continue` does nothing and succeeds.

## `declare`

Set variables and their attributes, or show them.

```
declare [-aAfFgiIlnrtux] [name[=value] ...] or declare -p [-aAfFilnrtux] [name ...]
```

Each NAME becomes a variable with the attributes the options ask for. A value can be given at the same time, `NAME=VALUE`, or for an array a list, `NAME=(...)`.

An option with `+` instead of `-` takes the attribute away (except that read-only stays). Inside a function, the variables are local to it unless `-g` is given.

With no NAME, lists the variables with the attributes given, or all variables and their values.

**Options**

- `-p`: Print each NAME (or every variable) as a `declare` command that recreates it.
- `-f`: Work on functions: print their definitions, or set their attributes.
- `-F`: Print only the names of functions.
- `-g`: Create or change global variables, even inside a function.
- `-a`: Make each NAME an indexed array.
- `-A`: Make each NAME an associative array.
- `-i`: Give the integer attribute: values assigned are evaluated as arithmetic.
- `-l`: Turn the value to lower case on each assignment.
- `-u`: Turn the value to upper case on each assignment.
- `-c`: Capitalize the value on each assignment.
- `-n`: Make NAME a reference: using it uses the variable named by its value.
- `-r`: Make NAME read-only.
- `-x`: Export NAME to the commands the shell runs.
- `-t`: Give the trace attribute: a function inherits the `DEBUG` and `RETURN` traps.
- `-I`: For a new local variable: start with the value and attributes of the variable of that name outside the function.

**Operands**

- `name[=value]`: A variable to declare, and its value.

**Exit status**

0, or 1 when an assignment fails (a read-only variable, an invalid name) or `-f`/`-p` finds no such NAME. 2 for an invalid option.

## `dirs`

Show the directory stack.

```
dirs [-clpv] [+N] [-N]
```

Prints the directory stack that `pushd` and `popd` manage, on one line: the current directory first, then the saved ones. The home directory shows as `~`.

**Options**

- `-c`: Empty the stack (the current directory stays).
- `-l`: Print full paths, without `~`.
- `-p`: Print one entry per line.
- `-v`: Print one entry per line, with its position.

**Operands**

- `+N`: Print only entry N, counting from 0 at the left.
- `-N`: Print only entry N, counting from 0 at the right.

**Exit status**

0, or 1 if N is past the end of the stack. 2 for an invalid option.

## `disown`

Forget jobs, so the shell no longer tracks or signals them.

```
disown [-h] [-ar] [jobspec ... | pid ...]
```

Takes each job out of the job table: it keeps running, but `jobs` no longer shows it and the shell does not send it `SIGHUP` when it exits. With no operand, the current job.

**Options**

- `-h`: Keep the jobs in the table, only mark them to not get `SIGHUP`.
- `-a`: With no operand: all jobs.
- `-r`: Only the running jobs.

**Operands**

- `jobspec`: A job, as `%N` and the forms `bg` takes.
- `pid`: The process id of a job.

**Exit status**

0, or 1 if a job cannot be found. 2 for an invalid option.

## `echo`

Print the arguments.

```
echo [-neE] [arg ...]
```

Writes its arguments to standard output, separated by spaces and followed by a newline. Only arguments made of the option letters below are options; anything else, `--` included, is printed.

With `-e` (or the `xpg_echo` shell option), these escapes are replaced:

```
\a  bell             \b  backspace      \c  stop all output
\e  escape           \f  form feed      \n  newline
\r  carriage return  \t  tab            \v  vertical tab
\\  backslash        \0NNN  octal byte  \xHH  hexadecimal byte
\uHHHH, \UHHHHHHHH  the character with that code point
```

**Options**

- `-n`: Do not print the final newline.
- `-e`: Replace the escapes.
- `-E`: Do not replace the escapes (the default).

**Operands**

- `arg`: The words to print.

**Exit status**

0, or 1 if writing fails.

## `enable`

Turn builtins off and on, or list them.

```
enable [-a] [-dnps] [-f filename] [name ...]
```

A builtin turned off with `-n` is no longer found as a command, so a program of the same name in `PATH` runs instead. `enable NAME` turns it back on.

With no NAME, lists the builtins that are on (with `-n`, those that are off), as `enable` commands.

azsh cannot load builtins from files: `-f` and `-d` report an error.

**Options**

- `-n`: Turn each NAME off, or list those that are off.
- `-a`: List all builtins, on or off.
- `-p`: List (the default when there is no NAME).
- `-s`: List only the special builtins.
- `-f FILE`: Load builtins from FILE: not available.
- `-d`: Remove a loaded builtin: not available.

**Operands**

- `name`: A builtin.

**Exit status**

0, or 1 if a NAME is not a builtin. 2 for an invalid option, `-f` or `-d`.

## `eval`

Join the arguments into a command line and run it.

```
eval [arg ...]
```

Joins its arguments with spaces and runs the result as shell input, in the current shell: it is parsed and expanded again. That is the way to run a command built in a variable that holds quotes, redirections or several commands.

**Operands**

- `arg`: The pieces of the command.

**Exit status**

That of the commands run; 0 if there are none. 2 for a syntax error.

## `exec`

Replace the shell with a command, or redirect the shell's own descriptors.

```
exec [-cl] [-a name] [command [argument ...]] [redirection ...]
```

With COMMAND, runs it in place of the shell: the shell process becomes COMMAND, and nothing after `exec` runs. COMMAND is looked for in `PATH`; functions and builtins do not count.

With only redirections, applies them to the shell itself, for good: `exec 3<file` opens descriptor 3, `exec >log` sends all later output to `log`.

If COMMAND cannot be run, a non-interactive shell exits, unless the `execfail` shell option is on.

**Options**

- `-a NAME`: Pass NAME as the command's argument zero.
- `-c`: Run COMMAND with an empty environment.
- `-l`: Put `-` before argument zero, as login shells get.

**Operands**

- `command`: The program to run.
- `argument`: Its arguments.

**Exit status**

Does not return when COMMAND runs. Otherwise 127 if COMMAND cannot be found, 126 if it cannot be run, 1 if a redirection fails, 0 if there is no COMMAND.

## `exit`

Leave the shell.

```
exit [n]
```

Ends the shell with status N. The `EXIT` trap runs first. In a subshell, ends only that subshell.

In an interactive shell with stopped jobs (or running ones, with `shopt -s checkjobs`), the first `exit` only warns; a second one in a row exits.

**Operands**

- `n`: The exit status, taken modulo 256; by default the status of the last command.

**Exit status**

N. When N is not a number, an error is reported, the shell does not exit and the status is 2.

## `export`

Pass variables to the commands the shell runs.

```
export [-fn] [name[=value] ...] or export -p
```

Marks each NAME for export: commands the shell starts get it in their environment. `NAME=VALUE` also assigns it.

With no NAME, or with `-p`, lists the exported variables as commands that recreate them.

**Options**

- `-f`: Work on functions instead of variables: exported functions are passed to child azsh or bash processes.
- `-n`: Take the export mark away.
- `-p`: List the exported variables (or functions with `-f`).

**Operands**

- `name[=value]`: A variable to export, and its value.

**Exit status**

0, or 1 if a NAME is not valid or is read-only. 2 for an invalid option.

## `false`

Fail, doing nothing.

```
false
```

Does nothing, and fails. Arguments are ignored.

**Exit status**

Always 1.

## `fc`

List, edit and rerun commands from the history.

```
fc [-e ename] [-lnr] [first] [last] or fc -s [pat=rep] [command]
```

Takes the history entries from FIRST to LAST, opens them in an editor, and runs what is saved when the editor exits. The editor is ENAME, or `FCEDIT`, or `EDITOR`, or `vi`.

With `-l`, lists the entries instead (by default the last 16).

With `-s`, reruns one command at once: the latest one, or the latest that starts with COMMAND, after replacing each PAT with REP. `alias r='fc -s'` makes `r` rerun the last command.

**Options**

- `-e ENAME`: Use ENAME as the editor; `-e -` reruns without editing, like `-s`.
- `-l`: List instead of editing.
- `-n`: List without the entry numbers.
- `-r`: Reverse the order.
- `-s`: Rerun a command without editing.

**Operands**

- `first`: The first entry: a number (negative counts back from the latest), or the start of a command. The default is the latest (with `-l`, 16 back).
- `last`: The last entry, written the same way; by default FIRST (with `-l`, the latest).
- `pat=rep`: With `-s`: a replacement to make.

**Exit status**

That of the commands rerun; 1 if an entry cannot be found or the editor fails. 2 for a usage error.

## `fg`

Bring a job to the foreground.

```
fg [job_spec]
```

Makes JOB_SPEC (by default the current job) the foreground job, resuming it if it was stopped, and waits for it as for any foreground command. Job control must be on.

**Operands**

- `job_spec`: A job, in the forms `bg` takes.

**Exit status**

That of the job; 1 if job control is off or the job cannot be found.

## `getopts`

Read the options of a script or function, one at a time.

```
getopts optstring name [arg ...]
```

Each call looks at the next option in the positional parameters (or in ARGs), puts its letter in variable NAME and moves `OPTIND` on. It is meant for a loop:

```
while getopts 'ab:' opt; do
  case $opt in
    a) all=1 ;;
    b) base=$OPTARG ;;
    ?) exit 2 ;;
  esac
done
shift $((OPTIND - 1))
```

OPTSTRING lists the option letters; a letter followed by `:` takes an argument, which goes to `OPTARG`. `OPTIND` starts at 1; set it back to 1 to parse a new list.

Without the leading `:`, an unknown option or a missing argument sets NAME to `?`, unsets `OPTARG` and prints an error (unless `OPTERR` is 0). With the leading `:`, nothing is printed: an unknown option sets NAME to `?`, a missing argument sets it to `:`, and `OPTARG` holds the option letter.

**Operands**

- `optstring`: The option letters, each followed by `:` if it takes an argument.
- `name`: The variable that gets each option.
- `arg`: The words to parse instead of the positional parameters.

**Exit status**

0 while an option was found, 1 at the end of the options (the first operand, or `--`). 2 for a usage error.

## `hash`

Remember or forget where commands are found.

```
hash [-lr] [-p pathname] [-dt] [name ...]
```

The shell remembers where it found each program in `PATH`, and how many times it ran it. `hash NAME` looks NAME up now and remembers it; with no operand, prints the table.

Assigning or unsetting `PATH` empties the table. In POSIX mode or with `shopt -s checkhash`, a cached command that is no longer executable triggers a new search.

**Options**

- `-r`: Forget everything.
- `-d`: Forget each NAME.
- `-p PATH`: Remember PATH as the place of NAME, without looking.
- `-t`: Print where each NAME is remembered to be.
- `-l`: Print the table as `hash -p` commands.

**Operands**

- `name`: A command name.

**Exit status**

0, or 1 if a NAME cannot be found or is not in the table. 2 for an invalid option.

## `help`

Describe the builtins.

```
help [-dms] [pattern ...]
```

Prints the description of each builtin whose name matches PATTERN, a glob pattern (`help 'c*'`). With no PATTERN, lists all builtins with a summary of each.

**Options**

- `-d`: Print only a one-line summary of each.
- `-m`: Print the description as a manual page, in sections.
- `-s`: Print only the usage line of each.

**Operands**

- `pattern`: A builtin name, or a pattern.

**Exit status**

0, or 1 if some PATTERN matches nothing. 2 for an invalid option.

## `history`

Show or change the command history.

```
history [-c] [-d offset] [n] or history -anrw [filename] or history -ps arg [arg...]
```

With no option, prints the history list, each entry with its number, an entry changed since it was recorded marked with `*`. With N, only the last N. When `HISTTIMEFORMAT` is set, each entry shows its time, formatted as `strftime` does.

The file options use FILENAME, or `HISTFILE` when there is none; with neither, they do nothing.

**Options**

- `-c`: Empty the list.
- `-d OFFSET`: Delete entry OFFSET; a negative OFFSET counts back from the end. `START-END` deletes a range.
- `-a`: Append the entries of this session to the file.
- `-n`: Read the entries of the file that were not read yet.
- `-r`: Read the file and append its entries to the list.
- `-w`: Write the whole list to the file.
- `-p`: Expand each ARG as history expansion would, print the result, and record nothing.
- `-s`: Add the ARGs to the list as one entry.

**Operands**

- `n`: How many entries to print.
- `filename`: The history file for `-anrw`.
- `arg`: The words for `-p` and `-s`.

**Exit status**

0, or 1 when an entry is out of range, a file cannot be read or written, or an expansion fails. 2 for a usage error.

## `jobs`

List the jobs.

```
jobs [-lnprs] [jobspec ...] or jobs -x command [args]
```

Prints each job (or each JOBSPEC) with its number, its state and its command. The current job is marked `+`, the previous one `-`. Jobs that ended are reported once, then forgotten.

**Options**

- `-l`: Show the process ids too.
- `-p`: Show only the process id of each job's leader.
- `-n`: Show only the jobs whose state changed since last reported.
- `-r`: Show only the running jobs.
- `-s`: Show only the stopped jobs.
- `-x`: Run COMMAND with ARGS, each job spec among them replaced by the process group id of that job.

**Operands**

- `jobspec`: A job, in the forms `bg` takes.

**Exit status**

0, or 1 if a JOBSPEC cannot be found. 2 for an invalid option. With `-x`, that of COMMAND.

## `kill`

Send a signal to processes or jobs.

```
kill [-s sigspec | -n signum | -sigspec] pid | jobspec ... or kill -l [sigspec]
```

Sends a signal, `SIGTERM` by default, to each process or job. A negative PID names a process group. Being a builtin, `kill` works on job specs, and works even when no more processes can be started.

A signal is named with or without `SIG`, in any case (`INT`, `sigint`), or by its number.

**Options**

- `-s SIG`: Send signal SIG.
- `-n NUM`: Send signal number NUM.
- `-SIG`: Send signal SIG (`-9`, `-HUP`).
- `-l`: List the signal names. With operands, translate each: a number to a name, a name to a number. A status above 128 gives the signal that caused it.
- `-L`: Same as `-l`.

**Operands**

- `pid`: A process id, or a negative process group id.
- `jobspec`: A job, in the forms `bg` takes.

**Exit status**

0 if the signal was sent to at least one target; 1 if not, or for an unknown signal. 2 for a usage error.

## `let`

Do integer arithmetic, mostly on variables.

```
let arg [arg ...]
```

Evaluates each ARG as an arithmetic expression, as `$(( ))` does, for its effect: `let 'n += 1'`. Quote expressions that contain spaces or characters special to the shell. `(( expr ))` is the same as `let 'expr'`.

Numbers are integers; `0x` starts hexadecimal, a leading 0 octal, and `BASE#DIGITS` any base from 2 to 64. Variables can be used without `$`. The operators are those of C: arithmetic, comparison, logic, bitwise, assignment, `++`, `--`, `?:` and the comma, plus `**` for powers.

**Operands**

- `arg`: An expression.

**Exit status**

0 if the last expression is not zero, 1 if it is zero or an expression is invalid.

## `local`

Create variables local to a function.

```
local [option] name[=value] ...
```

Makes each NAME a variable of the running function: it is visible in the function and the functions it calls, and the outer value comes back when the function returns. It takes the options of `declare`, except `-g`.

`local -` saves the `set` options; they are put back when the function returns.

**Options**

- `-p`: Print each NAME (or every variable) as a `declare` command that recreates it.
- `-f`: Work on functions: print their definitions, or set their attributes.
- `-F`: Print only the names of functions.
- `-g`: Create or change global variables, even inside a function.
- `-a`: Make each NAME an indexed array.
- `-A`: Make each NAME an associative array.
- `-i`: Give the integer attribute: values assigned are evaluated as arithmetic.
- `-l`: Turn the value to lower case on each assignment.
- `-u`: Turn the value to upper case on each assignment.
- `-c`: Capitalize the value on each assignment.
- `-n`: Make NAME a reference: using it uses the variable named by its value.
- `-r`: Make NAME read-only.
- `-x`: Export NAME to the commands the shell runs.
- `-t`: Give the trace attribute: a function inherits the `DEBUG` and `RETURN` traps.
- `-I`: For a new local variable: start with the value and attributes of the variable of that name outside the function.

**Operands**

- `name[=value]`: A variable, and its value.
- `-`: Save the shell options.

**Exit status**

0, or 1 outside a function or when an assignment fails. 2 for an invalid option.

## `logout`

Exit, for login shells only.

```
logout [n]
```

Ends the shell the way `exit` does, but only when it is a login shell; anywhere else it prints an error and the shell goes on.

**Operands**

- `n`: The exit status.

**Exit status**

N when the shell exits; 1 if it is not a login shell.

## `mapfile`

Read lines into an array.

```
mapfile [-d delim] [-n count] [-O origin] [-s count] [-t] [-u fd] [-C callback] [-c quantum] [array]
```

Reads lines from standard input into the indexed array ARRAY (`MAPFILE` by default), one element per line, each with its newline unless `-t` is given. The array is emptied first.

**Options**

- `-d DELIM`: End lines with the first character of DELIM instead of a newline; with an empty DELIM, a NUL byte.
- `-n COUNT`: Read at most COUNT lines; 0 means all.
- `-O ORIGIN`: Store from index ORIGIN, and do not empty the array first.
- `-s COUNT`: Skip the first COUNT lines.
- `-t`: Remove the delimiter from the end of each line.
- `-u FD`: Read from descriptor FD instead of standard input.
- `-C CALLBACK`: Every QUANTUM lines, run CALLBACK with the index of the next element and the line as arguments.
- `-c QUANTUM`: How often CALLBACK runs (default 5000 lines).

**Operands**

- `array`: The array to fill.

**Exit status**

0, or 1 if ARRAY is read-only or not an indexed array, an option value is invalid or FD is not open. 2 for an invalid option.

## `popd`

Take a directory off the directory stack.

```
popd [-n] [+N | -N]
```

Removes the top of the directory stack and changes to the directory under it, then prints the stack as `dirs` does. With `+N` or `-N`, removes that entry instead, and does not change directory unless it is the top one.

**Options**

- `-n`: Remove the entry, but do not change directory.

**Operands**

- `+N`: Entry N, counting from 0 at the left of `dirs`.
- `-N`: Entry N, counting from 0 at the right.

**Exit status**

0, or 1 if the stack is empty, N is out of range or the directory cannot be entered. 2 for an invalid argument.

## `printf`

Print the arguments under the control of a format.

```
printf [-v var] format [arguments]
```

Prints FORMAT, replacing each conversion (`%` and a letter) with the next argument, formatted, and each escape (`\n`, `\t`, `\0NNN`, `\xHH`...) with its character. When arguments remain after the end of FORMAT, it is used again; a conversion without an argument gets an empty string or zero.

The conversions are those of C (`%d %i %o %u %x %X %f %e %g %a %c %s` and their capital forms, with flags, width and precision, `*` taking them from an argument), and:

```
%b     the argument, with its backslash escapes replaced
%n     store the byte count for this format pass in the named variable
%lc    a wide character (also %C)
%ls    a wide string (also %S)
%q     the argument quoted so the shell reads it back as it is
%Q     the same, the precision applied before quoting
%(F)T  the time given as seconds (-1: now, -2: shell start),
       formatted with strftime format F
%%     a percent sign
```

A numeric argument may be a C constant (`0x1F`, `017`), or a quote followed by a character, which gives the character's code.

**Options**

- `-v VAR`: Store the output in a variable or array element, such as `a[0]`.

**Operands**

- `format`: The format.
- `arguments`: The values to format.

**Exit status**

0, or 1 if an argument is not a valid number (it is still printed, as far as it goes), writing fails or VAR cannot be set. 2 for a usage error.

## `pushd`

Change directory, saving the current one on the directory stack.

```
pushd [-n] [+N | -N | dir]
```

Pushes the current directory on the stack and changes to DIR, then prints the stack as `dirs` does. With no operand, swaps the top two entries. With `+N` or `-N`, turns the stack so that entry N is on top, and changes to it.

**Options**

- `-n`: Change the stack, not the current directory.

**Operands**

- `dir`: The new directory.
- `+N`: Entry N, counting from 0 at the left of `dirs`.
- `-N`: Entry N, counting from 0 at the right.

**Exit status**

0, or 1 if the directory cannot be entered, there is no other directory to swap with, or N is out of range. 2 for an invalid argument.

## `pwd`

Print the current directory.

```
pwd [-LP]
```

Prints the full path of the current directory.

**Options**

- `-L`: Print `PWD`, which may go through symbolic links, if it still names the current directory (the default).
- `-P`: Print the physical path, with no symbolic links. The default when `set -o physical` is on.

**Exit status**

0, or 1 if the directory cannot be found or writing fails. 2 for an invalid option.

## `read`

Read a line and split it into variables.

```
read [-ers] [-a array] [-d delim] [-i text] [-n nchars] [-N nchars] [-p prompt] [-t timeout] [-u fd] [name ...]
```

Reads one line from standard input and splits it into words at the characters of `IFS`. The first word goes to the first NAME, the second to the second, and the last NAME gets the rest of the line. With no NAME, the whole line goes to `REPLY`.

A backslash quotes the next character and joins a line ending in it to the next one, unless `-r` is given.

**Options**

- `-r`: Keep backslashes as they are.
- `-a ARRAY`: Put the words in the indexed array ARRAY, from index 0.
- `-d DELIM`: End the line at the first character of DELIM instead of a newline; with an empty DELIM, at a NUL byte.
- `-e`: On a terminal, read the line with the line editor.
- `-i TEXT`: With `-e`: start the line with TEXT.
- `-n COUNT`: Stop after COUNT characters, or at the delimiter.
- `-N COUNT`: Read exactly COUNT characters, ignoring the delimiter; they all go to the first NAME, unsplit.
- `-p PROMPT`: On a terminal, print PROMPT on standard error first.
- `-s`: On a terminal, do not echo what is typed.
- `-t SECONDS`: Give up after SECONDS (a fraction is allowed). With 0, only tell whether input is waiting.
- `-u FD`: Read from descriptor FD.

**Operands**

- `name`: A variable or array element. Quote subscripts, as in `read 'a[0]'`, to avoid pathname expansion.

**Exit status**

0, or 1 at end of file, a status above 128 when the time runs out, 1 if a variable cannot be set or an option value is invalid. 2 for a usage error.

## `readarray`

Read lines into an array (another name of mapfile).

```
readarray [-d delim] [-n count] [-O origin] [-s count] [-t] [-u fd] [-C callback] [-c quantum] [array]
```

Reads lines from standard input into the indexed array ARRAY (`MAPFILE` by default), one element per line, each with its newline unless `-t` is given. The array is emptied first.

**Options**

- `-d DELIM`: End lines with the first character of DELIM instead of a newline; with an empty DELIM, a NUL byte.
- `-n COUNT`: Read at most COUNT lines; 0 means all.
- `-O ORIGIN`: Store from index ORIGIN, and do not empty the array first.
- `-s COUNT`: Skip the first COUNT lines.
- `-t`: Remove the delimiter from the end of each line.
- `-u FD`: Read from descriptor FD instead of standard input.
- `-C CALLBACK`: Every QUANTUM lines, run CALLBACK with the index of the next element and the line as arguments.
- `-c QUANTUM`: How often CALLBACK runs (default 5000 lines).

**Operands**

- `array`: The array to fill.

**Exit status**

0, or 1 if ARRAY is read-only or not an indexed array, an option value is invalid or FD is not open. 2 for an invalid option.

## `readonly`

Make variables or functions read-only.

```
readonly [-aAf] [name[=value] ...] or readonly -p
```

Marks each NAME read-only, after assigning VALUE if given: it can no longer be assigned or unset, for the rest of the shell's life. With no NAME, or with `-p`, lists the read-only variables as commands.

**Options**

- `-a`: Each NAME is an indexed array.
- `-A`: Each NAME is an associative array.
- `-f`: Each NAME is a function.
- `-p`: List the read-only variables (or functions with `-f`).

**Operands**

- `name[=value]`: A variable, and its value.

**Exit status**

0, or 1 if a NAME is not valid or already read-only with a new value. 2 for an invalid option.

## `return`

Leave a function or a sourced file.

```
return [n]
```

Ends the running function, or the file run by `.` or `source`, with status N. A `RETURN` trap runs before the caller goes on.

**Operands**

- `n`: The status, taken modulo 256; by default that of the last command.

**Exit status**

N. 2 if N is not a number, or outside a function or sourced file (where `return` does nothing else).

## `set`

Set the shell options or the positional parameters.

```
set [-abefhkmnptuvxBCEHPT] [-o option-name] [--] [-] [arg ...]
```

With no argument, prints every variable and its value, in a form the shell can read back.

Otherwise, `-X` turns option X on and `+X` turns it off; each also has a long name used with `-o NAME` and `+o NAME`. `-o` alone lists the options and their state; `+o` alone lists them as `set` commands. `$-` holds the letters of the options that are on.

The words after the options become the positional parameters `$1`, `$2`... `set --` with nothing after it empties them.

**Options**

- `-a`: allexport: export every variable that gets assigned.
- `-b`: notify: report ended background jobs at once, not at the next prompt.
- `-e`: errexit: exit when a command fails, except where its status is tested (`if`, `&&`, `||`, `!`...).
- `-f`: noglob: no file name expansion.
- `-h`: hashall: remember where commands are found (on by default).
- `-k`: keyword: assignments anywhere in a command line go to the command's environment.
- `-m`: monitor: job control (on by default in interactive shells).
- `-n`: noexec: read commands without running them (ignored in interactive shells).
- `-p`: privileged: do not read startup files from the environment.
- `-r`: Restricted mode, for good: it cannot be turned off.
- `-t`: onecmd: exit after one command.
- `-u`: nounset: expanding an unset variable is an error.
- `-v`: verbose: echo each line of input to standard error when the shell reads it.
- `-x`: xtrace: print each command, expanded, before running it, after the prompt `PS4`.
- `-B`: braceexpand: brace expansion (on by default).
- `-C`: noclobber: `>` does not overwrite files; `>|` does.
- `-E`: errtrace: functions, command substitutions and subshells inherit the `ERR` trap.
- `-H`: histexpand: `!` history expansion (on by default in interactive shells).
- `-P`: physical: `cd` and `pwd` resolve symbolic links.
- `-T`: functrace: functions, command substitutions and subshells inherit the `DEBUG` and `RETURN` traps.
- `-o emacs`: Edit lines with emacs-style keys.
- `-o vi`: Edit lines with vi-style keys.
- `-o history`: Keep the command history.
- `-o ignoreeof`: Do not exit on end of file in an interactive shell (as `IGNOREEOF=10`).
- `-o interactive-comments`: Allow `#` comments in interactive commands (on by default).
- `-o pipefail`: A pipeline's status is that of the last command in it that failed, rather than of its last command.
- `-o posix`: Follow POSIX where the default behaviour differs from it.
- `--`: End the options; the remaining words, even none, become the positional parameters.
- `-`: End the options, and turn off `-x` and `-v`.

**Operands**

- `arg`: The new positional parameters.

**Exit status**

0, or 2 for an invalid option. 1 when `+r` is tried.

## `shift`

Drop the first positional parameters.

```
shift [n]
```

Removes the first N positional parameters: `$N+1` becomes `$1`, and `$#` goes down by N.

**Operands**

- `n`: How many to drop (default 1).

**Exit status**

0, or 1 if N is negative or larger than `$#` (nothing is shifted then).

## `shopt`

Set or show the shell's optional behaviours.

```
shopt [-pqsu] [-o] [optname ...]
```

Turns the named shell options on (`-s`) or off (`-u`), or shows them. With no OPTNAME, works on all of them. These are a different set from the `set -o` options, which `-o` selects instead. Among them: `extglob` (extended patterns), `nullglob` and `failglob` (patterns that match nothing), `dotglob`, `globstar` (`**`), `nocaseglob`, `nocasematch`, `expand_aliases`, `lastpipe`, `inherit_errexit`, `histappend`, `checkwinsize`. `array_expand_once` and `assoc_expand_once` name the same option. It suppresses repeated expansion of array subscripts. `compgen -A shopt` lists all options.

**Options**

- `-s`: Turn each OPTNAME on; alone, list those that are on.
- `-u`: Turn each OPTNAME off; alone, list those that are off.
- `-p`: Print the options as `shopt` commands.
- `-q`: Print nothing; only the exit status tells.
- `-o`: Work on the `set -o` options instead.

**Operands**

- `optname`: An option name.

**Exit status**

When showing: 0 if every OPTNAME is on, 1 if not. When setting: 0, or 1 for an unknown name. 2 for an invalid option.

## `source`

Run the commands of a file in the current shell (same as `.`).

```
source [-p path] filename [arguments]
```

Reads FILENAME and runs its commands in the current shell, not in a child: the variables, functions and options it sets stay set afterwards. A `return` in the file ends it early.

A FILENAME without a slash is looked for in the directories of `PATH` when the `sourcepath` shell option is on (the default), then in the current directory unless the shell is in POSIX mode. The file does not need to be executable.

With ARGUMENTS, the positional parameters are set to them while the file runs, and restored after it.

**Options**

- `-p PATH`: Look for FILENAME in the directories of PATH (separated by colons) instead of `PATH`.

**Operands**

- `filename`: The file to read.
- `arguments`: The positional parameters for the file.

**Exit status**

The status of the last command the file ran, 0 when it ran none. 1 when the file cannot be found or read, 2 for a usage error.

## `suspend`

Stop the shell until it gets SIGCONT.

```
suspend [-f]
```

Stops the shell itself, as if it got `SIGSTOP`, until something (the parent shell's `fg`) continues it. A login shell, or one without job control, refuses unless `-f` is given.

**Options**

- `-f`: Stop even a login shell or one without job control.

**Exit status**

0 once continued, 1 if the shell refuses. 2 for an invalid option.

## `test`

Check a condition on strings, numbers or files.

```
test [expr]
```

Checks the condition its arguments spell out and answers through the exit status alone: success when it holds, failure when it does not. Every operator and every operand is an argument of its own. The operands below list the conditions and when each one holds.

How the arguments are read depends on how many there are: with one, the test is whether it is not empty; with two or three, a unary or binary operator is looked for first, so `test -f` and `test = = =` do what one would hope. `!` has the highest precedence, then `-a`, then `-o`.

Files given as `/dev/fd/N` name the shell's descriptor N.

**Operands**

- `WORD`: A word on its own: it has at least one character.
- `-n WORD`: WORD has at least one character.
- `-z WORD`: WORD has no characters at all.
- `A = B, A == B`: A and B are the same string.
- `A != B`: A and B are different strings.
- `A < B, A > B`: A comes before (after) B in byte order. Quote the operator, or the shell takes it for a redirection.
- `X -eq Y`: X and Y compared as integers. The other comparisons: `-ne` (not equal), `-lt` (less), `-le` (at most), `-gt` (greater), `-ge` (at least).
- `-e PATH`: Something exists at PATH (`-a PATH` is an older spelling).
- `-f PATH`: PATH leads to a plain file.
- `-d PATH`: PATH leads to a directory.
- `-h PATH, -L PATH`: PATH itself is a symbolic link.
- `-b PATH, -c PATH`: PATH is a block (character) device node.
- `-p PATH`: PATH is a FIFO.
- `-S PATH`: PATH is a socket.
- `-s PATH`: PATH has a size above zero.
- `-r, -w, -x PATH`: The shell may read, write or execute (for a directory: search) PATH.
- `-u, -g, -k PATH`: PATH carries the setuid, setgid or sticky mode bit.
- `-O, -G PATH`: PATH belongs to the shell's effective user (group).
- `-N PATH`: PATH's modification time is later than its access time.
- `-t FD`: Descriptor FD is a terminal.
- `P -nt Q`: P's modification time is later than Q's, or only P exists.
- `P -ot Q`: The other way round: Q is the newer one, or only Q exists.
- `P -ef Q`: P and Q lead to one file: same device, same inode.
- `-o NAME`: The `set -o` option NAME is on.
- `-v NAME`: Variable NAME, or the array element `NAME[KEY]`, has a value.
- `-R NAME`: NAME is a nameref variable.
- `! E`: Inverts E.
- `( E )`: Groups E, to override precedence.
- `E1 -a E2`: Both E1 and E2 hold.
- `E1 -o E2`: At least one of E1 and E2 holds.

**Exit status**

0 if the expression is true, 1 if it is false, 2 if it is not a valid expression.

## `time`

Run a pipeline and report how long it took.

```
time [-p] pipeline
```

Runs PIPELINE, then prints on standard error the elapsed real time, and the user and system CPU time the shell and its children used for it. `time` is a keyword, not a builtin: it times the whole pipeline, and redirections after it apply to the pipeline, not to the report.

The layout of the report comes from `TIMEFORMAT` when it is set. Alone, `time` reports the shell's own times so far.

**Options**

- `-p`: Use the POSIX layout: `real`, `user` and `sys` in seconds.

**Operands**

- `pipeline`: The commands to time.

**Exit status**

That of PIPELINE.

## `times`

Print the CPU time the shell and its children used.

```
times
```

Prints two lines: the user and system CPU time of the shell, then the user and system time of the children it waited for.

**Exit status**

0, or 1 if writing fails. 2 for an option.

## `trap`

Run commands when the shell gets a signal or other events.

```
trap [-lp] [[action] signal_spec ...]
```

Sets ACTION as what the shell runs when it gets each SIGNAL_SPEC. ACTION is a string of commands, run as `eval` would. An empty ACTION makes the shell (and its children) ignore the signal; `-` puts the default back. When the first operand is a signal number, every operand is a signal to reset.

Besides signals, SIGNAL_SPEC can be `EXIT` (or 0: when the shell exits), `ERR` (when a command fails, as for `set -e`), `DEBUG` (before each simple command) or `RETURN` (when a function or sourced file returns). While the action runs, `BASH_TRAPSIG` holds the signal or event number. The previous value is restored on return.

With no operand, prints the traps that are set as `trap` commands.

**Options**

- `-l`: List the signal names and numbers.
- `-p`: Print the trap of each SIGNAL_SPEC (or all) as a `trap` command.
- `-P`: Print only the action of each SIGNAL_SPEC.

**Operands**

- `action`: The commands to run, `''` to ignore, `-` to reset.
- `signal_spec`: A signal name (with or without `SIG`) or number, or one of the names above.

**Exit status**

0, or 1 for an unknown signal. 2 for a usage error.

## `true`

Succeed, doing nothing.

```
true
```

Does nothing, and succeeds. Arguments are ignored.

**Exit status**

Always 0.

## `type`

Tell what each name would run as a command.

```
type [-afptP] name [name ...]
```

For each NAME, tells whether it is an alias, a keyword, a function, a builtin or a program (with its path), in that order of precedence.

**Options**

- `-a`: Show every match, not only the one that would run.
- `-f`: Do not look at functions.
- `-p`: Print the path NAME would run from, or nothing if it is not a program.
- `-P`: Print the path of NAME in `PATH`, even if it is also an alias, function or builtin.
- `-t`: Print one word: `alias`, `keyword`, `function`, `builtin` or `file`.

**Operands**

- `name`: A command name.

**Exit status**

0 if every NAME was found, 1 if not. 2 for an invalid option.

## `typeset`

Set variables and their attributes (another name of declare).

```
typeset [-aAfFgiIlnrtux] name[=value] ... or typeset -p [-aAfFilnrtux] [name ...]
```

Each NAME becomes a variable with the attributes the options ask for. A value can be given at the same time, `NAME=VALUE`, or for an array a list, `NAME=(...)`.

An option with `+` instead of `-` takes the attribute away (except that read-only stays). Inside a function, the variables are local to it unless `-g` is given.

With no NAME, lists the variables with the attributes given, or all variables and their values.

**Options**

- `-p`: Print each NAME (or every variable) as a `declare` command that recreates it.
- `-f`: Work on functions: print their definitions, or set their attributes.
- `-F`: Print only the names of functions.
- `-g`: Create or change global variables, even inside a function.
- `-a`: Make each NAME an indexed array.
- `-A`: Make each NAME an associative array.
- `-i`: Give the integer attribute: values assigned are evaluated as arithmetic.
- `-l`: Turn the value to lower case on each assignment.
- `-u`: Turn the value to upper case on each assignment.
- `-c`: Capitalize the value on each assignment.
- `-n`: Make NAME a reference: using it uses the variable named by its value.
- `-r`: Make NAME read-only.
- `-x`: Export NAME to the commands the shell runs.
- `-t`: Give the trace attribute: a function inherits the `DEBUG` and `RETURN` traps.
- `-I`: For a new local variable: start with the value and attributes of the variable of that name outside the function.

**Operands**

- `name[=value]`: A variable to declare, and its value.

**Exit status**

0, or 1 when an assignment fails (a read-only variable, an invalid name) or `-f`/`-p` finds no such NAME. 2 for an invalid option.

## `ulimit`

Show or set the resource limits of the shell and its children.

```
ulimit [-SHabcdefiklmnpqrstuvxPRT] [limit]
```

Shows, or sets to LIMIT, the limit on the resource each option names; with no resource option, the size of files (`-f`). LIMIT is a number in the unit shown by `ulimit -a`, or `unlimited`, `soft` or `hard` (the current soft or hard limit).

Without `-S` or `-H`, setting changes both limits and showing shows the soft one. Only the superuser can raise a hard limit.

**Options**

- `-S`: The soft limit, which the process may raise up to the hard one.
- `-H`: The hard limit.
- `-a`: Show every limit.
- `-c`: Core file size, in 512-byte blocks.
- `-d`: Data segment size, in kilobytes.
- `-e`: Highest scheduling priority (nice).
- `-f`: Size of files written, in 512-byte blocks.
- `-i`: Pending signals.
- `-l`: Locked memory, in kilobytes.
- `-m`: Resident memory, in kilobytes.
- `-n`: Open file descriptors.
- `-p`: Pipe size, in 512-byte blocks (show only).
- `-q`: Bytes in POSIX message queues.
- `-r`: Highest real-time priority.
- `-R`: Real-time CPU time before blocking, in microseconds.
- `-s`: Stack size, in kilobytes.
- `-t`: CPU time, in seconds.
- `-u`: Processes of the user.
- `-v`: Virtual memory, in kilobytes.
- `-x`: File locks.

**Operands**

- `limit`: The new limit.

**Exit status**

0, or 1 if a limit cannot be read or set, or LIMIT is not valid. 2 for an invalid option.

## `umask`

Show or set the file creation mask.

```
umask [-p] [-S] [mode]
```

The mask holds the permission bits that new files and directories do not get. With MODE, sets it; otherwise prints it, in octal.

MODE is an octal number (`022`) or a symbolic mode as `chmod` takes (`u=rwx,g=rx,o=`), which tells the permissions to allow.

**Options**

- `-S`: Print the mask as the permissions it allows (`u=rwx,g=rx,o=rx`).
- `-p`: Print it as a `umask` command.

**Operands**

- `mode`: The new mask.

**Exit status**

0, or 1 if MODE is not valid. 2 for an invalid option.

## `unalias`

Remove aliases.

```
unalias [-a] name [name ...]
```

Removes each alias NAME.

**Options**

- `-a`: Remove every alias.

**Operands**

- `name`: An alias.

**Exit status**

0, or 1 if a NAME is not an alias. 2 for a usage error.

## `unset`

Remove variables or functions.

```
unset [-f] [-v] [-n] [name ...]
```

Removes each variable NAME; `NAME[KEY]` removes one element of an array. Without options, when there is no variable NAME, removes the function NAME instead. In a function, unsetting a local variable uncovers the outer one.

**Options**

- `-v`: Only variables.
- `-f`: Only functions.
- `-n`: When NAME is a name reference, remove the reference itself rather than the variable it names.

**Operands**

- `name`: A variable, array element or function.

**Exit status**

0, or 1 if a NAME is read-only or not a valid name. 2 for an invalid option.

## `wait`

Wait for background jobs to end.

```
wait [-fn] [-p var] [id ...]
```

Waits until each ID (a process id or a job spec) has ended. After a process substitution, `wait "$!"` collects its status even if it has already finished. With no ID, waits for all background jobs. A signal that has a trap set interrupts the wait.

**Options**

- `-n`: Wait for the first of the IDs (or of all jobs) to end.
- `-f`: With job control, wait until each ID has ended, not only stopped.
- `-p VAR`: Put the process id or job spec of the one that ended in VAR (useful with `-n`).

**Operands**

- `id`: A process id, or a job spec as `bg` takes.

**Exit status**

That of the last ID waited for; 127 if it is not a child of the shell, or with `-n` when there is none. 0 when waiting for all. Above 128 when a trapped signal interrupts.
