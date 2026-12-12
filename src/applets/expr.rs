//! `expr`, as GNU expr: `|` `&` comparisons `+ - * / %` `:` and `match`,
//! `substr`, `index`, `length`, `+ TOKEN`, parentheses. Exit status: 0
//! for a non-null, non-zero result, 1 otherwise, 2 for an invalid
//! expression, 3 for another error.

use super::{err, quote};
use crate::regex::Regex;
use crate::sys;

/// A value: a number (when it reads as one) or a string.
#[derive(Clone, Debug)]
enum Val {
    Int(i128),
    Str(Vec<u8>),
}

impl Val {
    fn text(&self) -> Vec<u8> {
        match self {
            Val::Int(n) => n.to_string().into_bytes(),
            Val::Str(s) => s.clone(),
        }
    }

    /// The integer the value reads as.
    fn int(&self) -> Option<i128> {
        match self {
            Val::Int(n) => Some(*n),
            Val::Str(s) => parse_int(s),
        }
    }

    /// Null or zero: false.
    fn is_true(&self) -> bool {
        match self {
            Val::Int(n) => *n != 0,
            Val::Str(s) => !s.is_empty() && parse_int(s) != Some(0),
        }
    }
}

fn parse_int(s: &[u8]) -> Option<i128> {
    let t = std::str::from_utf8(s).ok()?;
    let digits = t.strip_prefix('-').unwrap_or(t);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse().ok()
}

/// An error and the status it gives.
struct Fail(String, i32);

fn syntax(msg: String) -> Fail {
    Fail(format!("syntax error: {msg}"), 2)
}

struct Parser<'a> {
    args: &'a [Vec<u8>],
    pos: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&[u8]> {
        self.args.get(self.pos).map(Vec::as_slice)
    }

    fn take(&mut self) -> Option<Vec<u8>> {
        let a = self.args.get(self.pos).cloned();
        if a.is_some() {
            self.pos += 1;
        }
        a
    }

    /// The operand after operator `op`.
    fn operand(&mut self, op: &[u8], f: fn(&mut Self) -> Result<Val, Fail>) -> Result<Val, Fail> {
        if self.peek().is_none() {
            return Err(syntax(format!("missing argument after {}", quote(op))));
        }
        f(self)
    }

    fn or(&mut self) -> Result<Val, Fail> {
        let mut l = self.and()?;
        while self.peek() == Some(b"|") {
            self.pos += 1;
            let r = self.operand(b"|", Self::and)?;
            l = if l.is_true() {
                l
            } else if r.is_true() {
                r
            } else {
                Val::Int(0)
            };
        }
        Ok(l)
    }

    fn and(&mut self) -> Result<Val, Fail> {
        let mut l = self.cmp()?;
        while self.peek() == Some(b"&") {
            self.pos += 1;
            let r = self.operand(b"&", Self::cmp)?;
            l = if l.is_true() && r.is_true() {
                l
            } else {
                Val::Int(0)
            };
        }
        Ok(l)
    }

    fn cmp(&mut self) -> Result<Val, Fail> {
        let mut l = self.add()?;
        while let Some(op) = self.peek().map(<[u8]>::to_vec) {
            if !matches!(
                op.as_slice(),
                b"<" | b"<=" | b"=" | b"==" | b"!=" | b">=" | b">"
            ) {
                break;
            }
            self.pos += 1;
            let r = self.operand(&op, Self::add)?;
            let ord = match (l.int(), r.int()) {
                (Some(a), Some(b)) => a.cmp(&b),
                _ => l.text().cmp(&r.text()),
            };
            use std::cmp::Ordering::{Equal, Greater, Less};
            let v = match op.as_slice() {
                b"<" => ord == Less,
                b"<=" => ord != Greater,
                b"=" | b"==" => ord == Equal,
                b"!=" => ord != Equal,
                b">=" => ord != Less,
                _ => ord == Greater,
            };
            l = Val::Int(i128::from(v));
        }
        Ok(l)
    }

    fn add(&mut self) -> Result<Val, Fail> {
        let mut l = self.mul()?;
        while let Some(op) = self.peek().map(<[u8]>::to_vec) {
            if op != b"+" && op != b"-" {
                break;
            }
            self.pos += 1;
            let r = self.operand(&op, Self::mul)?;
            let (Some(a), Some(b)) = (l.int(), r.int()) else {
                return Err(Fail("non-integer argument".into(), 2));
            };
            let v = if op == b"+" {
                a.checked_add(b)
            } else {
                a.checked_sub(b)
            };
            l = Val::Int(v.ok_or_else(|| Fail("result is too large".into(), 3))?);
        }
        Ok(l)
    }

    fn mul(&mut self) -> Result<Val, Fail> {
        let mut l = self.colon()?;
        while let Some(op) = self.peek().map(<[u8]>::to_vec) {
            if !matches!(op.as_slice(), b"*" | b"/" | b"%") {
                break;
            }
            self.pos += 1;
            let r = self.operand(&op, Self::colon)?;
            let (Some(a), Some(b)) = (l.int(), r.int()) else {
                return Err(Fail("non-integer argument".into(), 2));
            };
            let v = match op.as_slice() {
                b"*" => a.checked_mul(b),
                _ if b == 0 => return Err(Fail("division by zero".into(), 2)),
                b"/" => a.checked_div(b),
                _ => a.checked_rem(b),
            };
            l = Val::Int(v.ok_or_else(|| Fail("result is too large".into(), 3))?);
        }
        Ok(l)
    }

    fn colon(&mut self) -> Result<Val, Fail> {
        let mut l = self.primary()?;
        while self.peek() == Some(b":") {
            self.pos += 1;
            let r = self.operand(b":", Self::primary)?;
            l = matches(&l.text(), &r.text())?;
        }
        Ok(l)
    }

    fn primary(&mut self) -> Result<Val, Fail> {
        let Some(a) = self.take() else {
            return Err(syntax("missing argument".into()));
        };
        // A keyword followed by nothing is taken as a string.
        let more = self.peek().is_some();
        match a.as_slice() {
            b"(" => {
                if self.peek().is_none() {
                    return Err(syntax(format!("expecting ')' after {}", quote(b"("))));
                }
                let v = self.or()?;
                match self.take() {
                    Some(c) if c == b")" => Ok(v),
                    Some(c) => Err(syntax(format!("expecting ')' instead of {}", quote(&c)))),
                    None => Err(syntax(format!(
                        "expecting ')' after {}",
                        quote(self.args.get(self.pos - 1).map_or(&b""[..], Vec::as_slice))
                    ))),
                }
            }
            b")" => Err(syntax(format!("unexpected {}", quote(b")")))),
            b"+" => match self.take() {
                Some(t) => Ok(Val::Str(t)),
                None => Err(syntax(format!("missing argument after {}", quote(b"+")))),
            },
            b"length" if more => {
                let s = self.primary()?.text();
                let n = if super::utf8_locale() {
                    String::from_utf8_lossy(&s).chars().count()
                } else {
                    s.len()
                };
                Ok(Val::Int(n as i128))
            }
            b"length" => Err(syntax(format!(
                "missing argument after {}",
                quote(b"length")
            ))),
            b"match" if more => {
                let s = self.primary()?.text();
                if self.peek().is_none() {
                    return Err(syntax(format!(
                        "missing argument after {}",
                        quote(&self.args[self.pos - 1])
                    )));
                }
                let r = self.primary()?.text();
                matches(&s, &r)
            }
            b"substr" if more => {
                let s = self.primary()?.text();
                let p = self.primary()?;
                let n = self.primary()?;
                let (Some(p), Some(n)) = (p.int(), n.int()) else {
                    return Ok(Val::Str(Vec::new()));
                };
                let chars: Vec<char> = String::from_utf8_lossy(&s).chars().collect();
                if p < 1 || n < 1 || p as usize > chars.len() {
                    return Ok(Val::Str(Vec::new()));
                }
                let start = p as usize - 1;
                let end = (start + n.min(chars.len() as i128) as usize).min(chars.len());
                Ok(Val::Str(
                    chars[start..end].iter().collect::<String>().into_bytes(),
                ))
            }
            b"index" if more => {
                let s = self.primary()?.text();
                let c = self.primary()?.text();
                let pos = s.iter().position(|b| c.contains(b)).map_or(0, |i| i + 1);
                Ok(Val::Int(pos as i128))
            }
            _ => Ok(Val::Str(a)),
        }
    }
}

