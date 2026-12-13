# Shell arithmetic: behaviour specification

This document says what azsh's arithmetic evaluator must do. It is the
only input for the rewrite of `src/arith.rs`. Every statement below was
checked by running `/bin/bash` 5.3 (or comes from POSIX); nothing was
taken from bash's sources or documentation. Where bash's behaviour could
not be pinned down, the text says so (see the last section).

Conventions: `→` gives what bash prints. In messages, `bash: line 1:` is
the usual shell prefix (script name or `$0`, then `line N:`); it is not
part of the evaluator's output and is left out where it does not matter.
"Blank" means space, tab or newline.

## 1. Where arithmetic is evaluated

| Context | Text given to the evaluator | Message prefix (after `line N: `) | On error |
|---|---|---|---|
| `$(( expr ))` (and the old form `$[ expr ]`) | `expr` after expansion (see 2) | none | line abandoned (7.6) |
| `(( expr ))` | `expr` after expansion | `((: ` | command fails, status 1 |
| `for (( e1 ; e2 ; e3 ))` | each part after expansion | `((: ` | the `for` command fails, status 1 |
| `let arg...` | each argument, separately | `let: ` | command fails, status 1 |
| `[[ a -eq b ]]` (also `-ne -lt -le -gt -ge`) | each operand | `[[: ` | command fails, status 1 |
| indexed array subscript `a[sub]`, `${a[sub]}`, `a[sub]=v`, `unset 'a[sub]'`, and any subscript met while evaluating | `sub` | none | back to top level (7.6) |
| `${x:off}`, `${x:off:len}` | `off`, `len` | `NAME: ` (e.g. `x: `, `a[@]: `, `@: `) | line abandoned |
| assignment to a variable with the integer attribute (`declare -i`) | the assigned value | none, or the builtin's name (`declare: `, `local: `, `export: `, `read: `, `printf: `) when a builtin assigns | back to top level |

`test`/`[` do **not** evaluate expressions: `[ x -eq 3 ]` → `[: x:
integer expected`, status 2. `printf %d` does not either.

`${x:off}` is evaluated only when `x` is set: with `x` unset,
`${x:1/0}` expands to nothing without an error.

## 2. What the evaluator receives

The shell expands the text first, the way a double-quoted string is
expanded: `$name`, `${...}`, `$(...)`, `` `...` ``, nested `$((...))`
are replaced, double quotes are removed, and a backslash removes the
special meaning of `$`, `` ` ``, `"`, `\`. Single quotes are not special:
they reach the evaluator and are an error there. So:

- `x=1+2; echo $(($x*2))` → `5` (text `1+2*2`), but `$((x*2))` → `6`
  (the value of `x` is evaluated as a whole, see 6).
- `$(("1" + 1))` → `2`; `$(('1'))` → `'1': arithmetic syntax error:
  operand expected (error token is "'1'")`.
- `$((\$x))` → `$x: arithmetic syntax error: operand expected (error
  token is "$x")`; `$(( \x ))` → token `\x `.

`let` arguments are ordinary words (expanded and quote-removed like any
command argument) and each is one expression: `let a = 1` evaluates
`a`, then `=` (an error).

`$((x))` with `x` unset under `set -u` is an evaluator error (section 6.3),
but `$(( $x ))` fails in the shell's own expansion, before arithmetic.

The evaluator works on bytes. Bytes outside ASCII are never part of a
token (`$((é))` → operand expected, token `é`).

## 3. Lexical structure

### 3.1 Blanks

Space, tab and newline separate tokens and are otherwise ignored.
Carriage return, vertical tab and form feed are not blanks: they are
unknown characters (3.6). An expression made only of blanks, or empty,
evaluates to 0 without error: `$(( ))` → `0`, `(( ))` → status 1,
`let ""` → status 1.

### 3.2 Numbers

A number token starts with a decimal digit and extends over every
following character in `0-9 a-z A-Z @ _ #`. It ends at the first other
character (an operator, a blank, `.`, ...). The whole token is then
converted; a character that does not belong is an error, not the start of
a new token: `12abc` → `value too great for base`.

Forms:

- `0x` or `0X` followed by digits: base 16. `0x` alone is 0
  (`$((0x+1))` → `1`).
- Another token starting with `0`: base 8 (`010` → 8, `0` and `00` → 0).
- Otherwise `B#digits`: the decimal number `B` before the first `#` is the
  base, 2 to 64. `B` is reduced modulo 2^64 like any value
  (`18446744073709551618#1` → base 2 → `1`). `10#08` → 8, the usual way
  to read numbers with leading zeros.
- Otherwise: base 10.

Digit values: `0`-`9` are 0-9, `a`-`z` are 10-35, `A`-`Z` are 36-61,
`@` is 62, `_` is 63. In a base of 36 or less, upper-case letters have
the same value as lower-case ones (`16#FF` = `16#ff` = 255, `36#Z` = 35);
above 36 they are distinct (`37#a` = 10, `37#A` = 36, `37#Z` is an error
because Z = 61). Hexadecimal uses the same table. A digit whose value is
not below the base is an error.

The value accumulates as `value * base + digit` with 64-bit wrap-around;
there is no overflow error: `9223372036854775808` →
`-9223372036854775808`, `99999999999999999999` → `7766279631452241919`,
`0x10000000000000000` → 0, `0xffffffffffffffff` → -1.

A sign is never part of a number: `-10#5` is `-(10#5)`; `10#-5` is the
token `10#` followed by `-5`.

Errors (the message format for these is special, see 7.4):

| Text | Message |
|---|---|
| a digit too large for the base, or a stray letter/`@`/`_` (`08`, `09`, `0xg`, `2#2`, `36#@`, `37#Z`, `1a`, `1_000`, `0b101`, `1e3`, `08#1`) | `value too great for base` |
| base outside 2..64 (`1#1`, `1#`, `65#1`, `100#1`) | `invalid arithmetic base` |
| a `#` in an octal or hex number, or a second `#` (`0#1`, `00#1`, `07#1`, `010#5`, `0x#`, `0x10#5`, `2#1#1`) | `invalid number` |
| no digit after `#` (`10#`, `64#`, `2#`, and `10#` in `10#+5`, `10# 5`) | `invalid integer constant` |

