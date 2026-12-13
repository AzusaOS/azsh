# Printing parsed commands: specification

This document says how bash 5.3 turns a parsed command back into shell
text, in every place where it does so. azsh must produce the same text.
Everything here was found by running `/bin/bash` (5.3) on small scripts
and looking at its output; nothing comes from bash's sources or manuals.

The scripts `tests/compat/print_spec_*.sh` (with their `.out` files made
by bash) check most of the examples below.

## Notation

Examples show an input, then `⇒`, then the exact output. Two marks make
invisible characters visible:

- `·` at the end of a line is one trailing space (two `··` are two).
- `→` is a tab.

Everything else is literal. Indentation is always made of spaces.

## 1. Where commands are printed

| Place | What is printed | azsh entry point (`src/print.rs`) | Layout |
|---|---|---|---|
| `declare -f`, `typeset -f`, `type`, `declare -fp`, `export -f` (listing), `readonly -f` (listing) | a whole function | `function`, `function_in` | function layout (§3.1) |
| `BASH_FUNC_name%%` in the environment | a whole function, squeezed | `function_export` | export layout (§3.3) |
| `bash --pretty-print FILE` | each top-level command | `pretty` | plain layout, top level (§10) |
| `jobs`, `fg`, reports of killed jobs | the command of a job or of one process of it | `job_and_or`, `job_command`, `command` | plain layout (§3.2) |
| `$BASH_COMMAND` (DEBUG, ERR, RETURN traps) | the command about to run, or a loop/case head | `simple_into`, `command`, `program`, `for_head`, `case_head`, `arith_part_into`, `compound` | plain layout |
| inside all of the above: `$(...)`, `<(...)`, `>(...)` | the substituted command | (part of `word`) | substitution layout (§3.4) |
| error messages, `set -x` heads, `${x:off:len}` errors | a single word as written | `word`, `arith_part_into` | §4 |

A function definition met while printing (a nested function, a function
in a background job, in a `$(...)`) is always printed in function layout,
whatever the surrounding layout.

## 2. Overview of the rules

The printer walks the syntax tree. It never looks at the original source
text, except for the parts that bash keeps as raw text:

- the inside of `(( ... ))` commands, of `$(( ... ))` and `$[ ... ]`, and
  the three expressions of `for (( ; ; ))`, which are reproduced exactly
  as written (but see §4.3 for substitutions inside them);
- the inside of backquotes, reproduced exactly;
- words, which keep their quoting (§4);
- here-document bodies, reproduced as the parser stored them (§8).

