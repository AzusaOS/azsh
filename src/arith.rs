//! Shell arithmetic: `$((...))` and `((...))`, on 64-bit integers with C
//! precedence. A port of bash's `expr.c`: the same tokens, the same
//! grammar, and the same error messages and "error tokens".

use std::fmt;

/// How deep expressions may nest through variable values (`x=y y=x`),
/// as bash's `MAX_EXPR_RECURSION_LEVEL`.
const MAX_DEPTH: usize = 1024;

/// An evaluation error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    /// The expression it was found in (leading blanks removed), which
    /// messages start with; `None` for a message that stands alone (a
    /// read-only variable, `set -u`).
    pub expr: Option<Vec<u8>>,
    /// What went wrong, with bash's `(error token is "...")`.
    pub msg: String,
    /// An unset variable under `set -u`: the shell exits.
    pub fatal: bool,
    /// Too deep: the expression that nested it reports it.
    too_deep: bool,
    /// In an array subscript: the command line is abandoned (bash's
    /// `jump_to_top_level (DISCARD)`).
    pub discard: bool,
}

impl Error {
    /// A message that stands alone.
    pub fn raw(msg: impl Into<String>) -> Error {
        Error {
            expr: None,
            msg: msg.into(),
            fatal: false,
            too_deep: false,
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
    if expr.iter().all(|&c| is_blank(c)) {
        return Ok(0);
    }
    if *env.depth() >= MAX_DEPTH {
        return Err(Error {
            too_deep: true,
            discard: false,
            ..Error::raw("expression recursion level exceeded")
        });
    }
    *env.depth() += 1;
    let mut p = P {
        s: expr,
        tp: 0,
        lasttp: 0,
        curtok: Tok::Eof,
        lasttok: Tok::Eof,
        tokval: 0,
        tokstr: None,
        lval: LVal::default(),
        assigntok: b'=',
        noeval: 0,
        env,
    };
    let r = p.run();
    *p.env.depth() -= 1;
    r
}

fn is_blank(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n')
}

fn var_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

fn var_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// A token, as bash's `readtok` returns them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tok {
    Eof,
    /// A one-character operator: `= > < + - * / % ! ( ) & | ^ ~ ? : ,`.
    Op(u8),
    EqEq,
    Neq,
    Leq,
    Geq,
    Str,
    Num,
    Land,
    Lor,
    Lsh,
    Rsh,
    /// `op=`: the operator is in [`P::assigntok`].
    OpAssign,
    Cond,
    Power,
    PreInc,
    PreDec,
    PostInc,
    PostDec,
}

impl Tok {
    /// bash's `_is_arithop`.
    fn is_arithop(self) -> bool {
        matches!(self, Tok::Op(_))
    }

    /// bash's `_is_multiop`.
    fn is_multiop(self) -> bool {
        matches!(
            self,
            Tok::EqEq
                | Tok::Neq
                | Tok::Leq
                | Tok::Geq
                | Tok::Land
                | Tok::Lor
                | Tok::Lsh
                | Tok::Rsh
                | Tok::OpAssign
                | Tok::Cond
                | Tok::Power
                | Tok::PreInc
                | Tok::PreDec
                | Tok::PostInc
                | Tok::PostDec
        )
    }
}

/// The variable the last name token referred to: its text (`a[i]`) and,
/// for an array element whose subscript was evaluated, the index.
#[derive(Clone, Debug, Default)]
struct LVal {
    text: Vec<u8>,
    index: Option<i64>,
}

/// Assignment operators: `assigntok` values for `<<=` and `>>=`.
const LSH_ASSIGN: u8 = b'L';
const RSH_ASSIGN: u8 = b'R';

struct P<'a, 'e> {
    s: &'a [u8],
    /// Where the next token starts.
    tp: usize,
    /// Where the last token read starts: the "error token".
    lasttp: usize,
    curtok: Tok,
    lasttok: Tok,
    tokval: i64,
    /// The text of the last name token.
    tokstr: Option<Vec<u8>>,
    lval: LVal,
    assigntok: u8,
    /// Inside a part that is not evaluated: no assignments, no lookups,
    /// no division errors.
    noeval: u32,
    env: &'e mut dyn Env,
}

type R = Result<i64, Error>;

impl P<'_, '_> {
    fn run(&mut self) -> R {
        self.readtok()?;
        let v = self.comma()?;
        if self.curtok != Tok::Eof {
            return Err(self.error("arithmetic syntax error in expression"));
        }
        Ok(v)
    }