The checks run left to right over the token: `08#1` reports the `8`
(value too great) before reaching the `#`.

`1.5` is the number `1` followed by an unknown character `.` (invalid
arithmetic operator, token `.5`).

### 3.3 Identifiers and array references

An identifier is `[A-Za-z_][A-Za-z0-9_]*`. If `[` follows *immediately*
(no blank), the token is an array reference `name[subscript]` and extends
to the matching `]`; brackets nest (`a[b[1]]`). Without a matching `]` the
error is `bad array subscript` with the token starting at the name
(`$((a[1))` → `a[1: bad array subscript (error token is "a[1")`).
`a [1]` (with a blank) is `a` followed by an unknown character `[`.
After `]` comes the next token: `a[1]b` → `in expression`, token `b`;
`x[1][2]` → invalid arithmetic operator, token `[2]`.

Special parameters are not identifiers: `$((#))`, `$((@))` and `$(($))`
are `operand expected` errors.

### 3.4 Operators

Operators are read longest match first:

```
**  *=  *   /=  /   %=  %   +=  ++  +   -=  --  -
<<= <<  <=  <   >>= >>  >=  >   ==  =   !=  !
&&  &=  &   ||  |=  |   ^=  ^   ~   ?   :   ,   (   )
```

There is no `**=`: `x**=2` is `x ** =2` (operand expected, token `=2`).
Other consequences of longest match: `1 >>> 2` and `1 <> 2` give
`operand expected` at the extra `>`; `1 === 1` and `x &&= 1` at `= 1`;
`1 =< 2` is an assignment to `1`.

### 3.5 `++` and `--`

These two are context dependent:

1. Right after an identifier or array reference (blanks allowed in
   between), `++`/`--` is the postfix operator: `x ++` is `x++`.
   Consequences: `x++5` and `x--5` → `in expression`, token `5`;
   `x+++y` is `x++ + y`; `x---5` is `x-- - 5`.
2. Otherwise, if the next non-blank character after `++`/`--` starts an
   identifier, it is the prefix operator: `++ x` is `++x`.
3. Otherwise the first character alone is a `+` or `-` token and the
   second is read again as the start of the next token. So `++5` and
   `--5` are `+(+5)` and `-(-5)` (= 5); `---5` = -5; `5++5` is `5 + +5`
   = 10; `++(x)` and `--(x)` are `x`; `5++` → `operand expected`, token
   `+`; `(x)++` likewise.

`++x++` is `(++x)++`: the postfix operator's operand is not a variable,
which gives the message `++: assignment requires lvalue` with token `++`.

### 3.6 Unknown characters

Any other character (`;`, `.`, `[`, `]`, `{`, `}`, `\`, `'`, `"`, `$`,
`@`, `#`, carriage return, non-ASCII bytes...) cannot start a token. What
is reported depends on where it is found:

- where an operand is expected: `arithmetic syntax error: operand
  expected` (`1 + ;`, `$(([))`);
- where an operator is expected: `arithmetic syntax error: invalid
  arithmetic operator` (`1 ; 2`, `1 @`, `1.5`, `1 \ 2`, `x=$'1\r'` then
  `$((x+1))`).

## 4. Grammar

Lowest precedence first. "Left"/"right" is the associativity.

| Level | Operators | Assoc. |
|---|---|---|
| 1 | `,` | left |
| 2 | `=` `*=` `/=` `%=` `+=` `-=` `<<=` `>>=` `&=` `^=` `\|=` | right |
| 3 | `? :` | right |
| 4 | `\|\|` | left |
| 5 | `&&` | left |
| 6 | `\|` | left |
| 7 | `^` | left |
| 8 | `&` | left |
| 9 | `==` `!=` | left |
| 10 | `<` `<=` `>` `>=` | left |
| 11 | `<<` `>>` | left |
| 12 | `+` `-` (binary) | left |
| 13 | `*` `/` `%` | left |
| 14 | `**` | right |
| 15 | unary `-` `+` `!` `~`, prefix `++` `--` | (prefix) |
| 16 | postfix `++` `--` | |
| 17 | number, identifier, array reference, `( expr )` | |

Note that unary operators bind *tighter* than `**`, unlike in
mathematics: `-2**2` = 4, `-x**2` = 9 for x=3, `~1**2` = 4, `!0**2` = 1.
The right operand of `**` may itself start with a unary operator
(`2**-1` is `2 ** (-1)`).

As a grammar:

```
expr       := assign ( "," assign )*
assign     := LVALUE ASSIGN_OP assign | cond
cond       := lor [ "?" expr ":" cond ]
lor        := land ( "||" land )*
land       := bor ( "&&" bor )*
bor        := bxor ( "|" bxor )*
bxor       := band ( "^" band )*
band       := eq ( "&" eq )*
eq         := rel ( ("==" | "!=") rel )*
rel        := shift ( ("<" | "<=" | ">" | ">=") shift )*
shift      := add ( ("<<" | ">>") add )*
add        := mul ( ("+" | "-") mul )*
mul        := pow ( ("*" | "/" | "%") pow )*
pow        := unary [ "**" pow ]
unary      := ("-" | "+" | "!" | "~") unary | ("++" | "--") LVALUE | postfix
postfix    := LVALUE ("++" | "--") | primary
primary    := NUMBER | LVALUE | "(" expr ")"
LVALUE     := IDENT | IDENT "[" subscript "]"
```

Details that follow from it, all observed:

- The middle part of `?:` is a full expression, commas and assignments
  included: `1 ? 2, 3 : 4` → 3; `1 ? x=1 : 2` assigns. The last part is
  a `cond`, so an assignment there is an error: `1 ? 2 : x=3` parses as
  `(1 ? 2 : x) = 3` → `attempted assignment to non-variable`, token
  `=3`. Likewise `0 && x=1` is `(0 && x) = 1` (an error even though
  nothing is evaluated).
