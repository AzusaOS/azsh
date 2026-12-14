//! The conditional commands: the `test` and `[` builtins, and `[[ ]]`.
//!
//! Both kinds share their primaries: file tests, string tests, `-o`
//! (shell options), `-v`/`-R` (variables) and `-t` (terminals). They
//! differ in how the expression reaches them:
//!
//! - `test` receives plain strings. Which of them are operators depends
//!   on how many there are and where they stand: POSIX fixes the cases
//!   of up to four arguments, and a small recursive parser reads longer
//!   lists. Every primary met is evaluated (no short-circuit), and the
//!   first error ends the command with status 2.
//! - `[[ ]]` receives tokens the parser has already checked. Operands
//!   are expanded only when their primary is reached, `&&` and `||`
//!   short-circuit, `==` matches a pattern, `=~` a regular expression,
//!   and `-eq` and its kin compare arithmetic expressions.

use crate::ast::{CondToken, Word, WordPart};
use crate::parser::is_name;
use crate::shell::{Exec, Flow, Shell, lossy};
use crate::vars::{Value, split_subscript};

// ---------------------------------------------------------------------
// Pieces shared by `test` and `[[ ]]`
// ---------------------------------------------------------------------

/// The blanks allowed around an integer operand.
fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// Reads an integer operand of `-eq`, `-t`...: decimal digits, with one
/// optional sign right before them and blanks around. `None` for any
/// other text, or a value that does not fit in 64 bits.
fn parse_int(s: &[u8]) -> Option<i64> {
    let first = s.iter().position(|&c| !is_space(c))?;
    let last = s.iter().rposition(|&c| !is_space(c))?;
    let mut digits = &s[first..=last];
    let negative = match digits[0] {
        b'-' | b'+' => {
            let neg = digits[0] == b'-';
            digits = &digits[1..];
            neg
        }
        _ => false,
    };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    // Built downwards, so that the most negative value fits too.
    let mut v: i64 = 0;
    for &d in digits {
        v = v.checked_mul(10)?.checked_sub(i64::from(d - b'0'))?;
    }
    if negative { Some(v) } else { v.checked_neg() }
}

/// The letters of the unary operators (`-f`, `-z`...).
const UNARY_LETTERS: &[u8] = b"abcdefghknoprstuvwxzGLNORS";

/// Whether `w` is a unary operator.
fn is_unary_op(w: &[u8]) -> bool {
    matches!(w, [b'-', c] if UNARY_LETTERS.contains(c))
}

/// Whether `w` is a binary operator of `test` (`-a` and `-o` aside).
fn is_test_binary_op(w: &[u8]) -> bool {
    matches!(
        w,
        b"=" | b"=="
            | b"!="
            | b"<"
            | b">"
            | b"-eq"
            | b"-ne"
            | b"-lt"
            | b"-le"
            | b"-gt"
            | b"-ge"
            | b"-nt"
            | b"-ot"
            | b"-ef"
    )
}

/// A unary file test: `op` is the letter. Symbolic links are followed,
/// except by `-h`/`-L`. A file that cannot be examined fails them all.
fn file_test(op: u8, path: &[u8]) -> bool {
    use oscall::fs::unix::{Access, AccessFlags, MetadataExt, access};
    use oscall::fs::{FileType, metadata, symlink_metadata};

    if path.is_empty() {
        return false;
    }
    let meta = match op {
        b'h' | b'L' => symlink_metadata(path),
        _ => metadata(path),
    };
    let Ok(m) = meta else {
        return false;
    };
    let can = |how: Access| access(path, how, AccessFlags::EFFECTIVE_IDS).is_ok();
    match op {
        b'a' | b'e' => true,
        b'f' => m.is_file(),
        b'd' => m.is_dir(),
        b'b' => m.file_type() == FileType::BlockDevice,
        b'c' => m.file_type() == FileType::CharDevice,
        b'p' => m.file_type() == FileType::Fifo,
        b'S' => m.file_type() == FileType::Socket,
        b'h' | b'L' => m.is_symlink(),
        b's' => m.len() > 0,
        b'u' => m.raw_mode() & 0o4000 != 0,
        b'g' => m.raw_mode() & 0o2000 != 0,
        b'k' => m.raw_mode() & 0o1000 != 0,
        b'r' => can(Access::READ),
        b'w' => can(Access::WRITE),
        b'x' => can(Access::EXECUTE),
        b'O' => m.uid() == oscall::process::linux::effective_user_id(),
        b'G' => m.gid() == oscall::process::linux::effective_group_id(),
        b'N' => m.modified() > m.accessed(),
        _ => false,
    }
}