    /// bash's `evalerror`: the expression, the message, the error token.
    fn error(&self, msg: &str) -> Error {
        self.error_upto(msg, self.s.len())
    }

    /// An error while the expression is seen as ending at `end` (bash
    /// cuts it after a number being converted).
    fn error_upto(&self, msg: &str, end: usize) -> Error {
        let s = &self.s[..end.min(self.s.len())];
        let start = s.iter().position(|&c| !is_blank(c)).unwrap_or(s.len());
        let tok = &s[self.lasttp.min(s.len())..];
        Error {
            expr: Some(s[start..].to_vec()),
            msg: format!(
                "{msg} (error token is \"{}\")",
                String::from_utf8_lossy(tok)
            ),
            fatal: false,
            too_deep: false,
            discard: false,
        }
    }

    /// An error from evaluating a nested expression: too deep is
    /// reported as found here.
    fn nested(&self, e: Error) -> Error {
        if e.too_deep { self.too_deep(None) } else { e }
    }

    fn comma(&mut self) -> R {
        let mut v = self.assign()?;
        while self.curtok == Tok::Op(b',') {
            self.readtok()?;
            v = self.assign()?;
        }
        Ok(v)
    }

    fn assign(&mut self) -> R {
        let mut value = self.cond()?;
        if self.curtok == Tok::Op(b'=') || self.curtok == Tok::OpAssign {
            let special = self.curtok == Tok::OpAssign;
            if self.lasttok != Tok::Str {
                return Err(self.error("attempted assignment to non-variable"));
            }
            let op = self.assigntok;
            let lvalue = value;
            let Some(lhs) = self.tokstr.clone() else {
                return Err(self.error("attempted assignment to non-variable"));
            };
            // The element's index, if its subscript was evaluated.
            let lind = if self.lval.text == lhs {
                self.lval.index
            } else {
                None
            };
            self.readtok()?;
            value = self.assign()?;
            if special {
                if matches!(op, b'/' | b'%') && value == 0 {
                    if self.noeval == 0 {
                        return Err(self.error("division by 0"));
                    }
                    value = 1;
                }
                value = match op {
                    b'*' => lvalue.wrapping_mul(value),
                    b'/' | b'%' if lvalue == i64::MIN && value == -1 => {
                        if op == b'/' {
                            i64::MIN
                        } else {
                            0
                        }
                    }
                    b'/' => lvalue / value,
                    b'%' => lvalue % value,
                    b'+' => lvalue.wrapping_add(value),
                    b'-' => lvalue.wrapping_sub(value),
                    LSH_ASSIGN => lvalue.wrapping_shl(value as u32),
                    RSH_ASSIGN => lvalue.wrapping_shr(value as u32),
                    b'&' => lvalue & value,
                    b'|' => lvalue | value,
                    b'^' => lvalue ^ value,
                    _ => return Err(self.error("bug: bad expassign token")),
                };
            }
            if self.noeval == 0 {
                self.bind(&lhs, lind, value)?;
            }
            self.tokstr = None;
        }
        Ok(value)
    }

    /// Assigns `value` to the variable or element written `text`.
    fn bind(&mut self, text: &[u8], index: Option<i64>, value: i64) -> Result<(), Error> {
        match crate::vars::split_subscript(text) {
            Some((name, sub)) => self.env.set_elem(name, sub, index, value),
            None => self.env.set(text, value),
        }
    }

    fn cond(&mut self) -> R {
        let cval = self.lor()?;
        if self.curtok != Tok::Op(b'?') {
            return Ok(cval);
        }
        // The first token of a branch not taken is not evaluated either.
        if cval == 0 {
            self.noeval += 1;
        }
        let val1 = self.readtok().and_then(|()| {
            if matches!(self.curtok, Tok::Eof | Tok::Op(b':')) {
                return Err(self.error("expression expected"));
            }
            self.comma()
        });
        if cval == 0 {
            self.noeval -= 1;
        }
        let val1 = val1?;
        if self.curtok != Tok::Op(b':') {
            return Err(self.error("`:' expected for conditional expression"));
        }
        if cval != 0 {
            self.noeval += 1;
        }
        let val2 = self.readtok().and_then(|()| {
            if self.curtok == Tok::Eof {
                return Err(self.error("expression expected"));
            }
            self.cond()
        });
        if cval != 0 {
            self.noeval -= 1;
        }
        let val2 = val2?;
        self.lasttok = Tok::Cond;
        Ok(if cval != 0 { val1 } else { val2 })
    }

