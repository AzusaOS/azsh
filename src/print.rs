//! Turns the syntax tree back into shell text: the command of a job for
//! `jobs`, `$BASH_COMMAND`, functions for `declare -f`, `type` and
//! export, and `--pretty-print`.
//!
//! The printer was removed: it had been written from bash's sources,
//! which azsh (MIT) must not derive from. It is being rewritten from a
//! specification of the observed behaviour. Until then every function
//! here returns an empty text.

use crate::ast::*;

/// The text of a list on one line (`a; b && c &`).
pub fn program(p: &Program) -> String {
    let _ = p;
    String::new()
}

/// The text of an and-or list on one line.
pub fn and_or(ao: &AndOr) -> String {
    let _ = ao;
    String::new()
}

/// The text of a pipeline on one line.
pub fn pipeline(pl: &Pipeline) -> String {
    let _ = pl;
    String::new()
}

/// The text of a command on one line.
pub fn command(c: &Command) -> String {
    let _ = c;
    String::new()
}

/// The text of a compound command on one line, without redirections.
pub fn compound(c: &Compound) -> String {
    let _ = c;
    String::new()
}

/// The text of a simple command on one line.
pub fn simple(c: &SimpleCommand) -> String {
    let mut out = String::new();
    simple_into(&mut out, c);
    out
}

/// Appends the text of a simple command to `out` (which keeps its
/// allocation: `$BASH_COMMAND` is set before every command).
pub fn simple_into(out: &mut String, c: &SimpleCommand) {
    let _ = (out, c);
}

/// The text of a word, quoted as written.
pub fn word(w: &Word) -> String {
    let _ = w;
    String::new()
}

/// The head of a `for` loop as `$BASH_COMMAND` shows it: `for i in a b`.
pub fn for_head(keyword: &str, var: &[u8], words: Option<&[Word]>) -> String {
    let _ = words;
    format!("{keyword} {}", String::from_utf8_lossy(var))
}

/// The head of a `case` command as `$BASH_COMMAND` shows it.
pub fn case_head(w: &Word) -> String {
    let _ = w;
    String::from("case")
}

/// Appends an expression of `for ((...))` as `$BASH_COMMAND` shows it.
pub fn arith_part_into(out: &mut String, w: &Word) {
    let _ = (out, w);
}

/// The text of an and-or list as `jobs` shows it.
pub fn job_and_or(ao: &AndOr) -> String {
    let _ = ao;
    String::new()
}

/// The text of a command as `jobs` shows it (see [`job_and_or`]).
pub fn job_command(c: &Command) -> String {
    let _ = c;
    String::new()
}

/// A function as `declare -f` prints it, with a final newline.
pub fn function(name: &[u8], body: &Command) -> String {
    function_in(name, body, false)
}

/// A function as `declare -f` prints it, with a final newline; `posix`:
/// in POSIX mode.
pub fn function_in(name: &[u8], body: &Command, posix: bool) -> String {
    let _ = (body, posix);
    format!("{} ()\n{{\n    :\n}}\n", String::from_utf8_lossy(name))
}

/// A function's value as it is exported (`BASH_FUNC_name%%`).
pub fn function_export(body: &Command) -> String {
    let _ = body;
    String::from("() {  :\n}")
}

/// A command as `--pretty-print` prints it.
pub fn pretty(p: &Program) -> String {
    let _ = p;
    String::new()
}
