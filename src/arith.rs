//! Shell arithmetic: `$((...))` and `((...))`, on 64-bit integers with C
//! precedence, as bash does.

/// What an expression reads and assigns.
pub trait Env {
    /// The value of a variable.
    fn get(&mut self, name: &[u8]) -> Option<Vec<u8>>;
    /// Assigns a variable.
    fn set(&mut self, name: &[u8], value: i64) -> Result<(), String>;
    /// The value of `name[sub]` (`sub` as written: an expression, or the
    /// key of an associative array).
    fn get_elem(&mut self, name: &[u8], sub: &[u8]) -> Result<Option<Vec<u8>>, String> {
        let _ = (name, sub);
        Ok(None)
    }
    /// Assigns `name[sub]`.
    fn set_elem(&mut self, name: &[u8], sub: &[u8], value: i64) -> Result<(), String> {
        let _ = (name, sub, value);
        Err("arrays are not supported here".into())
    }
}

/// What can be assigned: a variable, or an array element.
#[derive(Clone, Debug)]
enum LValue {
    Var(Vec<u8>),
    Elem(Vec<u8>, Vec<u8>),
}

/// Evaluates `expr`.
pub fn eval(expr: &[u8], env: &mut dyn Env) -> Result<i64, String> {
    eval_depth(expr, env, 0)
}

fn eval_depth(expr: &[u8], env: &mut dyn Env, depth: usize) -> Result<i64, String> {
    if depth > 64 {
        return Err("expression recursion level exceeded".into());
    }
    let mut p = P {
        s: expr,
        i: 0,
        env,
        skip: 0,
        depth,
        last_op: 0,
    };
    p.ws();
    if p.i >= p.s.len() {
        return Ok(0);
    }
    let v = p.comma()?;
    p.ws();
    if p.i < p.s.len() {
        return Err(format!(
            "arithmetic syntax error in expression (error token is \"{}\")",
            String::from_utf8_lossy(&p.s[p.i..])
        ));
    }
    Ok(v)
}

struct P<'a, 'e> {
    s: &'a [u8],
    i: usize,
    env: &'e mut dyn Env,
    /// Inside a branch that is not evaluated: no assignments, no errors
    /// for division by zero.
    skip: u32,
    depth: usize,
    /// Where the last operator read starts: bash's "error token".
    last_op: usize,
}

/// A value, and the variable it came from (for assignments).
type Val = (i64, Option<LValue>);