    fn lor(&mut self) -> R {
        let mut val1 = self.land()?;
        while self.curtok == Tok::Lor {
            let skip = val1 != 0;
            if skip {
                self.noeval += 1;
            }
            let val2 = self.readtok().and_then(|()| self.land());
            if skip {
                self.noeval -= 1;
            }
            let val2 = val2?;
            val1 = (val1 != 0 || val2 != 0) as i64;
            self.lasttok = Tok::Lor;
        }
        Ok(val1)
    }

    fn land(&mut self) -> R {
        let mut val1 = self.binary(0)?;
        while self.curtok == Tok::Land {
            let skip = val1 == 0;
            if skip {
                self.noeval += 1;
            }
            let val2 = self.readtok().and_then(|()| self.binary(0));
            if skip {
                self.noeval -= 1;
            }
            let val2 = val2?;
            val1 = (val1 != 0 && val2 != 0) as i64;
            self.lasttok = Tok::Land;
        }
        Ok(val1)
    }

    /// The binary operators from `|` to `* / %`, by precedence climbing:
    /// `level` is the lowest precedence taken.
    fn binary(&mut self, level: u8) -> R {
        let mut val1 = self.power()?;
        loop {
            let prec = match self.curtok {
                Tok::Op(b'|') => 0,
                Tok::Op(b'^') => 1,
                Tok::Op(b'&') => 2,
                Tok::EqEq | Tok::Neq => 3,
                Tok::Leq | Tok::Geq | Tok::Op(b'<') | Tok::Op(b'>') => 4,
                Tok::Lsh | Tok::Rsh => 5,
                Tok::Op(b'+') | Tok::Op(b'-') => 6,
                Tok::Op(b'*') | Tok::Op(b'/') | Tok::Op(b'%') => 7,
                _ => return Ok(val1),
            };
            if prec < level {
                return Ok(val1);
            }
            let op = self.curtok;
            // Where a division's right operand starts, for its error.
            let stp = self.tp;
            self.readtok()?;
            let mut val2 = self.binary(prec + 1)?;
            val1 = match op {
                Tok::Op(b'|') => val1 | val2,
                Tok::Op(b'^') => val1 ^ val2,
                Tok::Op(b'&') => val1 & val2,
                Tok::EqEq => (val1 == val2) as i64,
                Tok::Neq => (val1 != val2) as i64,
                Tok::Leq => (val1 <= val2) as i64,
                Tok::Geq => (val1 >= val2) as i64,
                Tok::Op(b'<') => (val1 < val2) as i64,
                Tok::Op(b'>') => (val1 > val2) as i64,
                Tok::Lsh => val1.wrapping_shl(val2 as u32),
                Tok::Rsh => val1.wrapping_shr(val2 as u32),
                Tok::Op(b'+') => val1.wrapping_add(val2),
                Tok::Op(b'-') => val1.wrapping_sub(val2),
                Tok::Op(b'*') => val1.wrapping_mul(val2),
                Tok::Op(c) => {
                    if val2 == 0 {
                        if self.noeval == 0 {
                            let mut at = stp;
                            while at < self.s.len() && is_blank(self.s[at]) {
                                at += 1;
                            }
                            self.lasttp = at;
                            return Err(self.error("division by 0"));
                        }
                        val2 = 1;
                    }
                    if val1 == i64::MIN && val2 == -1 {
                        if c == b'/' { i64::MIN } else { 0 }
                    } else if c == b'/' {
                        val1 / val2
                    } else {
                        val1 % val2
                    }
                }
                _ => val1,
            };
            self.lasttok = Tok::Num;
        }
    }

