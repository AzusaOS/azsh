//! `test`, `[` and `[[ ]]`.
//!
//! The implementation was removed: it had been written from bash's
//! sources, which azsh (MIT) must not derive from. It is being rewritten
//! from a specification of the observed behaviour. Until then every test
//! fails with status 2.

use crate::ast::CondToken;
use crate::shell::{Exec, Shell};

/// A unary file or string test (`-f`, `-z`...) with the shell's view of
/// options and variables (`-o`, `-v`, `-R`). `None`: not a unary operator.
pub fn unary_shell(sh: &Shell, op: &[u8], arg: &[u8]) -> Option<bool> {
    let _ = (sh, op, arg);
    None
}

/// The `test` builtin: 0 (true), 1 (false) or 2 (an error).
pub fn test(sh: &Shell, args: &[Vec<u8>]) -> i32 {
    test_named(sh, "test", args)
}

/// [`test()`], with errors reported as from `name` (`test` or `[`).
pub fn test_named(sh: &Shell, name: &str, args: &[Vec<u8>]) -> i32 {
    let _ = args;
    sh.error(format!("{name}: not implemented yet"));
    2
}

/// `[[ ... ]]`.
pub fn cond(sh: &mut Shell, toks: &[CondToken]) -> Exec {
    let _ = toks;
    sh.error("[[: not implemented yet");
    Ok(2)
}