- `a = 1 ? 5 : 6` assigns 5; `0 ? 2 : 3, 4` → 4.
- Only a plain variable or array reference can be assigned or
  incremented. `1 = 2`, `(x) = 2`, `x++ = 3`, `++x = 3`, `x = 1 = 2` →
  `attempted assignment to non-variable`, token = the assignment
  operator and the rest (`= 2`, `+= 2`...).
- Parentheses never form an lvalue.
- After a complete expression only the end of the text may follow;
  anything else is `arithmetic syntax error in expression` with the
  token at that point (`1 2 3` → token `2 3`; `1)` → `)`;
  `1 ? 2 : 3 : 4` → `: 4`; `1 ! 2` → `! 2`).

## 5. Values and operators

All values are signed 64-bit integers. `+`, `-`, `*`, unary `-`, `++`,
`--`, `**` and `<<` wrap around modulo 2^64 (two's complement) without
error: `9223372036854775807+1` → `-9223372036854775808`;
`-(-9223372036854775808)` is itself; `9223372036854775807*2` → -2.

| Operator | Result |
|---|---|
| `/` | quotient truncated toward zero (`-7/2` = -3). Divisor 0: error `division by 0`. `-9223372036854775808 / -1` = `-9223372036854775808` (no error, no trap). |
| `%` | remainder with the sign of the left operand (`-7%3` = -1, `7%-3` = 1). Divisor 0: `division by 0`. `-9223372036854775808 % -1` = 0. |
| `**` | repeated multiplication with wrap-around (`2**63` = min, `2**64` = 0, `3**40` = -6289078614652622815). `x**0` = 1, including `0**0`. A negative exponent is the error `exponent less than 0`, whatever the base (`1**-5`, `(-1)**-1` included). |
| `<<`, `>>` | the shift count is taken modulo 64 (its low 6 bits; negative counts too): `1<<64` = 1, `1<<65` = 2, `1<<-1` = `1<<63` = min, `8>>-62` = `8>>2` = 2, `-8>>64` = -8. `>>` is arithmetic (keeps the sign): `-8>>1` = -4, `-1>>1` = -1. |
| `< <= > >= == !=` | 1 or 0 |
| `& \| ^ ~` | bitwise on the 64-bit value (`~5` = -6) |
| `!` | 1 if the operand is 0, else 0 |
| `&&`, `\|\|` | 1 or 0 (not the operand's value: `5&&7` = 1, `0\|\|2` = 1); the right side is not evaluated when the left decides (section 8) |
| `c ? a : b` | evaluates `c`, then only the chosen branch |
| `,` | evaluates left then right, gives the right value |
| `( )` | grouping |

Operands are evaluated left to right: `x=1; x++ + x++` → 3, x = 3;
`(x=5) + x` → 10.

### 5.1 Assignment

`v = e` evaluates `e`, stores it in `v`, and gives the stored value. The
old value of `v` is not read (so `x=x; $((x=1))` → 1 without the
recursion error, and a broken old value does not matter).

`v OP= e` reads `v` first, then evaluates `e`, then computes
`old OP value` and stores it: `x=1; x += x = 4` → 5;
`x=5; x += x++` → 10. Division by zero (`x/=0`, `x%=0`) reports an
error and leaves the variable unchanged. See 7.2 for the error token.

The stored value is the decimal text of the result. It goes through the
normal shell assignment: the variable's attributes apply (`declare -l`/
`-u` are no-ops on digits, export updates the environment, `local`
variables are used inside functions, namerefs are followed), a
read-only variable is an error (section 7.5). Assigning a scalar name
that is an indexed array sets element 0 (`a=(1 2); ((a=7))` → `7 2`); for
an associative array it sets key `0`. `x[2]=7` on a scalar `x` turns it
into an indexed array (`declare -a x=([0]="5" [2]="7")`).

### 5.2 Increment and decrement

`++v`/`--v` add/subtract 1, store, and give the new value; `v++`/`v--`
store the new value and give the old one. The old value is read like any
variable value (section 6), so `x="1+1"; ((x++))` stores 3, and
`x=abc; abc=5; ((x++))` stores 6 in `x`. An unset variable counts as 0.
Both forms work on array elements: `a[1]++`, `++a[1]`, `a[1] ++`,
`-- a[0]`.

`x=5; x=x++` → 5: the increment is stored first, then the assignment.

## 6. Variables

### 6.1 Reading a variable

When an identifier is used as an operand, its value is fetched:

- unset, empty, or only blanks → 0, with no further evaluation;
- otherwise the value text is evaluated as a complete arithmetic
  expression of its own (one level deeper, see 6.2), and its result is
  the operand's value.

So `x=y; y=z; z=7` → `$((x))` = 7; `x="1+2"; $((x*3))` → 9; `x="y=5"`
then `$((x))` assigns `y`; `x="y++"` increments `y` each time `x` is
read. Values like `010`, `0x10`, `2#11`, `-3`, `" 5 "` and `$'\n5'` are
read as numbers in those notations. A value with `$` in it is not
expanded (`x='$y'` → `operand expected`), except inside array subscripts
(6.4).

Errors inside a value are reported against the value's text, not the
outer expression: `x="1 +"; $((x+1))` → `1 +: arithmetic syntax error:
operand expected (error token is "+")`.

The value is fetched as soon as the identifier (with its subscript) has
been read, before the next token is examined, unless the next non-blank
character is `=` not followed by `=` (a plain assignment, which does not
read the old value). For example `x="1/0"; $((x 2))` reports the
division by zero, not the syntax error; `x="y=5"; ((x 2))` sets `y=5`
and then fails on `2`.

Positional parameters and special parameters are only available through
`$` expansion before evaluation (`$(($1+$#))`). Dynamic variables are
read and written like the shell does (`RANDOM`, `SECONDS`, `LINENO`...).

### 6.2 Nesting depth

Every evaluation of a value text, and of an array subscript (6.4), runs
one level deeper than the expression that triggered it. The outermost
expression is level 1, and level 1024 is the deepest allowed. A variable
reference (or subscript) that would start level 1025 fails with
`expression recursion level exceeded`. The message is reported against
the expression being evaluated at level 1024 (whose text is the prefix)
and the token runs from the identifier that was being read:

- `x=x; $((x))` → `x: expression recursion level exceeded (error token is "x")`
- `x=y; y=x` → the prefix and token are `y`
- `x="1 + x * 2"; $((5+x))` → `1 + x * 2: expression recursion level exceeded (error token is "x * 2")`

A chain `v0=v1, v1=v2, ..., v1022=42` (1023 links) gives 42; one more link
gives the error. An empty, unset or blank value at the bottom never
triggers it (no evaluation happens). Each top-level evaluation starts
again at level 1.

### 6.3 `set -u`

With `set -u`, reading an unset variable is a fatal error with the
message `NAME: unbound variable` (no expression, no `(error token...)`,
no `((:`/`let:` prefix). This includes `x++`, `++x`, `x += 1` on an
unset `x`, and a chain that ends at an unset name (`x=y` with `y` unset →
`y: unbound variable`). A plain assignment `y=1` to an unset variable is
fine. An empty value is set, so it gives 0 without error.

For arrays: an unset element of an existing indexed array reads as 0
without error (`a=(1); $((a[5]))` → 0), but an array or associative
array with no element at all is reported by its name (`declare -A h;
$((h[k]))` → `h: unbound variable`; `unset a; $((a[0]))` → `a: unbound
variable`).

Consequence: the non-interactive shell exits, in every context
(`$(( ))`, `(( ))`, `let`, `for (( ))`, `declare -i` assignment,
`${x:off}`), the same way as for `$y` with `y` unset. The exit status is
1 when running a script file and 127 when running `bash -c` (both
checked; the same numbers as for a plain `${y}`). In a subshell, command
substitution or pipeline element only that child exits, with status 1.
An interactive shell abandons the line and continues.

Nothing is reported in a branch that is not evaluated (`0 && u`).

### 6.4 Array references

`name[sub]` reads or writes one element. `name` alone means `name[0]`
for an indexed array and key `0` for an associative array.

For an **indexed array** (or a scalar or unset name), `sub` is an
arithmetic expression evaluated one level deeper (6.2). Negative indices
count from the end (`a[-1]` is the last element). A blank subscript is 0
(`a[ ]` = `a[0]`).

For an **associative array**, `sub` is a key, used as text: it is not
evaluated (`h[1+1]` is the key `1+1`), blanks are kept (`h[ k ]` is the
key ` k `), but quotes are removed (`h['k']` and `h["k"]` are key `k`).
The element's value is then read as in 6.1 (`h[v]=w` gives the value of
the variable `w`, not of `h[w]`).