/// `A -nt B`, `A -ot B`, `A -ef B`. A file that does not exist is older
/// than any that does.
fn file_compare(op: &[u8], a: &[u8], b: &[u8]) -> bool {
    let stat = |p: &[u8]| match p {
        [] => None,
        p => oscall::fs::metadata(p).ok(),
    };
    let (ma, mb) = (stat(a), stat(b));
    match op {
        b"-nt" => match (ma, mb) {
            (Some(x), Some(y)) => x.modified() > y.modified(),
            (Some(_), None) => true,
            _ => false,
        },
        b"-ot" => match (ma, mb) {
            (Some(x), Some(y)) => x.modified() < y.modified(),
            (None, Some(_)) => true,
            _ => false,
        },
        _ => match (ma, mb) {
            (Some(x), Some(y)) => x.device() == y.device() && x.inode() == y.inode(),
            _ => false,
        },
    }
}

/// `-t FD`, the operand already read as a number.
fn is_terminal(fd: i64) -> bool {
    i32::try_from(fd).is_ok_and(|fd| fd >= 0 && crate::sys::isatty(fd))
}

/// `-R NAME`: a nameref that names something.
fn is_set_nameref(sh: &Shell, name: &[u8]) -> bool {
    is_name(name)
        && sh
            .vars
            .var(name)
            .is_some_and(|v| v.nameref && v.scalar().is_some_and(|t| !t.is_empty()))
}

/// What a subscript of `-v NAME[SUB]` becomes before it is used: in
/// `test` it is expanded as a word (quotes removed, `$x` and `$(...)`
/// substituted); in `[[ ]]` the operand was expanded already.
fn expand_subscript(sh: &mut Shell, sub: &[u8], expand: bool) -> Result<Vec<u8>, Flow> {
    if !expand {
        return Ok(sub.to_vec());
    }
    match crate::parser::parse_subscript(sub) {
        Some(w) => sh.expand_string(&w),
        None => Ok(sub.to_vec()),
    }
}

/// Whether the brackets in a subscript pair up: `a[0]]` names nothing.
fn balanced(sub: &[u8]) -> bool {
    let mut depth = 0usize;
    for &c in sub {
        match c {
            b'[' => depth += 1,
            b']' => match depth.checked_sub(1) {
                Some(d) => depth = d,
                None => return false,
            },
            _ => {}
        }
    }
    depth == 0
}