    fn power(&mut self) -> R {
        let val1 = self.unary()?;
        if self.curtok == Tok::Power {
            self.readtok()?;
            // Right-associative.
            let val2 = self.power()?;
            self.lasttok = Tok::Num;
            if val2 == 0 {
                return Ok(1);
            }
            if val2 < 0 {
                if self.noeval > 0 {
                    return Ok(1);
                }
                return Err(self.error("exponent less than 0"));
            }
            return Ok(ipow(val1, val2));
        }
        Ok(val1)
    }

    fn unary(&mut self) -> R {
        let v = match self.curtok {
            Tok::Op(b'!') => {
                self.readtok()?;
                (self.unary()? == 0) as i64
            }
            Tok::Op(b'~') => {
                self.readtok()?;
                !self.unary()?
            }
            Tok::Op(b'-') => {
                self.readtok()?;
                self.unary()?.wrapping_neg()
            }
            Tok::Op(b'+') => {
                self.readtok()?;
                self.unary()?
            }
            _ => return self.exp0(),
        };
        self.lasttok = Tok::Num;
        Ok(v)
    }

    fn exp0(&mut self) -> R {
        match self.curtok {
            Tok::PreInc | Tok::PreDec => {
                let stok = self.curtok;
                self.lasttok = stok;
                self.readtok()?;
                if self.curtok != Tok::Str {
                    return Err(
                        self.error("identifier expected after pre-increment or pre-decrement")
                    );
                }
                let v = self
                    .tokval
                    .wrapping_add(if stok == Tok::PreInc { 1 } else { -1 });
                if self.noeval == 0
                    && let Some(text) = self.tokstr.clone()
                {
                    let index = if self.lval.text == text {
                        self.lval.index
                    } else {
                        None
                    };
                    self.bind(&text, index, v)?;
                }
                // So that `--x=7` is an error.
                self.curtok = Tok::Num;
                self.readtok()?;
                Ok(v)
            }
            Tok::Op(b'(') => {
                self.readtok()?;
                let v = self.comma()?;
                if self.curtok != Tok::Op(b')') {
                    return Err(self.error("missing `)'"));
                }
                self.readtok()?;
                Ok(v)
            }
            Tok::Num => {
                let v = self.tokval;
                self.readtok()?;
                Ok(v)
            }
            Tok::Str => {
                let v = self.tokval;
                let text = self.tokstr.clone();
                let lval = self.lval.clone();
                self.readtok()?;
                if matches!(self.curtok, Tok::PostInc | Tok::PostDec) {
                    let d = if self.curtok == Tok::PostInc { 1 } else { -1 };
                    self.tokstr = text.clone();
                    self.lasttok = Tok::Str;
                    if self.noeval == 0
                        && let Some(text) = text
                    {
                        let index = if lval.text == text { lval.index } else { None };
                        self.bind(&text, index, v.wrapping_add(d))?;
                    }
                    // So that `x++=7` is an error.
                    self.curtok = Tok::Num;
                    self.readtok()?;
                }
                Ok(v)
            }
            _ => Err(self.error("arithmetic syntax error: operand expected")),
        }
    }