impl P<'_, '_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn peek_op(&mut self, op: &[u8]) -> bool {
        self.ws();
        self.s[self.i..].starts_with(op)
    }

    fn eat(&mut self, op: &[u8]) -> bool {
        if self.peek_op(op) {
            self.last_op = self.i;
            self.i += op.len();
            true
        } else {
            false
        }
    }

    /// Eats `op` unless it is the start of one of `longer`.
    fn eat_not(&mut self, op: &[u8], longer: &[&[u8]]) -> bool {
        self.ws();
        let rest = &self.s[self.i..];
        if longer.iter().any(|l| rest.starts_with(l)) {
            return false;
        }
        self.eat(op)
    }

    fn comma(&mut self) -> Result<i64, String> {
        let mut v = self.assign()?;
        while self.eat(b",") {
            v = self.assign()?;
        }
        Ok(v)
    }

    fn assign(&mut self) -> Result<i64, String> {
        let save = self.i;
        self.ws();
        let start = self.i;
        while self.i < self.s.len()
            && (self.s[self.i].is_ascii_alphanumeric() || self.s[self.i] == b'_')
        {
            self.i += 1;
        }
        let name = self.s[start..self.i].to_vec();
        if crate::parser::is_name(&name) {
            let lv = match self.subscript()? {
                Some(sub) => LValue::Elem(name, sub),
                None => LValue::Var(name),
            };
            self.ws();
            let ops: [&[u8]; 11] = [
                b"<<=", b">>=", b"+=", b"-=", b"*=", b"/=", b"%=", b"&=", b"^=", b"|=", b"=",
            ];
            for op in ops {
                if self.s[self.i..].starts_with(op)
                    && !(op == b"=" && self.s[self.i..].starts_with(b"=="))
                {
                    self.last_op = self.i;
                    self.i += op.len();
                    let rhs = self.assign()?;
                    let v = if op == b"=" {
                        rhs
                    } else {
                        let cur = self.var(&lv)?;
                        binop(&op[..op.len() - 1], cur, rhs, self.skip > 0)?
                    };
                    if self.skip == 0 {
                        self.store(&lv, v)?;
                    }
                    return Ok(v);
                }
            }
        }
        self.i = save;
        self.ternary()
    }

    fn ternary(&mut self) -> Result<i64, String> {
        let c = self.binary(0)?;
        if !self.eat(b"?") {
            return Ok(c);
        }
        if c == 0 {
            self.skip += 1;
        }
        let a = self.assign()?;
        if c == 0 {
            self.skip -= 1;
        }
        if !self.eat(b":") {
            return Err("`:' expected for conditional expression".into());
        }
        if c != 0 {
            self.skip += 1;
        }
        let b = self.assign()?;
        if c != 0 {
            self.skip -= 1;
        }
        Ok(if c != 0 { a } else { b })
    }

    /// Binary operators by precedence level, lowest first.
    fn binary(&mut self, level: usize) -> Result<i64, String> {
        /// An operator, and the longer ones it must not be taken from.
        type Op = (&'static [u8], &'static [&'static [u8]]);
        const LEVELS: &[&[Op]] = &[
            &[(b"||", &[])],
            &[(b"&&", &[])],
            &[(b"|", &[b"||", b"|="])],
            &[(b"^", &[b"^="])],
            &[(b"&", &[b"&&", b"&="])],
            &[(b"==", &[]), (b"!=", &[])],
            &[
                (b"<=", &[]),
                (b">=", &[]),
                (b"<", &[b"<<"]),
                (b">", &[b">>"]),
            ],
            &[(b"<<", &[b"<<="]), (b">>", &[b">>="])],
            &[(b"+", &[b"++", b"+="]), (b"-", &[b"--", b"-="])],
            &[(b"*", &[b"**", b"*="]), (b"/", &[b"/="]), (b"%", &[b"%="])],
        ];
        if level == LEVELS.len() {
            return self.power();
        }
        let mut lhs = self.binary(level + 1)?;
        'outer: loop {
            for (op, longer) in LEVELS[level] {
                if self.eat_not(op, longer) {
                    let short = *op == b"||" || *op == b"&&";
                    let skip_rhs =
                        short && ((*op == b"||" && lhs != 0) || (*op == b"&&" && lhs == 0));
                    if skip_rhs {
                        self.skip += 1;
                    }
                    self.ws();
                    let at = self.i;
                    let rhs = self.binary(level + 1)?;
                    if skip_rhs {
                        self.skip -= 1;
                    }
                    lhs =
                        binop(op, lhs, rhs, self.skip > 0).map_err(|e| self.token_error(e, at))?;
                    continue 'outer;
                }
            }
            return Ok(lhs);
        }
    }

    fn power(&mut self) -> Result<i64, String> {
        let base = self.unary()?;
        if self.eat(b"**") {
            self.ws();
            let at = self.i;
            let exp = self.power()?;
            return binop(b"**", base, exp, self.skip > 0).map_err(|e| self.token_error(e, at));
        }
        Ok(base)
    }

    /// `msg (error token is "...")`, the token starting at `at`.
    fn token_error(&self, msg: String, at: usize) -> String {
        format!(
            "{msg} (error token is \"{}\")",
            String::from_utf8_lossy(&self.s[at.min(self.s.len())..])
        )
    }

    fn unary(&mut self) -> Result<i64, String> {
        if self.eat(b"++") || self.eat(b"--") {
            let inc = if self.s[self.i - 1] == b'+' { 1 } else { -1 };
            let (_, name) = self.postfix()?;
            let Some(name) = name else {
                return Err("assignment requires a variable".into());
            };
            let v = self.var(&name)?.wrapping_add(inc);
            if self.skip == 0 {
                self.store(&name, v)?;
            }
            return Ok(v);
        }
        if self.eat_not(b"-", &[b"-="]) {
            return Ok(self.unary()?.wrapping_neg());
        }
        if self.eat_not(b"+", &[b"+="]) {
            return self.unary();
        }
        if self.eat_not(b"!", &[b"!="]) {
            return Ok((self.unary()? == 0) as i64);
        }
        if self.eat(b"~") {
            return Ok(!self.unary()?);
        }
        Ok(self.postfix()?.0)
    }

    fn postfix(&mut self) -> Result<Val, String> {
        let (v, name) = self.primary()?;
        if let Some(n) = &name {
            for (op, d) in [(&b"++"[..], 1i64), (b"--", -1)] {
                if self.eat(op) {
                    if self.skip == 0 {
                        self.store(n, v.wrapping_add(d))?;
                    }
                    return Ok((v, None));
                }
            }
        }
        Ok((v, name))
    }

    /// After a name: `[sub]`, the subscript text.
    fn subscript(&mut self) -> Result<Option<Vec<u8>>, String> {
        if self.s.get(self.i) != Some(&b'[') {
            return Ok(None);
        }
        let start = self.i + 1;
        let mut depth = 0;
        let mut j = start;
        while j < self.s.len() {
            match self.s[j] {
                b'[' => depth += 1,
                b']' if depth == 0 => {
                    self.i = j + 1;
                    return Ok(Some(self.s[start..j].to_vec()));
                }
                b']' => depth -= 1,
                _ => {}
            }
            j += 1;
        }
        Err("missing `]'".into())
    }

    fn store(&mut self, lv: &LValue, v: i64) -> Result<(), String> {
        match lv {
            LValue::Var(n) => self.env.set(n, v),
            LValue::Elem(n, sub) => self.env.set_elem(n, sub, v),
        }
    }

    fn var(&mut self, lv: &LValue) -> Result<i64, String> {
        let value = match lv {
            LValue::Var(n) => self.env.get(n),
            LValue::Elem(n, sub) => {
                if self.skip > 0 {
                    None
                } else {
                    self.env.get_elem(n, sub)?
                }
            }
        };
        match value {
            None => Ok(0),
            Some(v) if v.iter().all(u8::is_ascii_whitespace) => Ok(0),
            Some(v) => {
                if let Some(n) = parse_number(v.trim_ascii()) {
                    return Ok(n);
                }
                eval_depth(&v, self.env, self.depth + 1)
            }
        }
    }

    fn primary(&mut self) -> Result<Val, String> {
        self.ws();
        let Some(&c) = self.s.get(self.i) else {
            return Err(format!(
                "arithmetic syntax error: operand expected (error token is \"{}\")",
                String::from_utf8_lossy(&self.s[self.last_op.min(self.s.len())..])
            ));
        };
        if c == b'(' {
            self.i += 1;
            let v = self.comma()?;
            if !self.eat(b")") {
                return Err("missing `)'".into());
            }
            return Ok((v, None));
        }
        let start = self.i;
        while self.i < self.s.len()
            && (self.s[self.i].is_ascii_alphanumeric()
                || matches!(self.s[self.i], b'_' | b'#' | b'@'))
        {
            self.i += 1;
        }
        let tok = &self.s[start..self.i];
        if tok.is_empty() {
            return Err(format!(
                "arithmetic syntax error: operand expected (error token is \"{}\")",
                String::from_utf8_lossy(&self.s[start..])
            ));
        }
        if tok[0].is_ascii_digit() {
            return parse_number(tok).map(|n| (n, None)).ok_or_else(|| {
                format!(
                    "value too great for base (error token is \"{}\")",
                    String::from_utf8_lossy(tok)
                )
            });
        }
        if !crate::parser::is_name(tok) {
            return Err(format!(
                "{}: syntax error in expression",
                String::from_utf8_lossy(tok)
            ));
        }
        let name = tok.to_vec();
        let lv = match self.subscript()? {
            Some(sub) => LValue::Elem(name, sub),
            None => LValue::Var(name),
        };
        let v = self.var(&lv)?;
        Ok((v, Some(lv)))
    }
}