How much the subscript text is expanded before use depends on whether
the shell already expanded the text it came from:

| Origin of the subscript text | Indexed subscript | Associative key |
|---|---|---|
| directly in `$(( ))`, `(( ))`, `for (( ))`, `[[ -eq ]]`, `${x:off}`, `${a[...]}`, `a[...]=` (already expanded once) | double quotes removed, nothing else (`a[\$k]` → error at `$k`; `a[\"1\"+\"1\"]` = `a[2]`; `a['1']` → error at `'1'`) | quotes removed: `'`, `"`, `\` (`h[\$k]` is the key `$k`) |
| a `let` argument, a value assigned to an integer variable, or a variable's value | expanded as in double quotes (`$k`, `$(...)` run) then evaluated: `x='a[$k]'; $((x))` uses `$k` | expanded as a word (`$k` substituted, quotes removed) |

(The `assoc_expand_once` shell option changes the second row for
associative arrays; azsh's existing tests in
`tests/compat/arith_subscripts.sh` show it.)

Invalid subscripts are *warnings*, not errors: a message is printed
(no expression prefix, no token), evaluation goes on, and the status is
not affected:

- reading `a[-4]` from a 3-element array → `a: bad array subscript`,
  value 0;
- assigning `a[-4]=1` → `a[-4]: bad array subscript`, the assignment is
  dropped, the expression still gives 1;
- `a[@]` or `a[*]` on an indexed array (read or write) →
  `a[@]: bad array subscript`, value 0, assignment dropped;
  `a[*]++` prints it twice (read, then write);
- `a[]` (nothing between the brackets) when read → `a[]: bad array
  subscript` printed **twice**, value 0;
- assigning to `a[]` with `=` → ``((: `a[]': not a valid identifier``
  (with the context prefix), nothing assigned, the command still
  succeeds;
- on an associative array, `h[@]`/`h[*]` read as 0 silently and
  `h[@]=1` assigns the key `@`.

A compound assignment or increment on a bad element prints the read
warning and then the write warning (`((a[-9]+=1))` → `a: bad array
subscript` then `a[-9]: bad array subscript`).

## 7. Errors

### 7.1 Message format

```
EXPR: MESSAGE (error token is "TOKEN")
```

preceded by the context prefix of section 1 (`((: `, `let: `, `x: `...)
when there is one, and by the shell's `NAME: line N: `. `EXPR` is the
text of the expression that failed (the top-level text, or a variable's
value, or a subscript, whichever was being evaluated), with leading
spaces and tabs removed. Leading newlines are kept, and so is trailing
whitespace: `(( x = 1/0 ))` → `((: x = 1/0 : division by 0 (error token
is "0 ")`.

### 7.2 Messages

