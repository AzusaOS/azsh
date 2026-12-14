//! Shell arithmetic (`$(( ))`, `(( ))`, `let`, integer variables).
//!
//! Implements the observed behavior in `docs/spec/arith.md`. Expressions
//! execute as tokens arrive, so side effects survive a later parse error.
//! Both pending operators and nested expressions live on explicit stacks.

use std::fmt;

mod lex;
use lex::{Cursor, Token};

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

/// How the shell interprets the text between brackets.
pub enum Subscript {
    /// A key to pass directly to `get_elem` and `set_elem`.
    Key(Vec<u8>),
    /// Arithmetic to evaluate before reading or storing an element.
    Index(Vec<u8>),
}

/// What an expression reads and assigns.
pub trait Env {
    /// The value of a variable, `None` when unset.
    fn get(&mut self, name: &[u8]) -> Option<Vec<u8>>;
    /// Assigns a variable.
    fn set(&mut self, name: &[u8], value: i64) -> Result<(), Error>;
    /// A bare name may be a reference to an element. Its subscript is
    /// stored unexpanded, just like a variable's arithmetic value.
    fn element_reference<'a>(&'a self, _name: &'a [u8]) -> Option<(&'a [u8], &'a [u8])> {
        None
    }
    /// Whether a subscript contains a string key rather than arithmetic.
    fn associative(&self, _name: &[u8]) -> bool {
        false
    }
    /// Prepares a subscript for use. The shell has already expanded a
    /// direct arithmetic expression, but not a variable's value.
    fn subscript(&mut self, _name: &[u8], sub: &[u8], _expanded: bool) -> Result<Subscript, Error> {
        Ok(Subscript::Key(sub.to_vec()))
    }
    /// Reads an indexed element when `subscript` returned `Index`.
    fn get_index(&mut self, name: &[u8], index: i64) -> Result<Option<Vec<u8>>, Error> {
        self.get_elem(name, index.to_string().as_bytes())
            .map(|(v, _)| v)
    }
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

/// Evaluates an expression after shell expansion.
pub fn eval(expr: &[u8], env: &mut dyn Env) -> Result<i64, Error> {
    evaluate(expr, env, true)
}

/// Evaluates a `let` argument or integer assignment. Array subscripts in
/// such expressions still need expansion.
pub fn eval_raw(expr: &[u8], env: &mut dyn Env) -> Result<i64, Error> {
    evaluate(expr, env, false)
}

const MAX_DEPTH: usize = 1024;
const TOO_DEEP: &str = "expression recursion level exceeded";

fn evaluate(expr: &[u8], env: &mut dyn Env, expanded: bool) -> Result<i64, Error> {
    let outer = *env.depth();
    let mut current = Expression::new(expr.to_vec(), expanded);
    if outer >= MAX_DEPTH {
        return Err(current.input.error(TOO_DEEP));
    }
    *env.depth() += 1;
    let result = current.run(env);
    *env.depth() = outer;
    result
}

/// A bare name remains assignable until an operator or grouping consumes it.
/// Keep the resolved index for compound assignments such as `a[i++] += 1`.
struct Place {
    name: Vec<u8>,
    sub: Option<Vec<u8>>,
    expanded: bool,
    index: Option<i64>,
}

impl Place {
    fn write(&self, env: &mut dyn Env, number: i64) -> Result<(), Error> {
        match &self.sub {
            Some(sub) => env.set_elem(&self.name, sub, self.index, number),
            None => env.set(&self.name, number),
        }
    }
}

struct Value {
    number: i64,
    place: Option<Place>,
}

impl Value {
    fn plain(number: i64) -> Self {
        Self {
            number,
            place: None,
        }
    }
}

struct Pending {
    op: &'static [u8],
    precedence: u8,
    left: Option<Value>,
    rhs_start: usize,
    active: bool,
}

struct Expression {
    input: Cursor,
    expanded: bool,
    /// Whether side effects and reads are enabled in this branch.
    active: bool,
    ops: Vec<Pending>,
    value: Option<Value>,
}

enum Step {
    Next,
    Evaluate(Vec<u8>, Resume),
    Done(i64),
}