Comments never appear in the output. Line continuations (`\` newline)
have already been removed by the parser, inside and outside double
quotes (but not inside single quotes).

Aliases are already expanded: with `alias ll='echo  hi'` and `shopt -s
expand_aliases`, `f() { ll; }` prints as `echo hi;`.

## 3. Layouts

Every compound command is printed in one of two main layouts. Which one
applies depends on where the text goes (table in §1), not on the
command. A third and fourth variant are derived from them.

### 3.1 Function layout

Used for a function body and everything nested in it (except command
substitutions, §3.4). Its marks:

- One indentation step is 4 spaces. A function body is at depth 1
  (4 spaces).
- **Lists**: each element ends with `;` and a newline, and the next
  element starts on a new line at the current indentation, **whether the
  source had `;` or a newline between them**. An element ended by `&` is
  followed by ` & ` and the next element stays on the same line.
- The last element of a list gets no `;` of its own; what follows it
  depends on the construct that contains the list (see each compound).
- Brace groups are opened by `{` and a trailing space, then a newline;
  their body is one step deeper and `}` closes them on a line of its own
  (§7.6). A function body's `{` is alone on its line (§9.1).
- Every other compound command keeps its multi-line shape (§7).

```
f() { echo a; echo b; }
⇒
f ()·
{·
    echo a;
    echo b
}
```

```
f() { a & b; c && d || e; f &
g
h &&
i; }
⇒
f ()·
{·
    a & b;
    c && d || e;
    f & g;
    h && i
}
```

### 3.2 Plain layout

Used for everything that is not inside a function definition: `jobs`,
`$BASH_COMMAND`, the commands of `--pretty-print`. Its marks:

- Indentation starts at 0, with steps of 4 spaces.
- **Lists**: elements are joined with `; ` (semicolon, space) whether the
  source had `;` or a newline; an element ended by `&` is followed by
  ` & `.
- `if`, `while`, `until`, `for`, `select` and `case` are still laid out on
  several lines (their bodies one step deeper), but brace groups and
  subshells stay on one line: `{ a; b; }`, `( a; b )`.

```
if a; then b; c; elif d; then e; else f; g; fi       (pretty-print)
⇒
if a; then
    b; c;
else
    if d; then
        e;
    else
        f; g;
    fi;
fi
```

### 3.3 Export layout

The value of `BASH_FUNC_name%%` (what a child sees for `export -f name`)
is the function layout text with these changes:

- it starts with `() { ` (no name) and the first body line follows on the
  same line, so the first line reads `() {  ` + first command;
- wherever function layout would start a line with indentation (any depth
  ≥ 1), the export text puts exactly **one** space;
- the closing `}` is at the start of its line, followed by the
  function's own redirections if any;
- text that is not indentation is untouched: here-document bodies,
  the text of command substitutions (which keep their own 4-space
  indentation), and the fixed spaces after `|`, `&&` and `&` of §8.3;
- the gap before `then`/`do` after a here-document (§8.3) is empty for
  `if` and one space for `while`/`until`.

```
f() { a; if b; then c; fi; { d; }; ( e; f ); cat <<E
x
E
echo $(g;h
i) & }
export -f f
⇒ (env shows)
BASH_FUNC_f%%=() {  a;
 if b; then
 c;
 fi;
 {·
 d
 };
 ( e;
 f );
 cat <<E
x
E

 echo $(g; h
i) &
}
```

```
h() if a; then b; fi > /dev/null      ⇒  BASH_FUNC_h%%=() {  if a; then
                                           b;
                                           fi > /dev/null
                                          }
k() { :; } 2>/dev/null                ⇒  BASH_FUNC_k%%=() {  :
                                          } 2> /dev/null
```

(In the second block each output line starts at the column of `B` or of
the single space before `b`; the space at the start of ` b;` and
` fi > /dev/null` is the one-space indentation.)

In POSIX mode nested functions lose the `function` keyword as in
`declare -f` (§9.2): `n() { n2() { :; }; }` exports as

```
BASH_FUNC_n%%=() {  n2 ()·
 {·
 :
 }
}
```

### 3.4 Substitution layout

The command inside `$(...)`, `<(...)` and `>(...)` is printed afresh,
whatever surrounds it:

- it starts at indentation 0 (its nested bodies are at 4, 8, ...), even
  when the substitution sits deep inside an indented function body;
- it uses the plain layout (brace groups and subshells on one line),
  except that a function defined inside it is printed in function layout;
- **newlines between list elements are kept**: where the source
  separated two elements by a newline, the text has a newline (with no
  indentation) instead of `; `. Elements separated by `;` still get `; `.
  In a function layout nested inside the substitution, a newline
  separator becomes a newline in place of the `;`, followed by the usual
  newline and indentation, which leaves an empty line;
- a newline right after `&`, `&&`, `||` or `|` is not kept;
- a trailing `;` or newline at the end is dropped, and blank lines and
  comments disappear;
- if the printed text begins with `(` a space is put after the opening
  `$(`, `<(` or `>(` (so that `$( (a) )` does not turn into `$((`).

```
f() { if :; then
  echo $(while a; do b; done) $({ a; b; }) $(a && b || c &) $( (a; b) ) $(a
b
c) $(f() { x; }; f)
fi; }
⇒
f ()·
{·
    if :; then
        echo $(while a; do
    b;
done) $({ a; b; }) $(a && b || c &) $( ( a; b )) $(a
b
c) $(function f ()·
{·
    x
}; f);
    fi
}
```

```
echo $(if a
then b
c
fi) $(a; b
c; d

e) $(a &
b) $(a;) $(a
) $( ) $(#c
) $(f() { a
b; })
⇒
echo $(if a; then
    b
c;
fi) $(a; b
c; d
e) $(a & b) $(a) $(a) $() $() $(function f ()·
{·
    a

    b
})
```

A `case` inside a substitution keeps its first item on the `case` line:
`$(case a in a) b;; c) d;; esac)` ⇒ `$(case a in a)`, newline,
`        b`, `    ;;`, `    c)`... (the later items start their own lines
as usual).

Other cases: `$(  x  )` ⇒ `$(x)`, `$(<file)` and `$( <file )` ⇒
`$(< file)`, `<( a ;b )` ⇒ `<(a; b)`, `$( ((1)) )` ⇒ `$( ((1)))`,
`$( (a) | b)` ⇒ `$( ( a ) | b)`.

## 4. Words

A word is printed as it was written, quotes included, with these
exceptions.

### 4.1 Conversions done by the parser

- `$'...'` is decoded and printed as a single-quoted string: `$'e\tf'` ⇒
  `'e→f'`, `$'x\ny'` ⇒ `'x` newline `y'`. A single quote inside becomes
  `'\''`: `$'a\'b'` ⇒ `'a'\''b'`. A NUL ends the string: `$'a\0b'` ⇒
  `'a'`. Control bytes and UTF-8 from `\u` escapes are output raw:
  `$'\u00e9'` ⇒ `'é'`. `$''` ⇒ `''`. This also happens inside `${...}`:
  `${x:-$'q\tr'}` ⇒ `${x:-'q→r'}`.
- `$"..."` loses its `$`: `$"g h"` ⇒ `"g h"`, `$"a$x"` ⇒ `"a$x"`.
- Inside double quotes `$'x'` and `$"y"` are not special and stay.
- Line continuations are removed: `"a\` newline `b"` ⇒ `"ab"`; but
  `'x\` newline `y'` stays as written.

### 4.2 Kept as written

Single and double quotes, backslashes (`\x\ y`, `\$x`, `\\`, `\'`,
`\"`), `$x`, `${...}` in every form (`${x:-y z}`, `${#a[@]}`,
`${x//a/b}`, `${!x}`, `${x@Q}`, `${#}`), `$((1 +  2))` with its inner
spacing, `$[3+4]`, globs and extended globs (`*.c`, `[ab]`, `@(a|b)`,
`!(x)`), braces (`{a,b}`), tildes (`~`, `~/x`, `~user/x`, `a=~/b:~/c`),
`"$@"`, `"${@:2}"`.

Backquotes are kept byte for byte, including newlines and nested
escaped backquotes: `` `c  d` `` ⇒ `` `c  d` ``, `` `g;h $(i;j)` `` ⇒
`` `g;h $(i;j)` ``.

### 4.3 Laid out again

Every `$(...)`, `<(...)` and `>(...)` is printed again in substitution
layout (§3.4), wherever it is: in a plain word, in double quotes, inside
`${...}`, inside `$((...))`, in an array subscript, in a `for ((...))`
expression, in a `case` word or pattern, in `[[ ]]`, in `(( ))`:

```
echo $(( $(a;b) + 1 )) ${x[$(a;b)]} a[$(c;d)]=1 "${x:-"$(e;f)"}" $"t$(u;v)" ${y/$(z;z)/}
⇒
echo $(( $(a; b) + 1 )) ${x[$(a; b)]} a[$(c; d)]=1 "${x:-"$(e; f)"}" "t$(u; v)" ${y/$(z; z)/}
```

The text around the substitution, inside `$((...))` for instance, keeps
its spacing.

### 4.4 Assignments and arrays

An assignment prints as `name=value`, `name+=value`, `name[sub]=value`
with the value word as written. A compound array value is printed as
`(` + the elements as written, separated by single spaces + `)`;
newlines and comments between elements are dropped, as are the spaces
after `(` and before `)`. An element `[k]=v` or `[k]+=v` keeps its form.

```
a=( 1   2
 # c
 3 ) b=(); c=( [a]=1 [b]+=2 ); local -a e=(a 'b c'); declare f=$(g) ;
⇒
    a=(1 2 3) b=();
    c=([a]=1 [b]+=2);
    local -a e=(a 'b c');
    declare f=$(g);
```

## 5. Simple commands and redirections

### 5.1 Order

A simple command prints its assignments, then its words, then its
redirections, each separated by one space, whatever order they had in
the source:

```
>x echo a; a=1 >x; 2>&1 >y b
⇒
    echo a > x;
    a=1 > x;
    b 2>&1 > y;
```

A command that is only redirections prints them alone: `>/dev/null` ⇒
`> /dev/null`.

### 5.2 Each redirection

`N` is the file descriptor number as written; it is printed only when it
differs from the operator's default (0 for input operators, 1 for output
operators), except where the table says "always".

| Source | Printed |
|---|---|
| `>f`, `1>f`, `N>f` | `> f`, `> f`, `N> f` |
| `<f`, `0<f`, `N<f` | `< f`, `< f`, `N< f` |
| `>>f`, `N>>f` | `>> f`, `N>> f` |
| `>\|f`, `1>\|f`, `N>\|f` | `>\| f`, `>\| f`, `N>\| f` |
| `<>f`, `0<>f`, `1<>f` | `<> f`, `<> f`, `1<> f` |
| `&>f`, `&>>f` | `&> f`, `&>> f` |
| `>&2`, `>& 2`, `1>&2`, `2>&1` | `1>&2`, `1>&2`, `1>&2`, `2>&1` (number always) |
| `<&0`, `<&3`, `2<&3` | `0<&0`, `0<&3`, `2<&3` (number always) |
| `>&-`, `<&-`, `2<&-`, `3<&-` | `1>&-`, `0>&-`, `2>&-`, `3>&-` (number always, always `>&-`) |
| `>&3-`, `<&3-`, `4>&3-`, `5<&6-` | `1>&3-`, `0<&3-`, `4>&3-`, `5<&6-` (number always) |
| `>&$fd`, `1>&$fd`, `2>&$fd`, `3>&"$p"` | `>&$fd`, `>&$fd`, `2>&$fd`, `3>&"$p"` (word target: no space, number only if not default) |
| `<&$fd`, `0<&$fd`, `3<&$p` | `<&$fd`, `<&$fd`, `3<&$p` |
| `>&file`, `>&"x"`, `2>&x` | `>&file`, `>&"x"`, `2>&x` |
| `<<<w`, `0<<<w`, `N<<<"s"` | `<<< w`, `<<< w`, `N<<< "s"` |
| `<<E`, `<<-E`, `0<<E`, `3<<E` | `<<E`, `<<-E`, `<<E`, `3<<E` (§8) |
| `{v}>f`, `{v}>>f`, `{v}<>f`, `{v}>\|f`, `{v}<<<x` | `{v}> f`, `{v}>> f`, `{v}<> f`, `{v}>\| f`, `{v}<<< x` |
| `{v}>&3`, `{v}<&3`, `{v}>&3-`, `{v}<&4-`, `{v}>&$q`, `{u}<&"$p"` | as written |
| `{v}>&-`, `{w}<&-` | `{v}>&-`, `{w}>&-` |
| `{v}<<E` | `{v}<<E` |

The target word is printed as written (§4): `> "q u"`, `2> $f`,
`< 'a b'`, `2>> "${x}"`.

`|&` adds ` 2>&1` to the redirections of the command on its left (after
the ones it already has): `a | b |& c` ⇒ `a | b 2>&1 | c`.

Parsing notes visible in the output: `2&>x` is the word `2` then `&> x`;
`{f6}&>x` is the word `{f6}` then `&> x` (so it moves before the other
redirections); `>&file` (a non-number word) is kept apart from `&>file`.

```
a >x <y >>z 2>e 2>>e2 <>rw >|cl &>both &>>both2 >&2 2>&- <&0 3<&- 4>&3- 5<&6- {v}>f {w}<&- 10>x
⇒
a > x < y >> z 2> e 2>> e2 <> rw >| cl &> both &>> both2 1>&2 2>&- 0<&0 3>&- 4>&3- 5<&6- {v}> f {w}>&- 10> x
```

### 5.3 Redirections of compound commands

They follow the closing word, after one space: `} > x`, `) 2>&1`,
`fi < y`, `done >> z`, `]] > q`, `)) 2> /dev/null`, `esac > x`.

## 6. Pipelines and lists

- Pipeline: commands joined by ` | `. `|&` is printed as a `2>&1` on the
  left command and ` | ` (§5.2).
- `! pipeline` ⇒ `! ` + pipeline.
- `time pipeline` ⇒ `time ` + pipeline; `time -p pipeline` ⇒
  `time -p ` + pipeline. With `!`, the
  `time` comes first whatever the source order: `! time i` ⇒
  `time ! i`, `time ! j` ⇒ `time ! j`, `! time -p a | b` ⇒
  `time -p ! a | b`. `time -- a` prints
  `time -p a`. A `time` with no pipeline prints `time ` (with the
  trailing space), so in a list it shows as `time ;` and at the end of a
  body as `time·` or `time -p·`.
- And-or lists: ` && ` and ` || ` between pipelines, on one line even if
  the source broke the line after the operator.
- Lists: see the layouts (§3.1, §3.2). `&` at the end of an element:
  ` & ` before the next element, ` &` when it is the last one; then no `;`
  is added before `done`, `fi` or `}`.

```
f() { a | b |& c; ! d | e; time f; time -p g | h; time; ! time i; time ! j; time -p; }
⇒
f ()·
{·
    a | b 2>&1 | c;
    ! d | e;
    time f;
    time -p g | h;
    time ;
    time ! i;
    time ! j;
    time -p·
}
```

```
f() { while a; do b & done; if a & then b & fi; { c & }; }
⇒
f ()·
{·
    while a; do
        b &
    done;
    if a & then
        b &
    fi;
    {·
        c &
    }
}
```

In POSIX mode some of these parse differently, which shows in the
output: `! time -p a | b` stays `! time -p a | b` (here `time` is an
ordinary command), `time -- a` stays `time -- a`, and `time -p` alone
prints `time -p` (a simple command, no trailing space).

## 7. Compound commands

In the descriptions, `I` is the current indentation and `I+` one step
more. "Body" is a list printed with the separators of the current
layout (§3). "Terminated body" means: the body, then `;` after its last
element (unless that element ended with `&`), then a newline.

### 7.1 if / elif / else

```
if COND; then
I+ terminated body
[I else
I+ terminated body]
I fi
```

`COND` is a list printed with the current layout's separators at
indentation `I` (so in function layout a multi-command condition spans
several lines). After `COND` comes `; then`, or ` then` when it ended
with `&`.

**`elif` does not exist in the output**: `elif C; then B` becomes `else`
followed by a nested `if C; then B ... fi` one step deeper; a chain of
`elif`s nests further each time.

```
g() { if a; then b; elif c; then d; else e; fi; if a; b
c; then :; fi; }
⇒
g ()·
{·
    if a; then
        b;
    else
        if c; then
            d;
        else
            e;
        fi;
    fi;
    if a;
    b;
    c; then
        :;
    fi
}
```

Compound commands as conditions are printed in place:

```
if { a; b; }; then :; fi; if ( a ); then :; fi; if if a; then b; fi; then c; fi
⇒ (function layout)
    if {·
        a;
        b
    }; then
        :;
    fi;
    if ( a ); then
        :;
    fi;
    if if a; then
        b;
    fi; then
        c;
    fi
```

### 7.2 while / until

```
while COND; do
I+ terminated body
I done
```

Same for `until`. `COND` as for `if`; `while a & b; do` keeps the `&`.

### 7.3 for / select

```
for NAME in WORDS;
I do
I+ terminated body
I done
```

Note that `do` is on its own line here, unlike `while`. Words are printed
as written, separated by single spaces. Without `in`, the list is
`"$@"`: `for y; do` ⇒ `for y in "$@";`. With an empty list, `for z in;`
⇒ `for z in ;` (one space before the `;`). `select` is printed exactly
like `for`.

```
f() { for x in a b c; do echo $x; done; select t; do :; done; }
⇒
f ()·
{·
    for x in a b c;
    do
        echo $x;
    done;
    select t in "$@";
    do
        :;
    done
}
```

### 7.4 for (( ; ; ))

```
for ((E1; E2; E3))
I do
I+ terminated body
I done
```

Each expression is its raw source text with leading blanks removed and
trailing blanks kept; an empty (or all-blank) expression prints as `1`.

| Source | Printed head |
|---|---|
| `for ((i=0;i<3;i++))` | `for ((i=0; i<3; i++))` |
| `for ((;;))` | `for ((1; 1; 1))` |
| `for ((i=0;;))` | `for ((i=0; 1; 1))` |
| `for (( ; ; i++ ))` | `for ((1; 1; i++ ))` |
| `for ((  i = 0 ; i<2 ; i ++ ))` | `for ((i = 0 ; i<2 ; i ++ ))` |
| `for ((i=$(a;b);;))` | `for ((i=$(a; b); 1; 1))` |

### 7.5 case

```
case WORD in·
I+ PAT1 | PAT2)
I++ body                 (no terminator after its last element)
I+ ;;                    (or ;& or ;;&, as written)
...
I esac
```

- `case WORD in` is followed by a trailing space.
- Patterns are printed as written, joined by ` | `; a leading `(` before
  the pattern list is dropped.
- An item with an empty body has an empty line (no spaces at all) in
  place of the body.
- The last item gets `;;` even when the source omitted it before `esac`.
- `case x in esac` (no items) prints `case x in·` then `I esac`.

```
f() { case $x in a) echo a;; b|c) echo b; echo c;& (d) ;;& *) ;; esac; case y in esac; }
⇒
f ()·
{·
    case $x in·
        a)
            echo a
        ;;
        b | c)
            echo b;
            echo c
        ;&
        d)

        ;;&
        *)

        ;;
    esac;
    case y in·
    esac
}
```

The layout is the same in plain layout (with plain separators inside
item bodies: `b; c`).

### 7.6 Brace groups

Function layout:

```
{·
I+ body
I }
```

The `{` is on the current line (as a list element it starts a line;
after `!`, `&&`, `coproc NAME`, `if` it follows on the same line), and
there is no `;` after the last element.

Plain and substitution layout: `{ ` + body + `; }`, or `{ a & }` when the
last element ended with `&`.

### 7.7 Subshells

`( ` + body + ` )` in every layout. In function layout the separators
inside are still `;` + newline + indentation at the **current** level
(the subshell does not indent):

```
f() { ( a; b ); ( if a; then b; fi; c ); (e) & ( f; g ) | h; }
⇒
f ()·
{·
    ( a;
    b );
    ( if a; then
        b;
    fi;
    c );
    ( e ) & ( f;
    g ) | h
}
```

### 7.8 (( ))

`((` + the raw text between the parentheses + `))`: `(( x = 1 + 2 ))`
⇒ `(( x = 1 + 2 ))`, `((y++))` ⇒ `((y++))`, a newline inside is kept.
Only `$(...)` inside is laid out again: `(( $(a;b) ))` ⇒ `(( $(a; b) ))`.

### 7.9 [[ ]]

The conditional expression is rebuilt from its tree, so spacing is
normalized: `[[ ` + expression + ` ]]`.

- Binary tests: `L OP R` with single spaces (`[[ $a<$b ]]` ⇒
  `[[ $a < $b ]]`, `[[ -f x||-d y ]]` ⇒ `[[ -f x || -d y ]]`).
- Unary tests: `OP ARG` (`-f x`, `-o x`, `-z ""`).
- A word alone becomes `-n WORD`: `[[ a ]]` ⇒ `[[ -n a ]]`,
  `[[ "a" ]]` ⇒ `[[ -n "a" ]]`, `[[ $x ]]` ⇒ `[[ -n $x ]]`.
- `!` ⇒ `! EXPR`; two `!` in a row cancel: `[[ ! ! a ]]` ⇒ `[[ -n a ]]`.
- Parentheses from the source are kept as `( EXPR )`; none are added:
  `[[ a || b && c ]]` ⇒ `[[ -n a || -n b && -n c ]]`.
- Words keep their quoting (`[[ a =~ "b"c(d)\ e ]]` stays as is).

```
[[ (a || b) && c ]]; [[ ! a && ! (b) ]]; [[   -n   $a   ]]
⇒
[[ ( -n a || -n b ) && -n c ]];
[[ ! -n a && ! ( -n b ) ]];
[[ -n $a ]]
```

### 7.10 coproc

- Simple command: `coproc ` + command (no name): `coproc cat`.
- Compound command: `coproc NAME ` + command; without a name, `COPROC`:
  `coproc ( b )` ⇒ `coproc COPROC ( b )`,
  `coproc while :; do :; done` ⇒ `coproc COPROC while :; do` ...
- Redirections follow the compound command.

```
f() { coproc NAME { cat; }; coproc W ( a ); coproc C { a; } > x 2>&1; }
⇒
f ()·
{·
    coproc NAME {·
        cat
    };
    coproc W ( a );
    coproc C {·
        a
    } > x 2>&1
}
```

## 8. Here-documents

### 8.1 The operator

`<<` or `<<-`, then the delimiter, with no space. If any part of the
delimiter was quoted in the source (`'E'`, `"E"`, `\E`, `E"x"`,
`E\ F`), the printed delimiter is the unquoted delimiter enclosed in
single quotes (a `'` inside becomes `'\''`); otherwise it is printed as
written (`<<$v` stays `<<$v`).

| Source | Printed |
|---|---|
| `<<E` | `<<E` |
| `<<-'E'` | `<<-'E'` |
| `<< "E3"` | `<<'E3'` |
| `<<\E1` | `<<'E1'` |
| `<<E"x"` | `<<'Ex'` |
| `<<"a'b"` | `<<'a'\''b'` |
| `<<E\ F` | `<<'E F'` |
| `<<''` | `<<''` |

### 8.2 The body

The body is printed as stored: unexpanded (`$x`, `` `y` ``, `$(z)`,
`\$` kept as is), and for `<<-` with its leading tabs already removed.
It is followed by the unquoted delimiter on a line of its own and a
newline. With an empty delimiter that last line is empty.

### 8.3 Where bodies go, and the lost semicolons

Bodies are not printed right after the operator. They wait ("pending")
until the printer reaches the next point listed below, where they are
written in the order of their operators. Writing them ("flushing") also
sets a flag, "skip", whose effect is described after the table.

| Point reached with bodies pending | Function layout prints | Plain layout prints | Sets skip |
|---|---|---|---|
| list separator (`;` or newline) | newline, bodies, newline, indentation, next element (no `;`) | newline, bodies, space, next element | yes |
| end of a `then`/`else`/`do` body or of a case item | newline, bodies, newline, indentation, closing word | same | yes |
| end of a brace group | newline, bodies, newline, indentation, `}` | newline, bodies, ` }` | no (cleared) |
| end of a subshell | newline, bodies, ` )` | same | no (cleared) |
| `if`/`while`/`until` condition end | newline, bodies, GAP, `then`/`do` (no `;`) | same | no (cleared) |
| `\|` | ` \|`, newline, bodies, 2 spaces, next command | same | yes |
| `&&`, `\|\|` | ` && ` (trailing space), newline, bodies, 1 space, next | same | yes |
| `&` followed by another element | ` &`, newline, bodies, 2 spaces, next element | same | yes |
| `&` as last element | ` &`, newline, bodies, 1 space, then the usual newline | same | yes |
| end of a `$(...)` | newline, bodies, `)` | | |
| end of the whole text (`$BASH_COMMAND`, job text) | newline, bodies | | |

Effect of skip: the next **list separator** is printed without its `;`
(function layout: just newline and indentation; plain layout: just a
space). Then skip is cleared. Skip is also cleared, without effect, when:

- a redirection is printed (any kind, in any later command);
- a `}` or `)` closes a group or subshell;
- an `if`/`while`/`until` condition ends: if skip was set (and nothing is
  pending), the condition end prints `;` + GAP + `then`/`do` instead of
  `; then`/`; do`.

GAP, the text put before `then`/`do` in those two cases, depends on the
keyword and the layout:

| | function layout | plain layout | export layout |
|---|---|---|---|
| `if` | 4 spaces, at any depth | 4 spaces, at any depth | nothing |
| `while`, `until` | the current indentation (4 per depth, the function body being depth 1) | the current indentation (0 at top level, 4 per depth) | one space (the export indentation) |

So in function layout an `if` three levels deep still gets `····then`,
while a `while` at the same depth gets its full indentation; at the top
level of `--pretty-print`, `while cat <<A; do` gives `do` at the start of
the line after the body, and `cat <<A | while y; do` gives `  while y;do`.

Skip is **not** cleared by `fi`, `done`, `esac`, `;;`, `else`, the head
of a `for`, the `;` that terminates a `then`/`do` body, or `&`/`&&`/`|`.

Examples (function layout):

```
f1() { cat <<A; a; b; c
1
A
}
⇒
f1 ()·
{·
    cat <<A
1
A

    a
    b;
    c
}
```

```
f3() { cat <<A && a; b
1
A
}
⇒
f3 ()·
{·
    cat <<A &&·
1
A
 a
    b
}
```

```
f8() { cat <<A | b | c; d
1
A
}
⇒
f8 ()·
{·
    cat <<A |
1
A
  b | c
    d
}
```

```
f6() { while cat <<A; do b; done; c
1
A
}
⇒
f6 ()·
{·
    while cat <<A
1
A
    do
        b;
    done;
    c
}
```

```
q4() { cat <<A &
1
A
}
⇒
q4 ()·
{·
    cat <<A &
1
A
·
}
```

```
e5() { if :; then cat <<A; fi; b; c; d
1
A
}
⇒
e5 ()·
{·
    if :; then
        cat <<A
1
A

    fi
    b;
    c;
    d
}
```

```
e6() { while :; do cat <<A; x; done; b; c; d       (the `;` after x is a
1                                                    body terminator: kept;
A                                                    skip survives done)
}
⇒
e6 ()·
{·
    while :; do
        cat <<A
1
A

        x;
    done
    b;
    c;
    d
}
```

```
a5() { if :; then cat <<A; elif x; then y; z; fi; c; d
1
A
}
⇒
a5 ()·
{·
    if :; then
        cat <<A
1
A

    else
        if x;    then
            y;
            z;
        fi;
    fi;
    c;
    d
}
```

```
s1() { cat <<A; b >x; c; d        (a redirection clears skip)
1
A
}
⇒
s1 ()·
{·
    cat <<A
1
A

    b > x;
    c;
    d
}
```

```
e9() { cat <<A; cat <<B; b; c; d
1
A
2
B
}
⇒
e9 ()·
{·
    cat <<A
1
A

    cat <<B
2
B

    b
    c;
    d
}
```

More cases (case items, nested groups, pipes into loops, operators
before groups) are in `tests/compat/print_spec_heredoc.sh`.

Plain layout (`--pretty-print`):

```
cat <<A; b; c                       ⇒  cat <<A
1                                       1
A                                       A
                                         b c
{ cat <<A; }; b; c                  ⇒  { cat <<A
1                                       1
A                                       A
                                         }; b; c
if :; then cat <<A; fi; b; c        ⇒  if :; then
1                                           cat <<A
A                                       1
                                        A

                                        fi b; c
while cat <<A; do x; done; y; z     ⇒  while cat <<A
1                                       1
A                                       A
                                        do
                                            x;
                                        done; y; z
```

(Right column: ` b c` and ` }; b; c` start with one space.)

In `$BASH_COMMAND` and in job texts, a command with a here-document ends
with its body: `: <<E` ⇒ `: <<E` newline `body` newline `E` newline; a
background job shows ` &` after that, on a line of its own.

## 9. Function definitions

### 9.1 Shape

```
NAME ()·
I{·
I+ body
I}[ REDIRECTIONS]
```

- The keyword `function` and the original form (`function f`, `f()`,
  `function f()`) are not kept for the top-level function of `declare -f`
  and `type`: always `NAME ()` followed by a trailing space.
- Exception: a name that reads as an assignment (`a=2`, `a+=1`,
  `a[1]=x`, `b=`; not `=a` or `1=2`) is always printed with `function`
  before it, in POSIX mode too, so that the text reads back as a
  definition: `function a=2 ()·`.
- If the body is not a brace group (`f() ( : )`, `f() [[ a ]]`,
  `f() (( 1 ))`, `f() if ...; fi > /dev/null`, `f() for ...`), it is
  wrapped: the compound command, with its own redirections, becomes the
  only element of a brace-group body.
- Redirections written after a brace-group body (`f() { :; } 3>x`) print
  after the closing brace: `} 3> x`.

```
f17() ( : ; x )     ⇒  f17 ()·         f20() if a; then b; fi >/dev/null 2>&1  ⇒  f20 ()·
                       {·                                                         {·
                           ( :;                                                       if a; then
                           x )                                                            b;
                       }                                                              fi > /dev/null 2>&1
                                                                                  }
f21() { :; } 3>x    ⇒  f21 ()·         f22() ( : ) > x   ⇒  f22 ()·
                       {·                                   {·
                           :                                    ( : ) > x
                       } 3> x                               }
```

### 9.2 Nested definitions and the `function` keyword

A function definition printed as part of another command is preceded by
`function ` in these places:

- inside a function body printed by `declare -f`, `type`, `typeset -f`,
  `export -f` (environment value);
- in `$BASH_COMMAND` (e.g. the text of a subshell in an ERR trap) and in
  job texts;
- inside any `$(...)`, even within `--pretty-print`.

It is **not** added:

- in POSIX mode (`set -o posix` at the time of printing) in any of them;
- by `--pretty-print`, outside of substitutions.

The nested definition uses function layout at the current indentation;
its `{` starts a new line at that indentation.

```
f15() { inner() { echo in; }; function inner2 { :; }; function inner3() ( : ); }
⇒
f15 ()·
{·
    function inner ()·
    {·
        echo in
    };
    function inner2 ()·
    {·
        :
    };
    function inner3 ()·
    {·
        ( : )
    }
}
```

and with `set -o posix` the same function prints `inner ()·`,
`inner2 ()·`, `inner3 ()·` without the keyword.

In plain layout (pretty-print, job text, BASH_COMMAND) a function
definition inside a brace group sits inline: `{ i() { :; }; }` ⇒

```
{ i ()·
{·
    :
}; }
```

### 9.3 The builtins

- `declare -f NAME...`, `typeset -f NAME...`: the function text, then a
  newline. With no names, every function sorted by name, and after each
  one whose attributes are set, a line `declare -fx NAME`,
  `declare -fr NAME` or `declare -frx NAME`. `declare -fp NAME` also
  prints that line; `declare -f NAME` does not.
- `type NAME`: `NAME is a function`, newline, then the function text.
  `type -a` the same. `type -t` prints `function`.
- `export -f` and `readonly -f` without names: like `declare -f`
  restricted to those functions, each followed by its attribute line.

## 10. bash --pretty-print FILE

bash parses FILE and prints each top-level command instead of running it
(the exit status is 0; on a syntax error it prints the error and exits
with 1). Extra arguments are ignored; `-c` is not affected (it runs the
command). With no file, standard input is read.

- Each top-level command (a complete line, e.g. `a; b`, `j & k`,
  `l &`) is printed in plain layout followed by a newline. A function
  definition at top level is printed in function layout without the
  `function` keyword.
- Each run of lines holding no command (blank lines, comment lines, a
  `#!` line) is printed as one empty line.
- The output always ends with one empty line: a final run of empty lines
  merges with it, and an empty file prints just a newline.
- `--posix` changes nothing visible in the layout; a function defined
  inside a `$(...)` then loses its `function` keyword (§9.2).

```
a; b
c
{ d; e; }
{ f
g; }
if x; then y; fi
( h; i )
j & k
f() { x; }
# comment
for i in 1; do :; done; echo $({ a
b; })
l &
⇒
a; b
c
{ d; e; }
{ f; g; }
if x; then
    y;
fi
( h; i )
j & k
f ()·
{·
    x
}

for i in 1;
do
    :;
done; echo $({ a
b; })
l &
(empty line)
```

```
a                  ⇒  a
(empty)               (empty)
# c1                  b
b # c2                (empty)
(empty)               c
(empty)               (empty)
c                     d
#!x                   if x; then
d; # e                    z;
if x; then # y        fi
  z # w               (empty)
fi
```

Plain layout inside loops: a newline between commands of a body becomes
`; `:

```
while a; do b
c; d
e
done
⇒
while a; do
    b; c; d; e;
done
```

## 11. Job texts (jobs, fg, reports)

A job's text is printed in plain layout. `jobs` shows it after the
state column, followed by ` &` for background jobs; `fg` prints it alone
(no `&`) before resuming the job; the report of a foreground job killed
by a signal shows it too.

What the text is:

- For a background and-or list with `&&`/`||`, a `time` pipeline, or a
  single compound command (with or without `!`): the printed command,
  `!` included. `! R && R &` ⇒ `! R && R &`; `! { R; } &` ⇒
  `! { R; } &`; `time R | R &` ⇒ `time R | R &`;
  `time -p R 2>/dev/null &` ⇒ `time -p R 2> /dev/null &`.
- For a pipeline of several commands, or a single simple command, each
  process has its own text, and the job text is those texts joined by
  ` | `; a leading `!` is lost: `! R | R &` ⇒ `R | R &`, `! R &` ⇒
  `R &`. `jobs -l` shows one line per process, the later ones as
  `| text`.
- A `coproc`: `coproc NAME BODY` for a compound body, `coproc CMD` for a
  simple command (no name), e.g. `coproc G { read -t 10 -r x; } &`,
  `coproc R &`.

```
R $'a\tb' "q  $x" 'z' >/dev/null 2>&1 <<<"x  y" &   ⇒ R 'a→b' "q  $x" 'z' > /dev/null 2>&1 <<< "x  y" &
a=(1 2) R 3>&- &                                     ⇒ a=(1 2) R 3>&- &
R | R 2>/dev/null |& R &                             ⇒ R | R 2> /dev/null 2>&1 | R &
R |& { R; R; } > /dev/null &                         ⇒ R 2>&1 | { R; R; } > /dev/null &
{ R
R; } &                                               ⇒ { R; R; } &
R $(echo  x) "$(R;R)" &                              ⇒ R $(echo x) "$(R; R)" &
```

Multi-line examples (`jobs` lines):

```
[16]   Running                    while R; do
    R; R;
done &
[17]   Running                    if R; then
    R;
fi | R &
[18]   Running                    for i in 1;
do
    R | R;
done | R &
[19]   Running                    case x in·
    x)
        R
    ;;
esac &
[23]   Running                    R <<E
body
E
 &
[24]-  Running                    { function f ()·
{·
    R
}; f; } &
```

Report of a killed foreground job (pid replaced by `PID`):

```
( kill -9 $BASHPID )
⇒ sh: line 1: PID Killed                     ( kill -9 $BASHPID )
f() { ( kill -9 $BASHPID; echo  "x" ) > /dev/null; }; f
⇒ sh: line 2: PID Killed                     ( kill -9 $BASHPID; echo "x" ) > /dev/null
if :; then kill -9 $BASHPID; fi | { kill -9 $BASHPID; }
⇒ sh: line 3: PID Killed                     if :; then
    kill -9 $BASHPID;
fi
     118011                          | { kill -9 $BASHPID; }
```

For a pipeline the first line carries the first process's text and each
later process gets a line with its pid right-aligned, padding, `| ` and
its text (the test replaces pids with `PID`).

`fg` (with `set -m`): `{ read -t 0.2 x; echo  done; } < /dev/zero &`
then `fg` prints `{ read -t 0.2 x; echo done; } < /dev/zero`.

## 12. $BASH_COMMAND

The DEBUG trap runs before simple commands and before some compound
commands; `$BASH_COMMAND` holds, in plain layout:

| Command | `$BASH_COMMAND` |
|---|---|
| simple command | its text, see the examples below |
| simple command with a here-document | `: <<E` newline `body` newline `E` newline |
| `for NAME in WORDS` | `for NAME in WORDS` with the words as written (`for i in a "b  c" $x`), before **each** iteration (not when the list is empty); `for i;` ⇒ `for i in "$@"` |
| `select NAME in WORDS` | `select s in a`; no list ⇒ `select t in "$@"`; empty list ⇒ `select u in·` (trailing space) |
| `for ((E1; E2; E3))` | `((E1))` once, then `((E2))` before each test and `((E3))` after each iteration; each expression trimmed of leading blanks, trailing blanks kept, empty ⇒ `1`: `for ((i=0;  i<1 ;i++))` gives `((i=0))`, `((i<1 ))`, `((i++))`; `for ((;;))` gives `((1))`, `((1))` |
| `case WORD in` | `case WORD in·` (trailing space): `case $x  in` ⇒ `case $x in·` |
| `[[ ... ]]` | normalized as in §7.9: `[[  $x == 1  ]]` ⇒ `[[ $x == 1 ]]` |
| `(( ... ))` | raw: `(( x  + 1 ))` ⇒ `(( x  + 1 ))` |
| function call | the call as a simple command: `f`. With `set -T`, the trap runs once more on entering the function (still `f`), then for each command of the body |
| `if`, `while`, `until`, `{ }`, `( )`, `time`, `!`, pipelines | no DEBUG of their own; their inner simple commands get it (`\|&` shows as `2>&1` on the left one: `true 2>&1 \| : \|& :` gives `true 2>&1`, `: 2>&1`, `:`) |

Simple commands (DEBUG trap printing `[$BASH_COMMAND]`):

```
echo  "a  b"  $'c\td'   >/dev/null  2>&1      ⇒ [echo "a  b" 'c→d' > /dev/null 2>&1]
x=1   y=(1  2)                                ⇒ [x=1 y=(1 2)]
x=$(  a ;b ) y=`c  d` 2>/dev/null             ⇒ [x=$(a; b) y=`c  d` 2> /dev/null]
: <<<"$x"  >&2 3<&0 {v}>&2                    ⇒ [: <<< "$x" 1>&2 3<&0 {v}>&2]
eval 'echo  e'                                ⇒ [eval 'echo  e'] then [echo e]
```

A subshell `( ... )` sets `$BASH_COMMAND` to its own text (one line in
plain layout, with its redirections) as it starts, without a DEBUG trap.
This shows in an ERR trap that the subshell's failure triggers in the
parent:

```
trap 'echo "err [$BASH_COMMAND]"' ERR
( : ) < /nonexistent 2>/dev/null   ⇒ err [( : ) < /nonexistent 2> /dev/null]
( a=1;  false )                    ⇒ err [( a=1; false )]
( ( exit 4 ) )                     ⇒ err [( ( exit 4 ) )]
( if :; then :; fi; false )        ⇒ err [( if :; then
                                          :;
                                      fi; false )]
( k() { :; }; false )              ⇒ err [( function k ()·
                                      {·
                                          :
                                      }; false )]
x=$( exit 6 )                      ⇒ err [x=$(exit 6)]
```

(the continuation lines of the multi-line values start at column 0 in
the real output; they are shifted here for reading.)

A failing `{ ...; } < /nonexistent` or `if ... fi < /nonexistent` does not
change `$BASH_COMMAND`: the ERR trap sees the previous value.

## 13. Words in messages and traces

- `ambiguous redirect` and `Bad file descriptor` name the redirection
  target as written: `echo hi > $a` ⇒ `$a: ambiguous redirect`;
  `> "${a}"x$a` ⇒ `"${a}"x$a: ambiguous redirect`; `echo >&$b` (b=7) ⇒
  `$b: Bad file descriptor`.
- `a[ $i + 1 ]=x echo hi` ⇒ `` `a[ $i + 1 ]': not a valid identifier ``
  (subscript raw).
- `${x:1:LEN}` with a negative length names LEN as written, with
  substitutions laid out again: `${x:1:-5}` ⇒ `-5: substring
  expression < 0`; `${x:1: $(echo -5;:) }` ⇒ ` $(echo -5; :) : substring
  expression < 0`; `${x:1:"-5"}` ⇒ `"-5": ...`.
- `set -x` shows loop and case heads with the words as written:
  `+ for i in a "b  c" $x` (before each iteration), `+ select s in a $x`,
  `+ case $x in` (no trailing space, unlike `$BASH_COMMAND`); the arithmetic
  for prints the expressions as `+ (( i=0 ))`, `+ (( i<1  ))`,
  `+ (( i++ ))` (leading blanks trimmed, a space after `((` and before
  `))`, trailing blanks kept); `y=(1  $x)` traces as `+ y=(1 $x)`.
  `[[ ]]` and `(( ))` traces show expanded values and are not printer
  output.
- `trap -p` prints the trap string as given, not reparsed:
  `trap 'a;   b' EXIT; trap -p EXIT` ⇒ `trap -- 'a;   b' EXIT`.

## 14. What remains unsure

- The here-document rules of §8.3 were inferred from the cases in
  `print_spec_heredoc.sh` and `print_spec_pretty.sh`. Combinations not
  covered there (bodies pending across several nesting levels at once,
  here-documents inside `select`/`for` word lists or `case` words, a
  here-document in the condition of an `elif`, several `&` in a row
  after one) may differ.
- The export layout after a flushed here-document (§3.3, last bullet) was
  seen for `if`, `while` and `until` conditions and pipes into them;
  other connectors were not tried there.
- `fg` and the reports of stopped jobs were only checked for the simple
  cases above, since they need job control.
- Under `set -T`, subshells and pipelines elements run the DEBUG trap in
  the child; the order of those lines relative to the parent's is timing
  dependent and is not specified here.
- `false | ( exit 2 )` runs the ERR trap twice in bash; that is trap
  behaviour, not printing, and is left out of the tests.