| Message | When | `TOKEN` |
|---|---|---|
| `arithmetic syntax error: operand expected` | an operand is missing or replaced by an operator, `)`, `:`, `,`, `?` or an unknown character | current token (7.3) |
| `arithmetic syntax error: invalid arithmetic operator` | an unknown character where an operator is expected | current token |
| `arithmetic syntax error in expression` | text left after a complete expression | current token |
| `` `:' expected for conditional expression `` | `?` without its `:` | current token |
| `expression expected` | nothing between `?` and `:` (`1 ? : 2`, `1 ?: 2`), or nothing after `?` or `:` (`1 ?`, `1 ? 2 :`) | current token |
| `` missing `)' `` | `(` without its `)` | current token |
| `attempted assignment to non-variable` | assignment operator after something that is not a variable | the assignment operator onward |
| `++: assignment requires lvalue` / `--: ...` | postfix operator after a non-variable reached by rule 1 of 3.5 (`++x++`) | the operator onward |
| `division by 0` | `/`, `%` with a zero divisor | from the start of the right operand: `1/0 + 5` → `0 + 5`, `8 % (0)` → `(0)`, `1 / x + 2` → `x + 2` |
| `division by 0` | `/=`, `%=` with a zero divisor | current token after the right operand, e.g. `x /= (0)` → `)`, `x %= 0, 5` → `, 5` |
| `exponent less than 0` | negative right operand of `**` | current token after the exponent: `2**-1` → `1`, `2 ** -1 * 3` → `* 3`, `2**(-1)` → `)` |
| `expression recursion level exceeded` | section 6.2 | from the identifier onward |
| `bad array subscript` | `[` without `]` | from the identifier onward |
| `value too great for base`, `invalid arithmetic base`, `invalid number`, `invalid integer constant` | section 3.2 | see 7.4 |
| `NAME: unbound variable` | section 6.3 | no expression, no token |
| `NAME: readonly variable` | section 7.5 | no expression, no token |

### 7.3 The current token

The evaluator reads one token ahead. The *current token* is the one it
has just read when it detects the error, and `TOKEN` is the text from the
first character of that token to the end of `EXPR` (trailing blanks
included). When the end of the text has been reached there is no new
token, so the last real token is used:

- `1 2 3` → `2 3`; `1 + * 2` → `* 2`; `x--5` → `5`
- `1 + ` → `+ ` ; `1+` → `+`; `x = ` → `= `
- `1 ? 2` → `2`; `(1+2` → `2`; `((1)` → `)`; `1 ? 2 :` → `:`
- `++` alone → `+` (it is `+` then `+`, rule 3 of 3.5)

### 7.4 Number errors

For the four number errors the message differs: `EXPR` is the expression
text cut just after the offending number, and `TOKEN` is the number
alone:

- `1 + 08 + 2` → `1 + 08: value too great for base (error token is "08")`
- `1 + 10#+5` → `1 + 10#: invalid integer constant (error token is "10#")`
- `1 + 65#1 + 2` → `1 + 65#1: invalid arithmetic base (error token is "65#1")`

These are reported while reading, so even in a branch that is not
evaluated (section 8).

### 7.5 Read-only variables

Assigning (`=`, `OP=`, `++`, `--`) to a read-only variable or array
prints `NAME: readonly variable`, without expression, token or context
prefix (`readonly r=1; ((r=2))` → `bash: line 1: r: readonly variable`).
Evaluation stops there: `((s=1, r=2, t=3))` sets `s` but not `t`. Reading
is fine. The consequences are those of any other error (7.6), including
the shell exit for `$(( ))` in POSIX mode. `declare -i r=2` on a
read-only `r` reports `declare: r: readonly variable`.

### 7.6 What happens after an error

Every error stops the evaluation at once; assignments made before it
remain (`let a=1 b=a+1 c=1/0 d=4` sets `a` and `b`, not `d`, status 1).
Then:

- **`(( ))`, `let`, `for (( ))`, `[[ ]]`**: the command fails with
  status 1 and execution continues with the next command. `let` stops at
  the failing argument. A `for (( ))` loop stops at the failing part (a
  failure in the third part ends the loop after the body ran). Errors in
  a variable's value are handled the same way, with the value as `EXPR`:
  `x="1/0"; ((x+=2))` → `((: 1/0: division by 0 (error token is "0")`
  and execution continues.
- **Line abandoned** (`$(( ))`, `${x:off:len}`, in every context they
  appear in): the rest of the current command line is not run. If the
  error happens inside a function, loop or `{ }` group, the whole
  enclosing top-level command is abandoned. `$?` becomes 1 and the shell
  continues with the next line of the script or `-c` string; if there is
  none the exit status is 1. Inside `eval` or `.`, only the eval'd string
  or sourced file is abandoned: `eval`/`.` returns 1 and the line that
  called it goes on (`eval 'echo $((1/0)); echo in'; echo same $?` →
  message, then `same 1`).
- **Back to top level** (any error while evaluating an array subscript,
  in whatever context, including `((a[1/0]))`, `let 'a[1/0]'`,
  `x='a[1/0]'; ((x))`, `${a[1/0]}`, `a[1/0]=1`, `unset 'a[1/0]'`; and any
  error while assigning to an integer variable): stronger than the
  previous case. There is no `((: `/`let: ` prefix even inside those
  commands. The current top-level command line is abandoned *through*
  `eval` and `.` (they do not return), `$?` becomes 1, and a script file
  continues with its next line. With `bash -c`, the rest of the whole
  `-c` string is skipped and the shell exits with status 1:
  `bash -c $'a[1/0]=1\necho next'` prints only the message, whereas
  `bash -c $'echo $((1/0))\necho next'` prints `next`.
- In both cases, inside a subshell, command substitution, pipeline
  element or background job, that child exits with status 1.
- In POSIX mode (`set -o posix`), an error in `$(( ))` makes a
  non-interactive shell exit (status 1 from a script, 127 from `bash
  -c`); the other contexts behave as above.
- Unset variable under `set -u`: the non-interactive shell exits (6.3).
- An interactive shell never exits for these errors; it abandons the
  line.

A temporary assignment in front of a command (`i=1/0 cmd`) does not
evaluate anything even if `i` has the integer attribute.

## 8. Branches that are not evaluated

The right operand of `&&` when the left is 0, of `||` when the left is
non-zero, and the branch of `?:` not chosen are parsed but not
evaluated. Inside them:

- no assignment and no `++`/`--` happens (`x=1; 0 && (x=5)` leaves 1);
- variables are not read: no recursion into values (`v=v; 0 && v` → 0),
  no error from a value (`x="1/0"; 0 && x`), no `set -u` error, no
  recursion-depth error;
- subscripts are not evaluated (`0 && a[i=5]` leaves `i` unset,
  `0 && a[1/0]` is fine);