/// `-v ARG`: whether the variable, the element or the positional
/// parameter ARG names has a value. A subscript of an indexed array is
/// evaluated arithmetically, and an error there is the shell's usual
/// arithmetic error.
fn is_set_var(sh: &mut Shell, arg: &[u8], expand: bool) -> Result<bool, Flow> {
    if let Some((base, sub)) = split_subscript(arg) {
        if !is_name(base) || sub.is_empty() || !balanced(sub) {
            return Ok(false);
        }
        let sub = expand_subscript(sh, sub, expand)?;
        if sh.is_assoc(base) {
            let base = sh.vars.resolve(base).to_vec();
            return Ok(sh.vars.get_key(&base, &sub).is_some());
        }
        if sub == b"@" || sub == b"*" {
            return Ok(sh.var_values(base).is_some_and(|v| !v.is_empty()));
        }
        let index = match sh.arith(&sub) {
            Ok(i) => i,
            Err(e) => return Err(sh.arith_error("", &e).unwrap_or(sh.discard(true))),
        };
        // `Err`: a negative index that reaches before the first element.
        let found = sh.with_value(base, |v| match v {
            Some(Value::Indexed(m)) => {
                let i = crate::vars::array_index(m, index);
                if i < 0 {
                    Err(())
                } else {
                    Ok(m.contains_key(&i))
                }
            }
            Some(Value::Assoc(a)) => Ok(a.get(index.to_string().as_bytes()).is_some()),
            Some(Value::Str(_)) | None if index < 0 => Err(()),
            Some(Value::Str(_)) => Ok(index == 0),
            None => Ok(false),
        });
        return Ok(found.unwrap_or_else(|()| {
            sh.error(format!("{}: bad array subscript", lossy(base)));
            false
        }));
    }
    if is_name(arg) {
        return Ok(sh.var_index(arg, 0).is_some());
    }
    // A positional parameter, written as any integer `test` accepts.
    Ok(match parse_int(arg) {
        Some(0) => true,
        Some(n) if n > 0 => usize::try_from(n).is_ok_and(|n| n <= sh.positional.len()),
        _ => false,
    })
}

/// A unary primary, with its operand already expanded. `expand`: a
/// subscript of `-v` is still to be expanded (`test`).
fn unary(sh: &mut Shell, op: &[u8], arg: &[u8], expand: bool) -> Result<Option<bool>, Flow> {
    let &[b'-', letter] = op else {
        return Ok(None);
    };
    Ok(Some(match letter {
        b'n' => !arg.is_empty(),
        b'z' => arg.is_empty(),
        b'o' => crate::builtins::option_is_set(sh, arg),
        b'v' => is_set_var(sh, arg, expand)?,
        b'R' => is_set_nameref(sh, arg),
        b't' => parse_int(arg).is_some_and(is_terminal),
        c if UNARY_LETTERS.contains(&c) => file_test(c, arg),
        _ => return Ok(None),
    }))
}

/// A unary file or string test (`-f`, `-z`...) with the shell's view of
/// options and variables (`-o`, `-v`, `-R`). `Ok(None)`: `op` is not a
/// unary operator.
///
/// It prints nothing itself: an operand of `-t` that is not a number is
/// simply false. The subscript of `-v NAME[SUB]` is expanded and
/// evaluated, and an arithmetic error there is the error returned.
pub fn unary_shell(sh: &mut Shell, op: &[u8], arg: &[u8]) -> Result<Option<bool>, Flow> {
    unary(sh, op, arg, !sh.shopt.assoc_expand_once)
}

// ---------------------------------------------------------------------
// `test` and `[`
// ---------------------------------------------------------------------

/// Why a `test` expression stopped.
enum Fail {
    /// A diagnostic, printed after `test: ` or `[: `; status 2.
    Msg(String),
    /// A shell error that goes beyond the command.
    Flow(Flow),
}

impl From<Flow> for Fail {
    fn from(f: Flow) -> Fail {
        Fail::Flow(f)
    }
}

fn msg<T>(text: impl Into<String>) -> Result<T, Fail> {
    Err(Fail::Msg(text.into()))
}

type TestResult = Result<bool, Fail>;

/// One run of `test` over its arguments.
struct TestRun<'a> {
    sh: &'a mut Shell,
    /// The command was `[`: the missing `)` is reported as `found ]`.
    bracket: bool,
    args: &'a [Vec<u8>],
    /// Where the general parser is.
    pos: usize,
}