fn binop(op: &[u8], a: i64, b: i64, skip: bool) -> Result<i64, String> {
    Ok(match op {
        b"||" => (a != 0 || b != 0) as i64,
        b"&&" => (a != 0 && b != 0) as i64,
        b"|" => a | b,
        b"^" => a ^ b,
        b"&" => a & b,
        b"==" => (a == b) as i64,
        b"!=" => (a != b) as i64,
        b"<" => (a < b) as i64,
        b"<=" => (a <= b) as i64,
        b">" => (a > b) as i64,
        b">=" => (a >= b) as i64,
        b"<<" => a.wrapping_shl(b as u32),
        b">>" => a.wrapping_shr(b as u32),
        b"+" => a.wrapping_add(b),
        b"-" => a.wrapping_sub(b),
        b"*" => a.wrapping_mul(b),
        b"/" | b"%" if b == 0 => {
            if skip {
                0
            } else {
                return Err("division by 0".into());
            }
        }
        b"/" => a.wrapping_div(b),
        b"%" => a.wrapping_rem(b),
        b"**" => {
            if b < 0 {
                return Err("exponent less than 0".into());
            }
            a.wrapping_pow(b.min(u32::MAX as i64) as u32)
        }
        _ => return Err(format!("unknown operator {}", String::from_utf8_lossy(op))),
    })
}