    /// Reads the next token into `curtok` (bash's `readtok`).
    fn readtok(&mut self) -> Result<(), Error> {
        let s = self.s;
        let mut cp = self.tp;
        while cp < s.len() && is_blank(s[cp]) {
            cp += 1;
        }
        if cp >= s.len() {
            self.lasttok = self.curtok;
            self.curtok = Tok::Eof;
            self.tp = cp;
            return Ok(());
        }
        let start = cp;
        self.lasttp = start;
        let c = s[cp];
        cp += 1;
        if var_start(c) {
            while cp < s.len() && var_char(s[cp]) {
                cp += 1;
            }
            let mut sub = false;
            if s.get(cp) == Some(&b'[') {
                match skip_subscript(s, cp) {
                    Some(end) => {
                        cp = end + 1;
                        sub = true;
                    }
                    None => return Err(self.error("bad array subscript")),
                }
            }
            let text = s[start..cp].to_vec();
            self.tp = cp;
            // A plain assignment does not read the variable.
            let mut j = cp;
            while j < s.len() && is_blank(s[j]) {
                j += 1;
            }
            let peek_eq = s.get(j) == Some(&b'=') && s.get(j + 1) != Some(&b'=');
            self.lval = LVal::default();
            self.tokval = if matches!(self.lasttok, Tok::PreInc | Tok::PreDec) || !peek_eq {
                self.streval(&text, sub)?
            } else {
                0
            };
            self.tokstr = Some(text);
            self.lasttok = self.curtok;
            self.curtok = Tok::Str;
            return Ok(());
        }
        if c.is_ascii_digit() {
            while cp < s.len()
                && (s[cp].is_ascii_alphanumeric() || matches!(s[cp], b'#' | b'@' | b'_'))
            {
                cp += 1;
            }
            self.tokval = self.strlong(&s[start..cp], cp)?;
            self.tp = cp;
            self.lasttok = self.curtok;
            self.curtok = Tok::Num;
            return Ok(());
        }
        let c1 = s.get(cp).copied().unwrap_or(0);
        cp += 1;
        let tok = match (c, c1) {
            (b'=', b'=') => Tok::EqEq,
            (b'!', b'=') => Tok::Neq,
            (b'>', b'=') => Tok::Geq,
            (b'<', b'=') => Tok::Leq,
            (b'<', b'<') | (b'>', b'>') => {
                if s.get(cp) == Some(&b'=') {
                    cp += 1;
                    self.assigntok = if c == b'<' { LSH_ASSIGN } else { RSH_ASSIGN };
                    Tok::OpAssign
                } else if c == b'<' {
                    Tok::Lsh
                } else {
                    Tok::Rsh
                }
            }
            (b'&', b'&') => Tok::Land,
            (b'|', b'|') => Tok::Lor,
            (b'*', b'*') => Tok::Power,
            (b'-' | b'+', _) if c1 == c && self.curtok == Tok::Str => {
                if c == b'-' {
                    Tok::PostDec
                } else {
                    Tok::PostInc
                }
            }
            (b'-' | b'+', _)
                if c1 == c
                    && self.curtok == Tok::Num
                    && matches!(self.lasttok, Tok::PreInc | Tok::PreDec) =>
            {
                // `--x++`.
                return Err(self.error(if c == b'-' {
                    "--: assignment requires lvalue"
                } else {
                    "++: assignment requires lvalue"
                }));
            }
            (b'-' | b'+', _) if c1 == c => {
                let mut xp = cp;
                while xp < s.len() && is_blank(s[xp]) {
                    xp += 1;
                }
                if xp < s.len() && var_start(s[xp]) {
                    if c == b'-' { Tok::PreDec } else { Tok::PreInc }
                } else {
                    // Two unary operators.
                    cp -= 1;
                    Tok::Op(c)
                }
            }
            (b'*' | b'/' | b'%' | b'+' | b'-' | b'&' | b'^' | b'|', b'=') => {
                self.assigntok = c;
                Tok::OpAssign
            }
            _ => {
                cp -= 1;
                if !b"=><+-*/%!()&|^~?:,".contains(&c) {
                    self.tp = cp;
                    let cur = self.curtok;
                    return Err(self.error(
                        if cur == Tok::Eof || cur.is_arithop() || cur.is_multiop() {
                            "arithmetic syntax error: operand expected"
                        } else {
                            "arithmetic syntax error: invalid arithmetic operator"
                        },
                    ));
                }
                Tok::Op(c)
            }
        };
        self.tp = cp;
        self.lasttok = self.curtok;
        self.curtok = tok;
        Ok(())
    }