/// What the enclosing expression needs from a nested evaluation.
enum Resume {
    Value(Place),
    ReadIndex(Place),
    WriteIndex(Place, i64),
}

impl Expression {
    fn new(text: Vec<u8>, expanded: bool) -> Self {
        let input = Cursor::new(text);
        let empty = input.pos == input.text.len();
        Self {
            input,
            expanded,
            active: true,
            ops: Vec::new(),
            value: empty.then_some(Value::plain(0)),
        }
    }

    fn run(&mut self, env: &mut dyn Env) -> Result<i64, Error> {
        let mut parents = Vec::new();
        let mut step = Step::Next;
        // A subscript failure abandons the command even when that failure
        // occurs deeper down in the value of a variable used as the index.
        let mut indices = 0;
        loop {
            let result = match step {
                Step::Next => self.step(env),
                Step::Evaluate(text, resume) => {
                    let index = !matches!(resume, Resume::Value(_));
                    if *env.depth() >= MAX_DEPTH {
                        Err(self.input.error(TOO_DEEP))
                    } else {
                        indices += usize::from(index);
                        *env.depth() += 1;
                        let outer = std::mem::replace(self, Self::new(text, index));
                        parents.push((outer, resume));
                        Ok(Step::Next)
                    }
                }
                Step::Done(value) => {
                    let Some((parent, resume)) = parents.pop() else {
                        return Ok(value);
                    };
                    *self = parent;
                    indices -= usize::from(!matches!(resume, Resume::Value(_)));
                    *env.depth() -= 1;
                    self.resume(env, resume, value)
                }
            };
            step = result.map_err(|mut e| {
                e.discard |= indices != 0;
                e
            })?;
        }
    }

    fn resume(&mut self, env: &mut dyn Env, resume: Resume, number: i64) -> Result<Step, Error> {
        match resume {
            Resume::Value(place) => {
                self.value = Some(Value {
                    number,
                    place: Some(place),
                });
            }
            Resume::ReadIndex(mut place) => {
                place.index = Some(number);
                let text = env.get_index(&place.name, number)?;
                return self.read_value(env, place, text);
            }
            Resume::WriteIndex(mut place, value) => {
                place.index = Some(number);
                place.write(env, value)?;
            }
        }
        Ok(Step::Next)
    }

    fn read_value(
        &mut self,
        env: &mut dyn Env,
        place: Place,
        text: Option<Vec<u8>>,
    ) -> Result<Step, Error> {
        if text.is_none() && env.nounset() && !env.is_set(&place.name) {
            let mut err = Error::raw(format!(
                "{}: unbound variable",
                String::from_utf8_lossy(&place.name)
            ));
            err.fatal = true;
            return Err(err);
        }
        if let Some(text) = text
            && lex::skip_blanks(&text, 0) != text.len()
        {
            return Ok(Step::Evaluate(text, Resume::Value(place)));
        }
        self.value = Some(Value {
            number: 0,
            place: Some(place),
        });
        Ok(Step::Next)
    }

    fn name(&mut self, env: &mut dyn Env, name_end: usize, end: usize) -> Result<Step, Error> {
        let input = &self.input;
        let mut place = Place {
            name: input.text[input.at..name_end].to_vec(),
            sub: (end > name_end).then(|| input.text[name_end + 1..end - 1].to_vec()),
            expanded: self.expanded,
            index: None,
        };
        if self.active
            && place.sub.is_none()
            && let Some((name, sub)) = env.element_reference(&place.name)
        {
            place.sub = Some(sub.to_vec());
            place.name = name.to_vec();
            place.expanded = false;
        }
        // Only a plain assignment can overwrite the target without
        // reading its value or evaluating its subscript first.
        if !self.active
            || (input.plain_assignment()
                && !self
                    .ops
                    .last()
                    .is_some_and(|p| matches!(p.op, b"++" | b"--")))
        {
            self.value = Some(Value {
                number: 0,
                place: Some(place),
            });
            return Ok(Step::Next);
        }
        let text = if let Some(sub) = place.sub.as_mut() {
            match env.subscript(&place.name, sub, place.expanded)? {
                Subscript::Index(expr) => {
                    return Ok(Step::Evaluate(expr, Resume::ReadIndex(place)));
                }
                Subscript::Key(key) => *sub = key,
            }
            let (text, index) = env.get_elem(&place.name, sub)?;
            place.index = index;
            text
        } else {
            env.get(&place.name)
        };
        self.read_value(env, place, text)
    }