/// Parses an integer constant: decimal, `0x` hex, `0` octal, `base#n`.
pub fn parse_number(s: &[u8]) -> Option<i64> {
    let (neg, s) = match s.first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    if s.is_empty() {
        return None;
    }
    let (base, digits) = if let Some(h) = s.strip_prefix(b"0x").or_else(|| s.strip_prefix(b"0X")) {
        (16, h)
    } else if let Some(pos) = s.iter().position(|&c| c == b'#') {
        let b: u32 = std::str::from_utf8(&s[..pos]).ok()?.parse().ok()?;
        if !(2..=64).contains(&b) {
            return None;
        }
        (b, &s[pos + 1..])
    } else if s.len() > 1 && s[0] == b'0' {
        (8, &s[1..])
    } else {
        (10, s)
    };
    if digits.is_empty() {
        return None;
    }
    let mut v: i64 = 0;
    for &c in digits {
        let d = match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'z' => c - b'a' + 10,
            b'A'..=b'Z' if base <= 36 => c - b'A' + 10,
            b'A'..=b'Z' => c - b'A' + 36,
            b'@' => 62,
            b'_' => 63,
            _ => return None,
        } as u32;
        if d >= base {
            return None;
        }
        v = v.wrapping_mul(base as i64).wrapping_add(d as i64);
    }
    Some(if neg { v.wrapping_neg() } else { v })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    struct M(HashMap<Vec<u8>, Vec<u8>>);
    impl Env for M {
        fn get(&mut self, n: &[u8]) -> Option<Vec<u8>> {
            self.0.get(n).cloned()
        }
        fn set(&mut self, n: &[u8], v: i64) -> Result<(), String> {
            self.0.insert(n.to_vec(), v.to_string().into_bytes());
            Ok(())
        }
    }

    fn ev(s: &str, m: &mut M) -> i64 {
        eval(s.as_bytes(), m).unwrap()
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
    }

    #[test]
    fn errors() {
        let mut m = M::default();
        assert!(eval(b"1 / 0", &mut m).is_err());
        assert!(eval(b"1 +", &mut m).is_err());
        assert!(eval(b"(1", &mut m).is_err());
    }
}