    /// The value of the variable or element written `text` (bash's
    /// `expr_streval`): its value, itself evaluated as an expression.
    fn streval(&mut self, text: &[u8], sub: bool) -> R {
        if self.noeval > 0 {
            return Ok(0);
        }
        let (name, subscript) = match sub.then(|| crate::vars::split_subscript(text)).flatten() {
            Some((n, s)) => (n, Some(s)),
            None => (text, None),
        };
        if self.env.nounset() && !self.env.is_set(name) {
            return Err(Error {
                fatal: true,
                ..Error::raw(format!(
                    "{}: unbound variable",
                    String::from_utf8_lossy(name)
                ))
            });
        }
        let value = match subscript {
            Some(sub) => {
                let (v, index) = self.env.get_elem(name, sub).map_err(|e| self.nested(e))?;
                self.lval = LVal {
                    text: text.to_vec(),
                    index,
                };
                v
            }
            None => {
                self.lval = LVal {
                    text: text.to_vec(),
                    index: None,
                };
                self.env.get(name)
            }
        };
        let Some(mut value) = value else {
            return Ok(0);
        };
        // A value that is only a name is followed without recursing (as
        // deep as bash would recurse), not to use up the stack on
        // `x=y y=x`. `prev` is the expression that names it.
        let base = *self.env.depth();
        let mut level = base;
        let mut prev: Option<Vec<u8>> = None;
        loop {
            let t = value.trim_ascii();
            if t.is_empty() {
                return Ok(0);
            }
            // A plain decimal number needs no parser.
            if t.len() < 19 && t.iter().all(u8::is_ascii_digit) && (t[0] != b'0' || t.len() == 1) {
                return Ok(std::str::from_utf8(t)
                    .ok()
                    .and_then(|x| x.parse().ok())
                    .unwrap_or(0));
            }
            if !(var_start(t[0]) && t.iter().all(|&c| var_char(c))) {
                break;
            }
            if level >= MAX_DEPTH {
                return Err(self.too_deep(prev.as_deref()));
            }
            level += 1;
            let name = t.to_vec();
            if self.env.nounset() && !self.env.is_set(&name) {
                return Err(Error {
                    fatal: true,
                    ..Error::raw(format!(
                        "{}: unbound variable",
                        String::from_utf8_lossy(&name)
                    ))
                });
            }
            let Some(next) = self.env.get(&name) else {
                return Ok(0);
            };
            prev = Some(std::mem::replace(&mut value, next));
        }
        *self.env.depth() = level;
        let r = eval(&value, self.env);
        *self.env.depth() = base;
        r.map_err(|e| {
            if e.too_deep {
                self.too_deep(prev.as_deref())
            } else {
                e
            }
        })
    }

    /// "expression recursion level exceeded", in this expression or in
    /// `inner`, a lone name this one led to.
    fn too_deep(&self, inner: Option<&[u8]>) -> Error {
        const MSG: &str = "expression recursion level exceeded";
        match inner {
            None => self.error(MSG),
            Some(text) => {
                let start = text
                    .iter()
                    .position(|&c| !is_blank(c))
                    .unwrap_or(text.len());
                let t = String::from_utf8_lossy(&text[start..]);
                Error {
                    expr: Some(text[start..].to_vec()),
                    msg: format!("{MSG} (error token is \"{t}\")"),
                    ..Error::raw("")
                }
            }
        }
    }