impl<'a> TestRun<'a> {
    fn arg(&self, i: usize) -> Option<&'a [u8]> {
        let args: &'a [Vec<u8>] = self.args;
        args.get(i).map(Vec::as_slice)
    }

    /// The integer operand of `-eq`... or `-t`.
    fn int(&self, w: &[u8]) -> Result<i64, Fail> {
        parse_int(w).map_or_else(|| msg(format!("{}: integer expected", lossy(w))), Ok)
    }

    fn unary(&mut self, op: &[u8], arg: &[u8]) -> TestResult {
        if op == b"-t" {
            return Ok(is_terminal(self.int(arg)?));
        }
        Ok(unary_shell(self.sh, op, arg)?.unwrap_or(false))
    }

    fn binary(&mut self, a: &[u8], op: &[u8], b: &[u8]) -> TestResult {
        Ok(match op {
            b"=" | b"==" => a == b,
            b"!=" => a != b,
            b"<" => a < b,
            b">" => a > b,
            b"-nt" | b"-ot" | b"-ef" => file_compare(op, a, b),
            _ => {
                let (x, y) = (self.int(a)?, self.int(b)?);
                match op {
                    b"-eq" => x == y,
                    b"-ne" => x != y,
                    b"-lt" => x < y,
                    b"-le" => x <= y,
                    b"-gt" => x > y,
                    _ => x >= y,
                }
            }
        })
    }

    // The fixed forms, by number of arguments; `at` is the first.

    fn one(&self, at: usize) -> bool {
        !self.args[at].is_empty()
    }

    fn two(&mut self, at: usize) -> TestResult {
        let (a, b) = (&self.args[at], &self.args[at + 1]);
        if a == b"!" {
            return Ok(!self.one(at + 1));
        }
        if is_unary_op(a) {
            return self.unary(a, b);
        }
        msg(format!("{}: unary operator expected", lossy(a)))
    }

    fn three(&mut self, at: usize) -> TestResult {
        let (a, op, b) = (&self.args[at], &self.args[at + 1], &self.args[at + 2]);
        if is_test_binary_op(op) {
            return self.binary(a, op, b);
        }
        match op.as_slice() {
            b"-a" => return Ok(!a.is_empty() && !b.is_empty()),
            b"-o" => return Ok(!a.is_empty() || !b.is_empty()),
            _ => {}
        }
        if a == b"!" {
            return Ok(!self.two(at + 1)?);
        }
        if a == b"(" && b == b")" {
            return Ok(self.one(at + 1));
        }
        msg(format!("{}: binary operator expected", lossy(op)))
    }

    fn four(&mut self) -> TestResult {
        if self.args[0] == b"!" {
            return Ok(!self.three(1)?);
        }
        if self.args[0] == b"(" && self.args[3] == b")" {
            return self.two(1);
        }
        self.parse_all()
    }

    /// The whole list, read by the general parser.
    fn parse_all(&mut self) -> TestResult {
        self.pos = 0;
        let v = self.or()?;
        match self.arg(self.pos) {
            None => Ok(v),
            Some(w) if w.starts_with(b"-") => {
                msg(format!("syntax error: `{}' unexpected", lossy(w)))
            }
            Some(_) => msg("too many arguments"),
        }
    }

    fn or(&mut self) -> TestResult {
        let mut v = self.and()?;
        while self.arg(self.pos) == Some(b"-o") {
            self.pos += 1;
            // Both sides are evaluated, whatever the first gave.
            let r = self.and()?;
            v = v || r;
        }
        Ok(v)
    }

    fn and(&mut self) -> TestResult {
        let mut v = self.term()?;
        while self.arg(self.pos) == Some(b"-a") {
            self.pos += 1;
            let r = self.term()?;
            v = v && r;
        }
        Ok(v)
    }

    fn term(&mut self) -> TestResult {
        let i = self.pos;
        let Some(w) = self.arg(i) else {
            return msg("argument expected");
        };
        if w == b"!" {
            self.pos += 1;
            return Ok(!self.term()?);
        }
        if w == b"(" {
            if self.arg(i + 2) == Some(b")") {
                // As bash: a group of one word tests the first argument
                // of the whole command, not that word.
                self.pos += 3;
                return Ok(self.one(0));
            }
            if self.arg(i + 3) == Some(b")") {
                self.pos += 4;
                return self.two(i + 1);
            }
            self.pos += 1;
            let v = self.or()?;
            return match self.arg(self.pos) {
                Some(b")") => {
                    self.pos += 1;
                    Ok(v)
                }
                Some(w) => msg(format!("`)' expected, found {}", lossy(w))),
                None if self.bracket => msg("`)' expected, found ]"),
                None => msg("`)' expected"),
            };
        }
        if let Some(op) = self.arg(i + 1)
            && is_test_binary_op(op)
            && let Some(b) = self.arg(i + 2)
        {
            self.pos += 3;
            return self.binary(w, op, b);
        }
        if is_unary_op(w)
            && let Some(operand) = self.arg(i + 1)
        {
            self.pos += 2;
            return self.unary(w, operand);
        }
        self.pos += 1;
        Ok(self.one(i))
    }

    fn run(&mut self) -> TestResult {
        match self.args.len() {
            0 => Ok(false),
            1 => Ok(self.one(0)),
            2 => self.two(0),
            3 => self.three(0),
            4 => self.four(),
            _ => self.parse_all(),
        }
    }
}