- no `division by 0`, no `exponent less than 0`, no read-only error;
- but every syntax error is still reported, and so are the number
  errors of 3.2 (`0 && 08`, `0 && 2#9`, `0 && 65#1`) and
  `attempted assignment to non-variable` (`0 && x=1`).

The value of a skipped part does not matter (it is replaced by 0 or 1).

## 9. Results of `let` and `(( ))`

- `(( expr ))`: status 0 if the value is non-zero, 1 if it is zero
  (including an empty expression), 1 on error. Negative values are true.
- `let arg...`: every argument is evaluated in order; the status comes
  from the **last** one: 0 if non-zero, 1 if zero (`let 5 0` → 1,
  `let 0 5` → 0). With no argument: `let: expression expected`, status
  1. `--` ends options (`let --` alone is the same error; `let -- 1` →
  0). An argument starting with `-` is an expression (`let -1+2` → 0).
- `for (( e1 ; e2 ; e3 ))`: each part may be empty; an empty `e2` is
  true. The loop's status is that of the last body command, 0 if the body
  never ran.
- `$(( expr ))` expands to the decimal value, with a leading `-` when
  negative.

(`set -e` treats a `(( ))` or `let` returning 1 like any failing
command.)

## 10. Integer variables (`declare -i`)

Assigning to a variable with the integer attribute evaluates the
assigned text as an arithmetic expression and stores the decimal result:
`i="2 + 3"` → 5; `i=abc` → value of `abc` (0 if unset); `i=` → 0;
`i=i+1` uses the old `i`. `i+=e` evaluates `e` alone (an error message
shows only `e`) and adds it to the old value. This applies to every way
of assigning: plain assignments, `declare`/`local`/`export` arguments,
`read`, `printf -v`, `for i in ...`, array elements of a `declare -ia`
array (including `a=(...)` and `a+=(...)`), and associative `declare -iA`
elements. On error the variable keeps its old value and the shell goes
back to top level (section 7.6); when a builtin was assigning, its name is the
prefix (`declare: 1/0: division by 0 ...`).

## 11. Examples

Generated by running each input with `bash -c` (bash 5.3, `$0` = `bash`).
Messages go to stderr; both streams are shown, in order.

**Operators and precedence**

| Input | Output | Status |
|---|---|---|
| `echo $((1+2*3)) $((2**3**2)) $((-2**2)) $((2**-0))` | `7 512 4 1` | 0 |
| `echo $((7/2)) $((-7/2)) $((7%-3)) $((-7%3))` | `3 -3 1 -1` | 0 |
| `echo $((1<2<3)) $((3>2>1)) $((1==1==1))` | `1 0 1` | 0 |
| `echo $((6&3)) $((6\|3)) $((6^3)) $((~5)) $((!5)) $((!0))` | `2 7 5 -6 0 1` | 0 |
| `echo $((5&&7)) $((0\|\|2)) $((1\|2^3&4)) $((2+3<<1))` | `1 1 3 10` | 0 |
| `echo $((1?2:3?4:5)) $((0?1:0?2:3)) $((1 ? 2, 3 : 4))` | `2 3 3` | 0 |
| `echo $((a=b=5)) $a $b $((x=1, y=x+1, x+y))` | `5 5 5 3` | 0 |
| `echo $(( )) $((x)) "[$((   ))]"` | `0 0 [0]` | 0 |

**Increment and decrement**

| Input | Output | Status |
|---|---|---|
| `x=1; echo $((x++)) $x $((++x)) $x $((x--)) $x $((--x)) $x` | `1 2 3 3 3 2 1 1` | 0 |
| `x=1; echo $((x+++x)) $x` | `3 2` | 0 |
| `x=5; echo $((x---5)) $x` | `0 4` | 0 |
| `echo $((--5)) $((++5)) $((5++5)) $((---5))` | `5 5 10 -5` | 0 |
| `x=1; echo $((x++5))` | `bash: line 1: x++5: arithmetic syntax error in expression (error token is "5")` | 1 |
| `echo $((5++))` | `bash: line 1: 5++: arithmetic syntax error: operand expected (error token is "+")` | 1 |
| `x=1; echo $((++x++))` | `bash: line 1: ++x++: ++: assignment requires lvalue (error token is "++")` | 1 |
| `x=3; echo $((++(x))) $((--(x))) $x` | `3 3 3` | 0 |
| `x=5; echo $((x+=x++)) $x` | `10 10` | 0 |
| `x=1; echo $(( x += x = 4 )) $x` | `5 5` | 0 |

**Numbers**

| Input | Output | Status |
|---|---|---|
| `echo $((0x1F)) $((010)) $((0x)) $((2#101)) $((16#ff)) $((16#FF)) $((36#Z))` | `31 8 0 5 255 255 35` | 0 |
| `echo $((37#a)) $((37#A)) $((62#Z)) $((64#@)) $((64#_)) $((64#10))` | `10 36 61 62 63 64` | 0 |
| `echo $((10#08)) $((-10#5)) $((18446744073709551618#1))` | `8 -5 1` | 0 |
| `echo $((9223372036854775807+1)) $((99999999999999999999)) $((0x10000000000000000))` | `-9223372036854775808 7766279631452241919 0` | 0 |
| `echo $((08))` | `bash: line 1: 08: value too great for base (error token is "08")` | 1 |
| `echo $((0xg))` | `bash: line 1: 0xg: value too great for base (error token is "0xg")` | 1 |
| `echo $((2#2))` | `bash: line 1: 2#2: value too great for base (error token is "2#2")` | 1 |
| `echo $((37#Z))` | `bash: line 1: 37#Z: value too great for base (error token is "37#Z")` | 1 |
| `echo $((65#1))` | `bash: line 1: 65#1: invalid arithmetic base (error token is "65#1")` | 1 |
| `echo $((1#1))` | `bash: line 1: 1#1: invalid arithmetic base (error token is "1#1")` | 1 |
| `echo $((0#1))` | `bash: line 1: 0#1: invalid number (error token is "0#1")` | 1 |
| `echo $((2#1#1))` | `bash: line 1: 2#1#1: invalid number (error token is "2#1#1")` | 1 |
| `echo $((10#))` | `bash: line 1: 10#: invalid integer constant (error token is "10#")` | 1 |
| `echo $((1 + 10#+5))` | `bash: line 1: 1 + 10#: invalid integer constant (error token is "10#")` | 1 |
| `echo $((1.5))` | `bash: line 1: 1.5: arithmetic syntax error: invalid arithmetic operator (error token is ".5")` | 1 |
| `echo $((12abc))` | `bash: line 1: 12abc: value too great for base (error token is "12abc")` | 1 |

