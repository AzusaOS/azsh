//! Byte-oriented arithmetic tokenization. In particular, a malformed
//! number is one token, even when only its first few digits are valid.

use super::Error;

pub(super) enum Token {
    Number(i64),
    Name { name_end: usize, end: usize },
    Op(&'static [u8]),
    End,
}

pub(super) struct Cursor {
    pub text: Vec<u8>,
    /// Start of the latest non-end token, also used in diagnostics.
    pub at: usize,
    /// Next nonblank position.
    pub pos: usize,
}

impl Cursor {
    pub fn new(text: Vec<u8>) -> Self {
        let pos = skip_blanks(&text, 0);
        Self { text, pos, at: 0 }
    }

    pub fn error(&self, message: &str) -> Error {
        self.error_at(self.at, message)
    }

    pub fn error_at(&self, at: usize, message: &str) -> Error {
        diagnostic(&self.text, at, message)
    }

    pub fn plain_assignment(&self) -> bool {
        matches!(self.text[self.pos..], [b'=', ..]) && self.text.get(self.pos + 1) != Some(&b'=')
    }

    pub fn next(
        &mut self,
        operand: bool,
        after_name: bool,
        env: &dyn super::Env,
    ) -> Result<Token, Error> {
        let s = &self.text;
        let Some(&first) = s.get(self.pos) else {
            return Ok(Token::End);
        };
        self.at = self.pos;
        let mut end = self.at + 1;
        let token = if first.is_ascii_digit() {
            while s
                .get(end)
                .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'@' | b'#'))
            {
                end += 1;
            }
            let n = number(&s[self.at..end]).map_err(|msg| diagnostic(&s[..end], self.at, msg))?;
            Token::Number(n)
        } else if name_start(&first) {
            while s
                .get(end)
                .is_some_and(|c| name_start(c) || c.is_ascii_digit())
            {
                end += 1;
            }
            let name_end = end;
            if s.get(end) == Some(&b'[') {
                let key = env.associative(&s[self.at..end]);
                end =
                    subscript_end(s, end, key).ok_or_else(|| self.error("bad array subscript"))?;
            }
            Token::Name { name_end, end }
        } else {
            let Some(op) = operator(&s[self.at..], after_name) else {
                return Err(self.error(if operand {
                    "arithmetic syntax error: operand expected"
                } else {
                    "arithmetic syntax error: invalid arithmetic operator"
                }));
            };
            end = self.at + op.len();
            Token::Op(op)
        };
        self.pos = skip_blanks(s, end);
        Ok(token)
    }
}

fn diagnostic(text: &[u8], at: usize, msg: &str) -> Error {
    let leading = text
        .iter()
        .take_while(|&&c| matches!(c, b' ' | b'\t'))
        .count();
    Error {
        expr: Some(text[leading..].to_vec()),
        msg: format!(
            "{msg} (error token is \"{}\")",
            String::from_utf8_lossy(&text[at..])
        ),
        fatal: false,
        discard: false,
    }
}

fn name_start(c: &u8) -> bool {
    c.is_ascii_alphabetic() || *c == b'_'
}

pub(super) fn skip_blanks(s: &[u8], mut pos: usize) -> usize {
    while matches!(s.get(pos), Some(b' ' | b'\t' | b'\n')) {
        pos += 1;
    }
    pos
}

// Preserve the contents for the shell, including any nested subscripts.
fn subscript_end(s: &[u8], open: usize, key: bool) -> Option<usize> {
    // A one-character associative key can itself be a bracket. After
    // expansion both `a[[]` and `a[]]` are complete references.
    if key && matches!(&s[open + 1..], [b'[' | b']', b']', ..]) {
        return Some(open + 3);
    }
    let mut depth = 1;
    let mut quote = None;
    let mut i = open + 1;
    while let Some(&c) = s.get(i) {
        i += 1;
        if c == b'\\' && quote != Some(b'\'') {
            i += 1;
        } else if quote == Some(c) {
            quote = None;
        } else if quote.is_none() {
            match c {
                b'\'' if key && i != open + 2 => {}
                b'\'' | b'"' | b'`' => quote = Some(c),
                b'[' => depth += 1,
                b']' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

fn operator(s: &[u8], after_name: bool) -> Option<&'static [u8]> {
    const OPS: &[&[u8]] = &[
        b"<<=", b">>=", b"<<", b">>", b"**", b"==", b"!=", b"<=", b">=", b"&&", b"||", b"+=",
        b"-=", b"*=", b"/=", b"%=", b"&=", b"|=", b"^=", b"+", b"-", b"*", b"/", b"%", b"<", b">",
        b"&", b"|", b"^", b"~", b"!", b"=", b"?", b":", b",", b"(", b")",
    ];
    if matches!(s, [b'+', b'+', ..] | [b'-', b'-', ..])
        && (after_name || s.get(skip_blanks(s, 2)).is_some_and(name_start))
    {
        return Some(if s[0] == b'+' { b"++" } else { b"--" });
    }
    OPS.iter().copied().find(|op| s.starts_with(op))
}

fn number(token: &[u8]) -> Result<i64, &'static str> {
    let (mut base, digits) = match token {
        [b'0', b'x' | b'X', rest @ ..] => (16, rest),
        [b'0', rest @ ..] => (8, rest),
        _ => (10, token),
    };
    let mut allow_base = base == 10;
    let mut n = 0_i64;
    for (i, &c) in digits.iter().enumerate() {
        let digit = match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'z' => c - b'a' + 10,
            b'A'..=b'Z' => c - b'A' + if base <= 36 { 10 } else { 36 },
            b'@' => 62,
            b'_' => 63,
            b'#' => {
                if !allow_base {
                    return Err("invalid number");
                }
                if !(2..=64).contains(&n) {
                    return Err("invalid arithmetic base");
                }
                if matches!(digits.get(i + 1), None | Some(b'#')) {
                    return Err("invalid integer constant");
                }
                base = n;
                allow_base = false;
                n = 0;
                continue;
            }
            _ => unreachable!(),
        };
        if i64::from(digit) >= base {
            return Err("value too great for base");
        }
        n = n.wrapping_mul(base).wrapping_add(i64::from(digit));
    }
    Ok(n)
}