    fn step(&mut self, env: &mut dyn Env) -> Result<Step, Error> {
        let after_name = self.value.as_ref().is_some_and(|v| v.place.is_some());
        let token = self.input.next(self.value.is_none(), after_name, env)?;
        if self.value.is_none() {
            match token {
                Token::Number(n) => self.value = Some(Value::plain(n)),
                Token::Name { name_end, end } => return self.name(env, name_end, end),
                Token::Op(op @ (b"(" | b"+" | b"-" | b"!" | b"~" | b"++" | b"--")) => {
                    self.push(op, if op == b"(" { 0 } else { 15 });
                }
                _ => {
                    if self.ops.last().is_some_and(|p| {
                        (p.op == b"?" && matches!(token, Token::Op(b":")))
                            || (matches!(p.op, b"?" | b":") && matches!(token, Token::End))
                    }) {
                        return Err(self.input.error("expression expected"));
                    }
                    return Err(self
                        .input
                        .error("arithmetic syntax error: operand expected"));
                }
            }
            return Ok(Step::Next);
        }

        let op = match token {
            Token::Op(op) => op,
            _ => &[][..],
        };
        if after_name && matches!(op, b"++" | b"--") {
            if self
                .ops
                .last()
                .is_some_and(|p| matches!(p.op, b"++" | b"--"))
            {
                self.reduce(env)?;
                let op = String::from_utf8_lossy(op);
                return Err(self
                    .input
                    .error(&format!("{op}: assignment requires lvalue")));
            }
            let v = self.value.take().unwrap();
            self.increment(env, op, v, false)?;
            return Ok(Step::Next);
        }

        let prec = precedence(op);
        let right_associative = matches!(prec, 2 | 3 | 14);
        while let Some(top) = self.ops.last() {
            if top.precedence == 0
                || top.precedence < prec
                || (right_associative && top.precedence == prec)
            {
                break;
            }
            if let step @ Step::Evaluate(..) = self.reduce(env)? {
                // A plain indexed assignment encountered while reducing.
                // Resume at the same lookahead after the index is known.
                if !matches!(token, Token::End) {
                    self.input.pos = self.input.at;
                }
                return Ok(step);
            }
        }
        if prec != 0 {
            if prec == 2 && self.value.as_ref().unwrap().place.is_none() {
                return Err(self.input.error("attempted assignment to non-variable"));
            }
            self.push(op, if op == b"?" { 0 } else { prec });
            return Ok(Step::Next);
        }

        // A parenthesized expression and the middle arm of a conditional
        // both accept all operators, including comma.
        let Some(top) = self.ops.last_mut() else {
            return match token {
                Token::End => Ok(Step::Done(self.value.take().unwrap().number)),
                _ => Err(self.input.error("arithmetic syntax error in expression")),
            };
        };
        if top.op == b"(" {
            if op != b")" {
                return Err(self.input.error("missing `)'"));
            }
            self.ops.pop();
            self.value.as_mut().unwrap().place = None;
        } else {
            if op != b":" {
                return Err(self.input.error("`:' expected for conditional expression"));
            }
            top.op = b":";
            top.precedence = 3;
            top.left = self.value.take();
            self.active = top.active && !self.active;
        }
        Ok(Step::Next)
    }

    fn push(&mut self, op: &'static [u8], precedence: u8) {
        let left = self.value.take();
        let active = self.active;
        if let Some(v) = &left {
            self.active &= match op {
                b"&&" | b"?" => v.number != 0,
                b"||" => v.number == 0,
                _ => true,
            };
        }
        self.ops.push(Pending {
            op,
            precedence,
            left,
            rhs_start: self.input.pos,
            active,
        });
    }

    fn increment(
        &mut self,
        env: &mut dyn Env,
        op: &[u8],
        value: Value,
        prefix: bool,
    ) -> Result<(), Error> {
        let old = value.number;
        let new = old.wrapping_add(if op == b"++" { 1 } else { -1 });
        if self.active {
            value.place.unwrap().write(env, new)?;
        }
        self.value = Some(Value::plain(if prefix { new } else { old }));
        Ok(())
    }