**Variables**

| Input | Output | Status |
|---|---|---|
| `x=y; y=z; z=7; echo $((x)) $((x+1))` | `7 8` | 0 |
| `x="1+2"; echo $((x*3)) $(($x*3))` | `9 7` | 0 |
| `x=""; unset u; echo $((x)) $((u)) $((x+u+1))` | `0 0 1` | 0 |
| `x=" 5 "; echo $((x))` | `5` | 0 |
| `x=x; echo $((x))` | `bash: line 1: x: expression recursion level exceeded (error token is "x")` | 1 |
| `x="1 + x * 2"; echo $((5+x))` | `bash: line 1: 1 + x * 2: expression recursion level exceeded (error token is "x * 2")` | 1 |
| `x="1 +"; echo $((x+1))` | `bash: line 1: 1 +: arithmetic syntax error: operand expected (error token is "+")` | 1 |
| `x="y++"; y=1; echo $((x)) $((x)) $y` | `1 2 3` | 0 |

**Arrays**

| Input | Output | Status |
|---|---|---|
| `a=(10 20 30); i=1; echo $((a[i+1])) $((a[-1])) $((a)) $((a[ ]))` | `30 30 10 10` | 0 |
| `a=(10 20 30); echo $((a[-4]))` | `bash: line 1: a: bad array subscript`<br>`0` | 0 |
| `a=(10 20 30); echo $((a[@]))` | `bash: line 1: a[@]: bad array subscript`<br>`0` | 0 |
| `a=(10 20 30); echo $((a[]))` | `bash: line 1: a[]: bad array subscript`<br>`bash: line 1: a[]: bad array subscript`<br>`0` | 0 |
| `a=(10 20 30); echo $((a[1))` | `bash: line 1: a[1: bad array subscript (error token is "a[1")` | 1 |
| `x=5; ((x[2]=7)); declare -p x` | `declare -a x=([0]="5" [2]="7")` | 0 |
| `declare -A h=([k]=3 [1+1]=9); echo $((h[k])) $((h[1+1])) $((h[ k ]))` | `3 9 0` | 0 |
| `declare -A h=([k]=3); echo $((h['k'])) $((h[\"k\"]))` | `3 3` | 0 |

**Short circuit and conditional**

| Input | Output | Status |
|---|---|---|
| `x=1; echo $((0 && (x=5))) $((1 \|\| x++)) $x` | `0 1 1` | 0 |
| `echo $((0 && 1/0)) $((1 \|\| 1/0)) $((1 ? 2 : 1/0)) $((0 ? 1/0 : 3))` | `0 1 2 3` | 0 |
| `set -u; echo $((0 && u)) $((1 ? 1 : u))` | `0 1` | 0 |
| `v=v; echo $((0 && v))` | `0` | 0 |
| `echo $((0 && 08))` | `bash: line 1: 0 && 08: value too great for base (error token is "08")` | 1 |
| `echo $((0 && 1 2))` | `bash: line 1: 0 && 1 2: arithmetic syntax error in expression (error token is "2")` | 1 |
| `echo $((0 && x=1))` | `bash: line 1: 0 && x=1: attempted assignment to non-variable (error token is "=1")` | 1 |
| `echo $((1 ? x=1 : 2)) $x` | `1 1` | 0 |
| `echo $((1 ? 2 : x=3))` | `bash: line 1: 1 ? 2 : x=3: attempted assignment to non-variable (error token is "=3")` | 1 |

**Shifts, exponent, overflow**

| Input | Output | Status |
|---|---|---|
| `echo $((1<<63)) $((1<<64)) $((1<<-1)) $((-8>>1)) $((-8>>65)) $((8>>-62))` | `-9223372036854775808 1 -9223372036854775808 -4 -4 2` | 0 |
| `echo $((2**63)) $((2**64)) $((0**0)) $((3**40))` | `-9223372036854775808 0 1 -6289078614652622815` | 0 |
| `echo $((2**-1))` | `bash: line 1: 2**-1: exponent less than 0 (error token is "1")` | 1 |
| `echo $((2 ** -1 * 3))` | `bash: line 1: 2 ** -1 * 3: exponent less than 0 (error token is "* 3")` | 1 |
| `echo $((-9223372036854775808/-1)) $((-9223372036854775808%-1))` | `-9223372036854775808 0` | 0 |
| `echo $((1/0))` | `bash: line 1: 1/0: division by 0 (error token is "0")` | 1 |
| `echo $((1/0 + 5))` | `bash: line 1: 1/0 + 5: division by 0 (error token is "0 + 5")` | 1 |
| `echo $((8 % (0)))` | `bash: line 1: 8 % (0): division by 0 (error token is "(0)")` | 1 |
| `x=5; echo $((x/=0))` | `bash: line 1: x/=0: division by 0 (error token is "0")` | 1 |

**Syntax errors**