/// `STRING : REGEX`: the BRE anchored at the start; `\1` when it has a
/// group, else the length matched.
fn matches(s: &[u8], re: &[u8]) -> Result<Val, Fail> {
    let mut pat = b"^".to_vec();
    pat.extend_from_slice(&super::grep::bre_to_ere(re));
    let r = Regex::new(&pat, false).map_err(|e| Fail(e, 2))?;
    let caps = r.captures(s);
    if r.groups() > 0 {
        return Ok(Val::Str(
            match caps.and_then(|c| c.get(1).copied().flatten()) {
                Some((a, b)) => s[a..b].to_vec(),
                None => Vec::new(),
            },
        ));
    }
    let n = caps.and_then(|c| c[0]).map_or(0, |(_, e)| {
        if super::utf8_locale() {
            String::from_utf8_lossy(&s[..e]).chars().count()
        } else {
            e
        }
    });
    Ok(Val::Int(n as i128))
}

/// `expr EXPRESSION`
pub fn expr(argv: &[Vec<u8>]) -> i32 {
    let mut args = &argv[1..];
    match args.first().map(Vec::as_slice) {
        Some(b"--help") => return super::help("expr", "EXPRESSION"),
        Some(b"--version") => return super::version("expr"),
        Some(b"--") => args = &args[1..],
        _ => {}
    }
    if args.is_empty() {
        err("expr", "missing operand");
        super::usage_hint("expr");
        return 2;
    }
    let mut p = Parser { args, pos: 0 };
    let r = p.or().and_then(|v| match p.peek() {
        Some(x) => Err(syntax(format!("unexpected argument {}", quote(x)))),
        None => Ok(v),
    });
    match r {
        Ok(v) => {
            let mut t = v.text();
            t.push(b'\n');
            if sys::write_all(1, &t).is_err() {
                return 3;
            }
            i32::from(!v.is_true())
        }
        Err(Fail(msg, code)) => {
            err("expr", msg);
            code
        }
    }
}