/// The `test` builtin: 0 (true), 1 (false) or 2 (an error).
pub fn test(sh: &mut Shell, args: &[Vec<u8>]) -> Exec {
    test_named(sh, "test", args)
}

/// [`test()`], with errors reported as from `name` (`test` or `[`). For
/// `[`, `args` are those between `[` and `]`.
pub fn test_named(sh: &mut Shell, name: &str, args: &[Vec<u8>]) -> Exec {
    let mut run = TestRun {
        sh,
        bracket: name == "[",
        args,
        pos: 0,
    };
    match run.run() {
        Ok(v) => Ok(i32::from(!v)),
        Err(Fail::Msg(m)) => {
            run.sh.error(format!("{name}: {m}"));
            Ok(2)
        }
        Err(Fail::Flow(f)) => Err(f),
    }
}

// ---------------------------------------------------------------------
// `[[ ]]`
// ---------------------------------------------------------------------

/// An operand of `[[ ]]`, expanded: its bytes, and which were quoted.
struct Operand {
    text: Vec<u8>,
    quoted: Vec<bool>,
}

impl Operand {
    /// The bytes, and whether each was quoted.
    fn bytes(&self) -> impl Iterator<Item = (u8, bool)> + '_ {
        self.text.iter().copied().zip(self.quoted.iter().copied())
    }

    /// The operand as a pattern: quoted bytes match themselves.
    fn pattern(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.text.len());
        for (c, q) in self.bytes() {
            if q {
                crate::glob::escape(&[c], &mut out);
            } else {
                out.push(c);
            }
        }
        out
    }

    /// How `set -x` shows the operand as a pattern: quoted characters
    /// that patterns treat specially get a backslash.
    fn pattern_trace(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.text.len());
        for (c, q) in self.bytes() {
            if q && b"*?[]\\-!^()|.#%:=".contains(&c) {
                out.push(b'\\');
            }
            out.push(c);
        }
        out
    }

    /// The operand as an extended regular expression. Quoted characters
    /// match themselves: those the syntax would read get a backslash,
    /// except inside a bracket expression, where every character is
    /// copied as is. `literal_quotes` off (compat31): quotes change
    /// nothing.
    fn regex(&self, literal_quotes: bool) -> Vec<u8> {
        let t = &self.text;
        let mut out = Vec::with_capacity(t.len());
        let mut i = 0;
        while i < t.len() {
            let (c, q) = (t[i], self.quoted[i] && literal_quotes);
            i += 1;
            if c == b'[' && !q {
                out.push(c);
                // A `^` and then a `]` at the start belong to the list.
                if t.get(i) == Some(&b'^') {
                    out.push(b'^');
                    i += 1;
                }
                if t.get(i) == Some(&b']') {
                    out.push(b']');
                    i += 1;
                }
                while i < t.len() {
                    let c = t[i];
                    out.push(c);
                    i += 1;
                    if c == b'[' && matches!(t.get(i), Some(b':' | b'.' | b'=')) {
                        // `[:class:]`, `[.x.]`, `[=x=]`: up to its end.
                        let kind = t[i];
                        out.push(kind);
                        i += 1;
                        while i < t.len() && !(t[i] == kind && t.get(i + 1) == Some(&b']')) {
                            out.push(t[i]);
                            i += 1;
                        }
                        out.extend_from_slice(&t[i..(i + 2).min(t.len())]);
                        i = (i + 2).min(t.len());
                    } else if c == b']' {
                        break;
                    }
                }
                continue;
            }
            if q && b"*?[\\^()|+.{$".contains(&c) {
                out.push(b'\\');
            }
            out.push(c);
        }
        out
    }
}