| Input | Output | Status |
|---|---|---|
| `echo $((1 + ))` | `bash: line 1: 1 + : arithmetic syntax error: operand expected (error token is "+ ")` | 1 |
| `echo $((1 + * 2))` | `bash: line 1: 1 + * 2: arithmetic syntax error: operand expected (error token is "* 2")` | 1 |
| `echo $((1 2 3))` | `bash: line 1: 1 2 3: arithmetic syntax error in expression (error token is "2 3")` | 1 |
| `echo $((1 ; 2))` | `bash: line 1: 1 ; 2: arithmetic syntax error: invalid arithmetic operator (error token is "; 2")` | 1 |
| `echo $((1 ; ))` | `bash: line 1: 1 ; : arithmetic syntax error: invalid arithmetic operator (error token is "; ")` | 1 |
| `echo $((1 + ;))` | `bash: line 1: 1 + ;: arithmetic syntax error: operand expected (error token is ";")` | 1 |
| `echo $((1 ? 2))` | `` bash: line 1: 1 ? 2: `:' expected for conditional expression (error token is "2") `` | 1 |
| `echo $((1 ? : 2))` | `bash: line 1: 1 ? : 2: expression expected (error token is ": 2")` | 1 |
| `echo $((1 ? 2 :))` | `bash: line 1: 1 ? 2 :: expression expected (error token is ":")` | 1 |
| `x="(1+2"; echo $((x))` | `` bash: line 1: (1+2: missing `)' (error token is "2") `` | 1 |
| `x="1)"; echo $((x))` | `bash: line 1: 1): arithmetic syntax error in expression (error token is ")")` | 1 |
| `echo $((1 = 2))` | `bash: line 1: 1 = 2: attempted assignment to non-variable (error token is "= 2")` | 1 |
| `echo $((x = 1 = 2))` | `bash: line 1: x = 1 = 2: attempted assignment to non-variable (error token is "= 2")` | 1 |
| `x=3; echo $((x**=2))` | `bash: line 1: x**=2: arithmetic syntax error: operand expected (error token is "=2")` | 1 |
| `echo $((1 !! 2))` | `bash: line 1: 1 !! 2: arithmetic syntax error in expression (error token is "!! 2")` | 1 |
| `echo $((x!))` | `bash: line 1: x!: arithmetic syntax error in expression (error token is "!")` | 1 |
| `echo $((é))` | `bash: line 1: é: arithmetic syntax error: operand expected (error token is "é")` | 1 |

**Contexts and consequences**

| Input | Output | Status |
|---|---|---|
| `echo $((1/0)); echo same-line` | `bash: line 1: 1/0: division by 0 (error token is "0")` | 1 |
| `((1/0)); echo same $?` | `bash: line 1: ((: 1/0: division by 0 (error token is "0")`<br>`same 1` | 0 |
| `let 1/0; echo same $?` | `bash: line 1: let: 1/0: division by 0 (error token is "0")`<br>`same 1` | 0 |
| `let a=1 b=a+1 c=1/0 d=4; echo $? $a $b $c $d` | `bash: line 1: let: c=1/0: division by 0 (error token is "0")`<br>`1 1 2` | 0 |
| `let; echo $?` | `bash: line 1: let: expression expected`<br>`1` | 0 |
| `let 1; echo $?; let 0; echo $?; let 0 5; echo $?; let ""; echo $?` | `0`<br>`1`<br>`0`<br>`1` | 0 |
| `((0)); echo $?; ((-1)); echo $?; (( )); echo $?` | `1`<br>`0`<br>`1` | 0 |
| `declare -i i=5; i=1/0; echo same $?` | `bash: line 1: 1/0: division by 0 (error token is "0")` | 1 |
| `declare -i i=1/0; echo same $?` | `bash: line 1: declare: 1/0: division by 0 (error token is "0")` | 1 |
| `declare -i i; i="2 + 3"; echo $i; i+=4*2; echo $i; i=abc; echo $i` | `5`<br>`13`<br>`0` | 0 |
| `a=(1 2); ((a[1/0])); echo same $?` | `bash: line 1: 1/0: division by 0 (error token is "0")` | 1 |
| `a=(1 2); echo ${a[1/0]}; echo same $?` | `bash: line 1: 1/0: division by 0 (error token is "0")` | 1 |
| `x=abcdef; echo ${x:1:2/0}; echo same $?` | `bash: line 1: x: 2/0: division by 0 (error token is "0")` | 1 |
| `for ((i=0; i<1/0; i++)); do :; done; echo same $?` | `bash: line 1: ((: i<1/0: division by 0 (error token is "0")`<br>`same 1` | 0 |
| `[[ 1/0 -eq 1 ]]; echo same $?` | `bash: line 1: [[: 1/0: division by 0 (error token is "0")`<br>`same 1` | 0 |
| `readonly r=1; ((r=2)); echo same $?` | `bash: line 1: r: readonly variable`<br>`same 1` | 0 |
| `readonly r=1; echo $((r=2)); echo same $?` | `bash: line 1: r: readonly variable` | 1 |
| `set -u; ((y)); echo same $?` | `bash: line 1: y: unbound variable` | 127 |
| `set -o posix; echo $((1/0)); echo same` | `bash: line 1: 1/0: division by 0 (error token is "0")` | 127 |
| `eval 'echo $((1/0)); echo in'; echo same $?` | `bash: line 1: 1/0: division by 0 (error token is "0")`<br>`same 1` | 0 |
| `a=(1); eval 'a[1/0]=1; echo in'; echo same $?` | `bash: line 1: 1/0: division by 0 (error token is "0")` | 1 |
| `x="1/0"; ((x+=2)); echo same $? $x` | `bash: line 1: ((: 1/0: division by 0 (error token is "0")`<br>`same 1 1/0` | 0 |
| `x="a[1/0]"; a=(1); ((x)); echo same $?` | `bash: line 1: 1/0: division by 0 (error token is "0")` | 1 |

## 12. What could not be pinned down

- Interactive shells were only checked for the main rule (the line is
  abandoned, the shell goes on, also under `set -u` and POSIX mode); the
  exact prompt/history interplay was not studied.
- Why the fatal exit status is 127 under `bash -c` but 1 in a script
  file is not known; it is the same for a plain `${y}` under `set -u`,
  so it belongs to the shell's general error handling, not to the
  evaluator.
- The bad-subscript warnings of 6.4 (printed twice for `a[]`, the
  "not a valid identifier" message, warnings rather than errors) are
  reproduced as observed; they come from the array layer and were not
  studied beyond the cases listed.
- Subscript expansion under `shopt -s assoc_expand_once` was not
  re-specified here; `tests/compat/arith_subscripts.sh` records bash's
  output for it.
- Locale: only `C` and `C.UTF-8` were used. Identifiers are ASCII in
  both.