    fn reduce(&mut self, env: &mut dyn Env) -> Result<Step, Error> {
        let Pending {
            op,
            left,
            rhs_start,
            active,
            precedence,
        } = self.ops.pop().unwrap();
        let right_active = self.active;
        self.active = active;
        let right = self.value.take().unwrap();
        let rhs = right.number;
        if !active {
            self.value = Some(Value::plain(0));
            return Ok(Step::Next);
        }
        let Some(left) = left else {
            let n = match op {
                b"+" => rhs,
                b"-" => rhs.wrapping_neg(),
                b"!" => i64::from(rhs == 0),
                b"~" => !rhs,
                b"++" | b"--" => {
                    self.increment(env, op, right, true)?;
                    return Ok(Step::Next);
                }
                _ => unreachable!(),
            };
            self.value = Some(Value::plain(n));
            return Ok(Step::Next);
        };
        let n = match op {
            b"=" => rhs,
            b":" => {
                if right_active {
                    rhs
                } else {
                    left.number
                }
            }
            // Division errors in a compound assignment identify the
            // lookahead after the RHS, not the start of the divisor.
            _ if precedence == 2 => {
                self.binary(&op[..op.len() - 1], left.number, rhs, self.input.at)?
            }
            _ => self.binary(op, left.number, rhs, rhs_start)?,
        };
        self.value = Some(Value::plain(n));
        if precedence == 2 {
            let mut place = left.place.unwrap();
            if op == b"="
                && let Some(sub) = &mut place.sub
            {
                match env.subscript(&place.name, sub, place.expanded)? {
                    Subscript::Index(expr) => {
                        return Ok(Step::Evaluate(expr, Resume::WriteIndex(place, n)));
                    }
                    Subscript::Key(key) => *sub = key,
                }
            }
            place.write(env, n)?;
        }
        Ok(Step::Next)
    }

    fn binary(&self, op: &[u8], l: i64, r: i64, start: usize) -> Result<i64, Error> {
        Ok(match op {
            b"," => r,
            b"||" => i64::from(l != 0 || r != 0),
            b"&&" => i64::from(l != 0 && r != 0),
            b"|" => l | r,
            b"^" => l ^ r,
            b"&" => l & r,
            b"==" => i64::from(l == r),
            b"!=" => i64::from(l != r),
            b"<" => i64::from(l < r),
            b"<=" => i64::from(l <= r),
            b">" => i64::from(l > r),
            b">=" => i64::from(l >= r),
            b"<<" => l.wrapping_shl(r as u32),
            b">>" => l.wrapping_shr(r as u32),
            b"+" => l.wrapping_add(r),
            b"-" => l.wrapping_sub(r),
            b"*" => l.wrapping_mul(r),
            b"/" | b"%" if r == 0 => return Err(self.input.error_at(start, "division by 0")),
            b"/" => l.wrapping_div(r),
            b"%" => l.wrapping_rem(r),
            b"**" if r < 0 => return Err(self.input.error("exponent less than 0")),
            b"**" => power(l, r),
            _ => unreachable!(),
        })
    }
}

fn power(mut base: i64, mut exponent: i64) -> i64 {
    let mut n = 1_i64;
    while exponent != 0 {
        if exponent & 1 != 0 {
            n = n.wrapping_mul(base);
        }
        base = base.wrapping_mul(base);
        exponent >>= 1;
    }
    n
}

fn precedence(op: &[u8]) -> u8 {
    match op {
        b"," => 1,
        b"=" | b"+=" | b"-=" | b"*=" | b"/=" | b"%=" | b"<<=" | b">>=" | b"&=" | b"^=" | b"|=" => 2,
        b"?" => 3,
        b"||" => 4,
        b"&&" => 5,
        b"|" => 6,
        b"^" => 7,
        b"&" => 8,
        b"==" | b"!=" => 9,
        b"<" | b"<=" | b">" | b">=" => 10,
        b"<<" | b">>" => 11,
        b"+" | b"-" => 12,
        b"*" | b"/" | b"%" => 13,
        b"**" => 14,
        _ => 0,
    }
}