/// An operand as `set -x` shows it: as is, or `''` when empty.
fn trace_word(w: &[u8]) -> &[u8] {
    if w.is_empty() { b"''" } else { w }
}

/// The text of a word that is an unquoted literal (`-f`, `==`).
fn literal(w: &Word) -> Option<&[u8]> {
    match w.as_slice() {
        [WordPart::Lit(s)] => Some(s),
        _ => None,
    }
}

/// A primary of `[[ ]]`, as the tokens give it.
enum Primary<'a> {
    /// `WORD`: the same as `-n WORD`.
    Single(&'a Word),
    /// `OP WORD`.
    Unary(&'a [u8], &'a Word),
    /// `WORD OP WORD`.
    Binary(&'a Word, &'a [u8], &'a Word),
}

/// The evaluation of one `[[ ]]`. Statuses are those of commands: 0
/// true, 1 false, 2 an error.
struct CondRun<'a> {
    toks: &'a [CondToken],
    pos: usize,
}

impl<'a> CondRun<'a> {
    fn peek(&self) -> Option<&'a CondToken> {
        self.toks.get(self.pos)
    }

    /// `A || B || ...`. With `run` off, the tokens are only stepped
    /// over (a part short-circuiting skipped).
    fn or(&mut self, sh: &mut Shell, run: bool) -> Exec {
        let mut st = self.and(sh, run)?;
        while self.peek() == Some(&CondToken::Or) {
            self.pos += 1;
            let go = run && st != 0;
            let r = self.and(sh, go)?;
            if go {
                st = r;
            }
        }
        Ok(st)
    }

    fn and(&mut self, sh: &mut Shell, run: bool) -> Exec {
        let mut st = self.factor(sh, run)?;
        while self.peek() == Some(&CondToken::And) {
            self.pos += 1;
            let go = run && st == 0;
            let r = self.factor(sh, go)?;
            if go {
                st = r;
            }
        }
        Ok(st)
    }

    /// A run of `!`, then a group or a primary.
    fn factor(&mut self, sh: &mut Shell, run: bool) -> Exec {
        let mut nots = 0;
        while self.peek() == Some(&CondToken::Not) {
            nots += 1;
            self.pos += 1;
        }
        let negate = nots % 2 == 1;
        let st = if self.peek() == Some(&CondToken::Open) {
            self.pos += 1;
            let st = self.or(sh, run)?;
            // The parser saw to it that the `)` is there.
            self.pos += 1;
            st
        } else {
            let p = self.primary();
            if !run {
                return Ok(0);
            }
            eval_primary(sh, p, negate)?
        };
        Ok(if negate { i32::from(st == 0) } else { st })
    }

    /// Reads the words of the next primary.
    fn primary(&mut self) -> Primary<'a> {
        let word = |i: usize| match self.toks.get(i) {
            Some(CondToken::Word(w)) => Some(w),
            _ => None,
        };
        let first = word(self.pos).expect("[[ ]]: a primary starts with a word");
        let Some(second) = word(self.pos + 1) else {
            self.pos += 1;
            return Primary::Single(first);
        };
        if let Some(op) = literal(first).filter(|op| is_unary_op(op)) {
            self.pos += 2;
            return Primary::Unary(op, second);
        }
        let third = word(self.pos + 2).expect("[[ ]]: a binary operator has two operands");
        self.pos += 3;
        Primary::Binary(first, literal(second).unwrap_or_default(), third)
    }
}

