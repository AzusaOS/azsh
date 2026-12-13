//! Shell arithmetic (`$(( ))`, `(( ))`, `let`, integer variables).
//!
//! The evaluator was removed: it had been written from bash's sources,
//! which azsh (MIT) must not derive from. It is being rewritten from a
//! specification of the observed behaviour. Until then [`eval`] fails.

use std::fmt;

/// An evaluation error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    /// The expression it was found in (leading blanks removed), which
    /// messages start with; `None` for a message that stands alone (a
    /// read-only variable, `set -u`).
    pub expr: Option<Vec<u8>>,
    /// What went wrong.
    pub msg: String,
    /// An unset variable under `set -u`: the shell exits.
    pub fatal: bool,
    /// In an array subscript: the rest of the command line is abandoned.
    pub discard: bool,
}

impl Error {
    /// A message that stands alone.
    pub fn raw(msg: impl Into<String>) -> Error {
        Error {
            expr: None,
            msg: msg.into(),
            fatal: false,
            discard: false,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.expr {
            Some(e) => write!(f, "{}: {}", String::from_utf8_lossy(e), self.msg),
            None => f.write_str(&self.msg),
        }
    }
}

/// What an expression reads and assigns.
pub trait Env {
    /// The value of a variable, `None` when unset.
    fn get(&mut self, name: &[u8]) -> Option<Vec<u8>>;
    /// Assigns a variable.
    fn set(&mut self, name: &[u8], value: i64) -> Result<(), Error>;
    /// The value of `name[sub]` (`sub` as written: an expression, or the
    /// key of an associative array), and the index `sub` evaluated to
    /// for an indexed array.
    fn get_elem(
        &mut self,
        name: &[u8],
        sub: &[u8],
    ) -> Result<(Option<Vec<u8>>, Option<i64>), Error> {
        let _ = (name, sub);
        Ok((None, None))
    }
    /// Assigns `name[sub]`, at `index` when the subscript was already
    /// evaluated.
    fn set_elem(
        &mut self,
        name: &[u8],
        sub: &[u8],
        index: Option<i64>,
        value: i64,
    ) -> Result<(), Error> {
        let _ = (name, sub, index, value);
        Err(Error::raw("arrays are not supported here"))
    }
    /// Whether `name` is set, for `set -u`.
    fn is_set(&mut self, name: &[u8]) -> bool {
        let _ = name;
        true
    }
    /// `set -u`: a reference to an unset variable is an error.
    fn nounset(&self) -> bool {
        false
    }
    /// How many expressions are being evaluated (variable values and
    /// subscripts nest): kept by the environment so that it spans them.
    fn depth(&mut self) -> &mut usize;
}

/// Evaluates `expr`.
pub fn eval(expr: &[u8], env: &mut dyn Env) -> Result<i64, Error> {
    let _ = env;
    let mut e = Error::raw("arithmetic is not implemented yet");
    e.expr = Some(expr.to_vec());
    Err(e)
}