    /// An integer constant (bash's `strlong`): decimal, `0` octal, `0x`
    /// hexadecimal, `base#digits`.
    fn strlong(&self, num: &[u8], end: usize) -> R {
        let mut s = num;
        let mut base: i64 = 10;
        let mut foundbase = false;
        if s.first() == Some(&b'0') {
            s = &s[1..];
            if s.is_empty() {
                return Ok(0);
            }
            if matches!(s[0], b'x' | b'X') {
                base = 16;
                s = &s[1..];
            } else {
                base = 8;
            }
            foundbase = true;
        }
        let mut val: i64 = 0;
        let mut i = 0;
        while i < s.len() {
            let c = s[i];
            i += 1;
            if c == b'#' {
                if foundbase {
                    return Err(self.error_upto("invalid number", end));
                }
                if !(2..=64).contains(&val) {
                    return Err(self.error_upto("invalid arithmetic base", end));
                }
                base = val;
                val = 0;
                foundbase = true;
                if !s
                    .get(i)
                    .is_some_and(|&d| d.is_ascii_alphanumeric() || d == b'@' || d == b'_')
                {
                    return Err(self.error_upto("invalid integer constant", end));
                }
                continue;
            }
            let d = match c {
                b'0'..=b'9' => c - b'0',
                b'a'..=b'z' => c - b'a' + 10,
                b'A'..=b'Z' if base <= 36 => c - b'A' + 10,
                b'A'..=b'Z' => c - b'A' + 36,
                b'@' => 62,
                b'_' => 63,
                _ => break,
            } as i64;
            if d >= base {
                return Err(self.error_upto("value too great for base", end));
            }
            val = val.wrapping_mul(base).wrapping_add(d);
        }
        Ok(val)
    }
}

/// Where the `]` closing the subscript that starts at `open` is.
fn skip_subscript(s: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0;
    for (j, &c) in s.iter().enumerate().skip(open) {
        match c {
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
            _ => {}
        }
    }
    None
}

/// `base ** exp`, wrapping as bash's `ipow`.
fn ipow(mut base: i64, mut exp: i64) -> i64 {
    let mut result: i64 = 1;
    while exp != 0 {
        if exp & 1 != 0 {
            result = result.wrapping_mul(base);
        }
        exp >>= 1;
        base = base.wrapping_mul(base);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    struct M(HashMap<Vec<u8>, Vec<u8>>, usize);
    impl Env for M {
        fn get(&mut self, n: &[u8]) -> Option<Vec<u8>> {
            self.0.get(n).cloned()
        }
        fn set(&mut self, n: &[u8], v: i64) -> Result<(), Error> {
            self.0.insert(n.to_vec(), v.to_string().into_bytes());
            Ok(())
        }
        fn depth(&mut self) -> &mut usize {
            &mut self.1
        }
    }

    fn ev(s: &str, m: &mut M) -> i64 {
        eval(s.as_bytes(), m).unwrap()
    }

    fn err(s: &str) -> String {
        eval(s.as_bytes(), &mut M::default())
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn precedence() {
        let mut m = M::default();
        assert_eq!(ev("1 + 2 * 3", &mut m), 7);
        assert_eq!(ev("(1 + 2) * 3", &mut m), 9);
        assert_eq!(ev("2 ** 3 ** 2", &mut m), 512);
        assert_eq!(ev("-2 + 5 % 3", &mut m), 0);
        assert_eq!(ev("1 < 2 && 3 > 2", &mut m), 1);
        assert_eq!(ev("0 ? 4 : 5", &mut m), 5);
        assert_eq!(ev("0x10 + 010 + 2#11", &mut m), 16 + 8 + 3);
        assert_eq!(ev("1 << 4 | 1", &mut m), 17);
        assert_eq!(ev("", &mut m), 0);
        assert_eq!(ev("0x", &mut m), 0);
        assert_eq!(ev("++5", &mut m), 5);
        assert_eq!(ev("- -1", &mut m), 1);
        assert_eq!(ev("-9223372036854775807-1", &mut m), i64::MIN);
        assert_eq!(ev("(-9223372036854775807-1) / -1", &mut m), i64::MIN);
    }

    #[test]
    fn variables_and_assignment() {
        let mut m = M::default();
        assert_eq!(ev("x = 5", &mut m), 5);
        assert_eq!(ev("x += 2", &mut m), 7);
        assert_eq!(ev("x++", &mut m), 7);
        assert_eq!(ev("x", &mut m), 8);
        assert_eq!(ev("++x * 2", &mut m), 18);
        assert_eq!(ev("y", &mut m), 0);
        assert_eq!(ev("x == 9", &mut m), 1);
        // Short-circuit: no assignment, no division error.
        assert_eq!(ev("0 && (z = 1 / 0)", &mut m), 0);
        assert_eq!(ev("z", &mut m), 0);
        m.0.insert(b"e".to_vec(), b"2*3".to_vec());
        assert_eq!(ev("e + 1", &mut m), 7);
    }

    #[test]
    fn errors() {
        assert_eq!(err("1 / 0"), "1 / 0: division by 0 (error token is \"0\")");
        assert_eq!(
            err("1 +"),
            "1 +: arithmetic syntax error: operand expected (error token is \"+\")"
        );
        assert_eq!(err("(1"), "(1: missing `)' (error token is \"1\")");
        assert_eq!(
            err("2**-1"),
            "2**-1: exponent less than 0 (error token is \"1\")"
        );
        assert_eq!(
            err("1#"),
            "1#: invalid arithmetic base (error token is \"1#\")"
        );
        assert_eq!(
            err("x=1=2"),
            "x=1=2: attempted assignment to non-variable (error token is \"=2\")"
        );
        assert_eq!(
            err("1 @ 2"),
            "1 @ 2: arithmetic syntax error: invalid arithmetic operator (error token is \"@ 2\")"
        );
        let mut m = M::default();
        m.0.insert(b"x".to_vec(), b"x".to_vec());
        assert_eq!(
            eval(b"x", &mut m).unwrap_err().to_string(),
            "x: expression recursion level exceeded (error token is \"x\")"
        );
    }
}