/// Expands a `[[ ]]` operand.
fn operand(sh: &mut Shell, w: &Word) -> Result<Operand, Flow> {
    let (text, quoted) = sh.expand_cond_word(w)?;
    Ok(Operand { text, quoted })
}

/// Under `set -x`, shows a primary about to be tested.
fn trace(sh: &mut Shell, negate: bool, parts: &[&[u8]]) {
    if !sh.opts.xtrace {
        return;
    }
    let mut line = b"[[ ".to_vec();
    if negate {
        line.extend_from_slice(b"! ");
    }
    for p in parts {
        line.extend_from_slice(p);
        line.push(b' ');
    }
    line.extend_from_slice(b"]]");
    sh.trace_text(&line);
}

/// Prints an error of `[[ ]]`; the primary's status is then 2.
fn cond_error(sh: &Shell, m: String) -> Exec {
    sh.error(format!("[[: {m}"));
    Ok(2)
}

fn eval_primary(sh: &mut Shell, p: Primary, negate: bool) -> Exec {
    match p {
        Primary::Single(w) => {
            let a = operand(sh, w)?.text;
            trace(sh, negate, &[b"-n", trace_word(&a)]);
            Ok(i32::from(a.is_empty()))
        }
        Primary::Unary(op, w) => {
            let a = operand(sh, w)?.text;
            trace(sh, negate, &[op, trace_word(&a)]);
            if op == b"-t" && parse_int(&a).is_none() {
                return cond_error(sh, format!("{}: integer expected", lossy(&a)));
            }
            // A literal single-quoted variable reference has not yet
            // undergone subscript expansion. Values produced by expanding
            // other operands must not be expanded a second time.
            let literal_ref = matches!(w.as_slice(), [WordPart::Quoted(_)]);
            let v = unary(sh, op, &a, literal_ref)?.unwrap_or(false);
            Ok(i32::from(!v))
        }
        Primary::Binary(l, op, r) => {
            let a = operand(sh, l)?.text;
            let b = operand(sh, r)?;
            match op {
                b"=" | b"==" | b"!=" => {
                    trace(
                        sh,
                        negate,
                        &[trace_word(&a), op, trace_word(&b.pattern_trace())],
                    );
                    let opts = crate::glob::MatchOpts {
                        extglob: true,
                        nocase: sh.shopt.nocasematch,
                        period: false,
                    };
                    let hit = crate::glob::matches_with(&b.pattern(), &a, opts);
                    Ok(i32::from(hit == (op == b"!=")))
                }
                b"=~" => {
                    let literal_quotes = !compat31(sh);
                    let re = b.regex(literal_quotes);
                    trace(sh, negate, &[trace_word(&a), op, trace_word(&re)]);
                    regex_match(sh, &a, &re)
                }
                b"<" | b">" => {
                    trace(sh, negate, &[trace_word(&a), op, trace_word(&b.text)]);
                    let v = if op == b"<" { a < b.text } else { a > b.text };
                    Ok(i32::from(!v))
                }
                b"-nt" | b"-ot" | b"-ef" => {
                    trace(sh, negate, &[trace_word(&a), op, trace_word(&b.text)]);
                    Ok(i32::from(!file_compare(op, &a, &b.text)))
                }
                _ => {
                    trace(sh, negate, &[trace_word(&a), op, trace_word(&b.text)]);
                    let Some(x) = cond_arith(sh, &a)? else {
                        return Ok(1);
                    };
                    let Some(y) = cond_arith(sh, &b.text)? else {
                        return Ok(1);
                    };
                    let v = match op {
                        b"-eq" => x == y,
                        b"-ne" => x != y,
                        b"-lt" => x < y,
                        b"-le" => x <= y,
                        b"-gt" => x > y,
                        _ => x >= y,
                    };
                    Ok(i32::from(!v))
                }
            }
        }
    }
}

/// Whether quoting in a regular expression is ignored, as bash 3.1 did.
fn compat31(sh: &Shell) -> bool {
    sh.shopt.compat31 || matches!(sh.vars.get(b"BASH_COMPAT"), Some(b"31" | b"3.1"))
}

/// An arithmetic operand of `-eq`...: `None` after an error that only
/// makes the comparison false (it has been reported).
fn cond_arith(sh: &mut Shell, expr: &[u8]) -> Result<Option<i64>, Flow> {
    match sh.arith_context(expr, "[[: ") {
        Ok(v) => Ok(Some(v)),
        Err(e) => match sh.arith_error("[[: ", &e) {
            Some(f) => Err(f),
            _ => Ok(None),
        },
    }
}

/// `TEXT =~ RE`: matches, and fills `BASH_REMATCH`.
fn regex_match(sh: &mut Shell, text: &[u8], re: &[u8]) -> Exec {
    let rx = match crate::regex::Regex::new(re, sh.shopt.nocasematch) {
        Ok(rx) => rx,
        Err(e) => {
            let m = format!("invalid regular expression `{}': {e}", lossy(re));
            return cond_error(sh, m);
        }
    };
    let groups = rx.captures(text);
    let values = groups.as_ref().map_or_else(Vec::new, |g| {
        g.iter()
            .map(|m| m.map_or_else(Vec::new, |(s, e)| text[s..e].to_vec()))
            .collect()
    });
    if sh.vars.set_array(b"BASH_REMATCH", values).is_err() {
        sh.error("BASH_REMATCH: readonly variable");
    }
    Ok(i32::from(groups.is_none()))
}

/// `[[ ... ]]`: runs the expression the parser checked.
pub fn cond(sh: &mut Shell, toks: &[CondToken]) -> Exec {
    let mut run = CondRun { toks, pos: 0 };
    run.or(sh, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers() {
        assert_eq!(parse_int(b" +12\t"), Some(12));
        assert_eq!(parse_int(b"-9223372036854775808"), Some(i64::MIN));
        assert_eq!(parse_int(b"9223372036854775807"), Some(i64::MAX));
        assert_eq!(parse_int(b"9223372036854775808"), None);
        assert_eq!(parse_int(b"010"), Some(10));
        for bad in [&b""[..], b" ", b"-", b"+-1", b"- 1", b"0x1", b"1 2", b"1.0"] {
            assert_eq!(parse_int(bad), None);
        }
    }

    fn op(text: &str, quoted: &str) -> Operand {
        Operand {
            text: text.as_bytes().to_vec(),
            quoted: quoted.bytes().map(|c| c == b'q').collect(),
        }
    }

    #[test]
    fn regex_from_quoting() {
        assert_eq!(op("a.c", "uqu").regex(true), b"a\\.c");
        assert_eq!(op("a.c", "uqu").regex(false), b"a.c");
        assert_eq!(op("[a-c]", "uuquu").regex(true), b"[a-c]");
        assert_eq!(op("[^a]", "uquu").regex(true), b"[^a]");
        assert_eq!(
            op("[[:alpha:]].", "uuuuuuuuuuuq").regex(true),
            b"[[:alpha:]]\\."
        );
    }

    #[test]
    fn pattern_from_quoting() {
        assert_eq!(op("a*", "uq").pattern(), b"a\\*");
        assert_eq!(op("a-b.c", "qqqqq").pattern_trace(), b"a\\-b\\.c");
    }
}
