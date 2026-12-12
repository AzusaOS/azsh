//! The `printf` builtin, as bash has it: every C conversion plus `%b`,
//! `%q`, `%Q` and `%(fmt)T`, `-v var`, and the format reused until the
//! arguments run out.

use crate::shell::{Exec, Shell, lossy};
use crate::sys;

/// Appends `c` (a code point) as UTF-8.
fn push_char(out: &mut Vec<u8>, c: u32) {
    match char::from_u32(c) {
        Some(ch) => {
            let mut b = [0u8; 4];
            out.extend_from_slice(ch.encode_utf8(&mut b).as_bytes());
        }
        None => out.push(b'?'),
    }
}

/// How escapes are read: in a format, in a `%b` argument, or by `echo`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EscapeMode {
    /// A `printf` format: `\NNN` octal; `\c` is not special.
    Format,
    /// A `%b` argument: `\0NNN` and `\NNN`; `\c` ends all output.
    Arg,
    /// `echo -e`: `\0NNN` only; `\c` ends all output.
    Echo,
}

/// Reads one escape at `s[i]` (just after the backslash). Returns the
/// new index, or `None` for `\c` where it stops output. Errors (a `\x`
/// with no digit) are reported through `warn`.
pub fn escape_at(
    s: &[u8],
    mut i: usize,
    mode: EscapeMode,
    out: &mut Vec<u8>,
    warn: &mut dyn FnMut(&str),
) -> Option<usize> {
    let Some(&e) = s.get(i) else {
        out.push(b'\\');
        return Some(i);
    };
    i += 1;
    let digits = |i: &mut usize, max: usize, radix: u32| -> (u32, usize) {
        let mut v = 0u32;
        let mut n = 0;
        while n < max
            && let Some(d) = s.get(*i).and_then(|&c| (c as char).to_digit(radix))
        {
            v = v.wrapping_mul(radix).wrapping_add(d);
            *i += 1;
            n += 1;
        }
        (v, n)
    };
    match e {
        b'a' => out.push(7),
        b'b' => out.push(8),
        b'e' | b'E' => out.push(27),
        b'f' => out.push(12),
        b'n' => out.push(b'\n'),
        b'r' => out.push(b'\r'),
        b't' => out.push(b'\t'),
        b'v' => out.push(11),
        b'\\' => out.push(b'\\'),
        b'\'' | b'"' | b'?' if mode == EscapeMode::Format => out.push(e),
        b'c' if mode != EscapeMode::Format => return None,
        b'0' if mode != EscapeMode::Format => {
            let (v, _) = digits(&mut i, 3, 8);
            out.push(v as u8);
        }
        b'1'..=b'7' if mode != EscapeMode::Echo => {
            i -= 1;
            let (v, _) = digits(&mut i, 3, 8);
            out.push(v as u8);
        }
        b'0'..=b'7' if mode == EscapeMode::Format => {
            i -= 1;
            let (v, _) = digits(&mut i, 3, 8);
            out.push(v as u8);
        }
        b'x' => {
            let (v, n) = digits(&mut i, 2, 16);
            if n == 0 {
                if mode != EscapeMode::Echo {
                    warn("missing hex digit for \\x");
                }
                out.extend_from_slice(b"\\x");
            } else {
                out.push(v as u8);
            }
        }
        b'u' | b'U' => {
            let (v, n) = digits(&mut i, if e == b'u' { 4 } else { 8 }, 16);
            if n == 0 {
                if mode != EscapeMode::Echo {
                    warn(&format!("missing unicode digit for \\{}", e as char));
                }
                out.push(b'\\');
                out.push(e);
            } else {
                push_char(out, v);
            }
        }
        _ => {
            out.push(b'\\');
            out.push(e);
        }
    }
    Some(i)
}

/// Interprets the escapes of `s` in `mode`. Returns `false` when `\c`
/// asked to stop all output.
pub fn expand_escapes(s: &[u8], mode: EscapeMode, out: &mut Vec<u8>) -> bool {
    let mut i = 0;
    while i < s.len() {
        if s[i] != b'\\' {
            out.push(s[i]);
            i += 1;
            continue;
        }
        match escape_at(s, i + 1, mode, out, &mut |_| {}) {
            Some(n) => i = n,
            None => return false,
        }
    }
    true
}

// ---- quoting ----------------------------------------------------------------

/// Quotes `s` as `$'...'`, with C escapes for what is not printable.
pub fn quote_dollar(s: &[u8]) -> Vec<u8> {
    let mut o = b"$'".to_vec();
    let text = String::from_utf8_lossy(s);
    let valid = std::str::from_utf8(s).is_ok();
    let push = |o: &mut Vec<u8>, c: u8| match c {
        7 => o.extend_from_slice(b"\\a"),
        8 => o.extend_from_slice(b"\\b"),
        b'\t' => o.extend_from_slice(b"\\t"),
        b'\n' => o.extend_from_slice(b"\\n"),
        11 => o.extend_from_slice(b"\\v"),
        12 => o.extend_from_slice(b"\\f"),
        b'\r' => o.extend_from_slice(b"\\r"),
        27 => o.extend_from_slice(b"\\E"),
        b'\'' => o.extend_from_slice(b"\\'"),
        b'\\' => o.extend_from_slice(b"\\\\"),
        c if !(0x20..0x7f).contains(&c) => o.extend_from_slice(format!("\\{c:03o}").as_bytes()),
        c => o.push(c),
    };
    if valid {
        for ch in text.chars() {
            if ch.is_ascii() {
                push(&mut o, ch as u8);
            } else if ch.is_control() {
                for b in ch.to_string().bytes() {
                    o.extend_from_slice(format!("\\{b:03o}").as_bytes());
                }
            } else {
                o.extend_from_slice(ch.to_string().as_bytes());
            }
        }
    } else {
        for &c in s {
            push(&mut o, c);
        }
    }
    o.push(b'\'');
    o
}

/// Quotes `s` for reuse as shell input, as `printf %q` does.
pub fn quote(s: &[u8]) -> Vec<u8> {
    if s.is_empty() {
        return b"''".to_vec();
    }
    let printable = std::str::from_utf8(s).is_ok_and(|t| t.chars().all(|c| !c.is_control()));
    if !printable {
        return quote_dollar(s);
    }
    let mut o = Vec::with_capacity(s.len() + 4);
    for (i, &c) in s.iter().enumerate() {
        let special = matches!(
            c,
            b' ' | b'!'
                | b'"'
                | b'$'
                | b'&'
                | b'\''
                | b'('
                | b')'
                | b'*'
                | b','
                | b';'
                | b'<'
                | b'>'
                | b'?'
                | b'['
                | b'\\'
                | b']'
                | b'^'
                | b'`'
                | b'{'
                | b'|'
                | b'}'
        ) || (i == 0 && matches!(c, b'~' | b'#'));
        if special {
            o.push(b'\\');
        }
        o.push(c);
    }
    o
}

// ---- numbers ----------------------------------------------------------------

/// What reading a numeric argument found.
enum NumErr {
    Invalid,
    Range,
}

/// Parses an integer as `strtoimax(s, &end, 0)` with bash's checks:
/// `'c` is the code of `c`; leftover text is an error (the number read
/// so far is still used).
fn parse_int(arg: &[u8]) -> (i128, Option<NumErr>) {
    if let Some(rest) = arg.strip_prefix(b"'").or_else(|| arg.strip_prefix(b"\"")) {
        let c = std::str::from_utf8(rest)
            .ok()
            .and_then(|t| t.chars().next())
            .map_or_else(
                || i128::from(rest.first().copied().unwrap_or(0)),
                |c| c as i128,
            );
        return (c, None);
    }
    let s = arg.trim_ascii_start();
    let (neg, s) = match s.first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let (radix, digits) = if s.len() > 2
        && (s.starts_with(b"0x") || s.starts_with(b"0X"))
        && s[2].is_ascii_hexdigit()
    {
        (16, &s[2..])
    } else if s.starts_with(b"0") {
        (8, s)
    } else {
        (10, s)
    };
    let mut v: i128 = 0;
    let mut n = 0;
    let mut overflow = false;
    for &c in digits {
        let Some(d) = (c as char).to_digit(radix) else {
            break;
        };
        v = v * i128::from(radix) + i128::from(d);
        if v > u64::MAX as i128 * 2 {
            overflow = true;
            v = u64::MAX as i128 * 2;
        }
        n += 1;
    }
    if neg {
        v = -v;
    }
    let consumed = n > 0;
    let rest_ok = digits[n..].iter().all(|c| c.is_ascii_whitespace());
    let err = if !consumed || !rest_ok {
        Some(NumErr::Invalid)
    } else if overflow {
        Some(NumErr::Range)
    } else {
        None
    };
    (v, err)
}

/// Parses a floating-point argument, like `strtold`.
fn parse_float(arg: &[u8]) -> (f64, Option<NumErr>) {
    if arg.starts_with(b"'") || arg.starts_with(b"\"") {
        let (v, e) = parse_int(arg);
        return (v as f64, e);
    }
    let s = std::str::from_utf8(arg.trim_ascii_start()).unwrap_or("");
    let (neg, body) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let lower = body.to_ascii_lowercase();
    let (v, used) = if lower.starts_with("0x") {
        // Hexadecimal: mantissa digits, optional `.`, optional `p` exponent.
        let b = body.as_bytes();
        let mut i = 2;
        let mut m = 0f64;
        let mut scale = 0i32;
        let mut seen = false;
        let mut dot = false;
        while i < b.len() {
            match (b[i] as char).to_digit(16) {
                Some(d) => {
                    m = m * 16.0 + f64::from(d);
                    if dot {
                        scale -= 4;
                    }
                    seen = true;
                }
                None if b[i] == b'.' && !dot => dot = true,
                None => break,
            }
            i += 1;
        }
        if i < b.len() && (b[i] == b'p' || b[i] == b'P') {
            let mut j = i + 1;
            let mut eneg = false;
            if j < b.len() && (b[j] == b'-' || b[j] == b'+') {
                eneg = b[j] == b'-';
                j += 1;
            }
            let st = j;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j > st {
                let e: i32 = body[st..j].parse().unwrap_or(0);
                scale += if eneg { -e } else { e };
                i = j;
            }
        }
        if seen {
            (m * 2f64.powi(scale), i)
        } else {
            (0.0, 1)
        }
    } else if lower.starts_with("infinity") {
        (f64::INFINITY, 8)
    } else if lower.starts_with("inf") {
        (f64::INFINITY, 3)
    } else if lower.starts_with("nan") {
        (f64::NAN, 3)
    } else {
        // The longest prefix that is a decimal number.
        let b = body.as_bytes();
        let mut i = 0;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i < b.len() && b[i] == b'.' {
            i += 1;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
        }
        let mant_end = i;
        if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
            let mut j = i + 1;
            if j < b.len() && (b[j] == b'-' || b[j] == b'+') {
                j += 1;
            }
            let st = j;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j > st {
                i = j;
            }
        }
        match body[..i].parse::<f64>() {
            Ok(v) if mant_end > 0 && body[..mant_end] != *"." => (v, i),
            _ => (0.0, 0),
        }
    };
    let v = if neg { -v } else { v };
    let rest = &body[used.min(body.len())..];
    if used == 0 || !rest.trim().is_empty() {
        return (v, Some(NumErr::Invalid));
    }
    (v, None)
}

// ---- conversions ------------------------------------------------------------

#[derive(Clone, Copy, Default)]
struct Spec {
    left: bool,
    plus: bool,
    space: bool,
    alt: bool,
    zero: bool,
    width: usize,
    prec: Option<usize>,
}

/// Pads `body` (with its `sign` and `prefix` kept in front of zeros).
fn pad_num(spec: &Spec, sign: &str, prefix: &str, body: &str, zero_ok: bool) -> Vec<u8> {
    let len = sign.len() + prefix.len() + body.len();
    let mut o = String::new();
    if spec.width > len && !spec.left {
        if spec.zero && zero_ok {
            o.push_str(sign);
            o.push_str(prefix);
            o.extend(std::iter::repeat_n('0', spec.width - len));
            o.push_str(body);
            return o.into_bytes();
        }
        o.extend(std::iter::repeat_n(' ', spec.width - len));
    }
    o.push_str(sign);
    o.push_str(prefix);
    o.push_str(body);
    if spec.left && spec.width > len {
        o.extend(std::iter::repeat_n(' ', spec.width - len));
    }
    o.into_bytes()
}

fn pad_str(spec: &Spec, s: &[u8]) -> Vec<u8> {
    let s = match spec.prec {
        Some(p) if p < s.len() => &s[..p],
        _ => s,
    };
    let mut o = Vec::with_capacity(spec.width.max(s.len()));
    if !spec.left && spec.width > s.len() {
        o.resize(spec.width - s.len(), b' ');
    }
    o.extend_from_slice(s);
    if spec.left && spec.width > s.len() {
        o.resize(spec.width, b' ');
    }
    o
}

fn fmt_int(spec: &Spec, conv: u8, v: i128) -> Vec<u8> {
    let signed = matches!(conv, b'd' | b'i');
    let (neg, mag): (bool, u128) = if signed {
        let v = v.clamp(i64::MIN as i128, i64::MAX as i128);
        (v < 0, v.unsigned_abs())
    } else {
        // Unsigned conversions see the 64-bit two's complement.
        let v = v.clamp(i64::MIN as i128, u64::MAX as i128);
        let u = if v < 0 { v as i64 as u64 } else { v as u64 };
        (false, u128::from(u))
    };
    let mut body = match conv {
        b'o' => format!("{mag:o}"),
        b'x' => format!("{mag:x}"),
        b'X' => format!("{mag:X}"),
        _ => mag.to_string(),
    };
    if let Some(p) = spec.prec {
        if p == 0 && mag == 0 {
            body.clear();
        }
        while body.len() < p {
            body.insert(0, '0');
        }
    }
    let mut prefix = "";
    if spec.alt {
        match conv {
            b'o' if !body.starts_with('0') => body.insert(0, '0'),
            b'x' if mag != 0 => prefix = "0x",
            b'X' if mag != 0 => prefix = "0X",
            _ => {}
        }
    }
    let sign = if neg {
        "-"
    } else if signed && spec.plus {
        "+"
    } else if signed && spec.space {
        " "
    } else {
        ""
    };
    pad_num(spec, sign, prefix, &body, spec.prec.is_none())
}

/// `%e`-style digits of `v` (not negative): mantissa and exponent.
fn exp_parts(v: f64, prec: usize) -> (String, i32) {
    let s = format!("{v:.prec$e}");
    let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
    (m.to_string(), e.parse().unwrap_or(0))
}

fn exp_suffix(e: i32, upper: bool) -> String {
    format!(
        "{}{}{:02}",
        if upper { 'E' } else { 'e' },
        if e < 0 { '-' } else { '+' },
        e.unsigned_abs()
    )
}

/// `%a` as glibc prints a `long double` on x86 (as bash does): the
/// first hex digit holds four bits of the 64-bit mantissa.
fn hex_float(v: f64, prec: Option<usize>, upper: bool) -> String {
    let (mut mant, mut exp): (u64, i32) = if v == 0.0 {
        (0, 0)
    } else {
        let bits = v.to_bits();
        let e = ((bits >> 52) & 0x7ff) as i32;
        let f = bits & ((1 << 52) - 1);
        if e == 0 {
            // Subnormal: normalize.
            let shift = f.leading_zeros() - 11;
            ((f << shift) << 11, -1022 - shift as i32)
        } else {
            ((1 << 63) | (f << 11), e - 1023)
        }
    };
    if v != 0.0 {
        exp -= 3;
    }
    let lead = mant >> 60;
    mant <<= 4;
    let mut frac: Vec<u8> = (0..15)
        .map(|k| ((mant >> (60 - 4 * k)) & 0xf) as u8)
        .collect();
    let mut lead = lead as u8;
    match prec {
        Some(p) if p < 15 => {
            // Round half to even on the dropped digits.
            let rest = &frac[p..];
            let half = rest[0] > 8 || (rest[0] == 8 && rest[1..].iter().any(|&d| d != 0));
            let tie = rest[0] == 8 && rest[1..].iter().all(|&d| d == 0);
            let last_odd = if p == 0 {
                lead & 1 == 1
            } else {
                frac[p - 1] & 1 == 1
            };
            frac.truncate(p);
            if half || (tie && last_odd) {
                let mut k = p;
                loop {
                    if k == 0 {
                        lead += 1;
                        if lead == 16 {
                            lead = 1;
                            exp += 4;
                        }
                        break;
                    }
                    k -= 1;
                    frac[k] += 1;
                    if frac[k] < 16 {
                        break;
                    }
                    frac[k] = 0;
                }
            }
        }
        Some(p) => frac.resize(p, 0),
        None => {
            while frac.last() == Some(&0) {
                frac.pop();
            }
        }
    }
    let digit = |d: u8| char::from_digit(u32::from(d), 16).unwrap_or('0');
    let mut s = String::from("0x");
    s.push(digit(lead));
    if !frac.is_empty() {
        s.push('.');
        s.extend(frac.iter().map(|&d| digit(d)));
    }
    s.push_str(&format!(
        "p{}{}",
        if exp < 0 { '-' } else { '+' },
        exp.unsigned_abs()
    ));
    if upper { s.to_uppercase() } else { s }
}

fn fmt_float(spec: &Spec, conv: u8, v: f64) -> Vec<u8> {
    let upper = conv.is_ascii_uppercase();
    let neg = v.is_sign_negative() && !v.is_nan();
    let a = v.abs();
    let sign = if neg {
        "-"
    } else if spec.plus {
        "+"
    } else if spec.space {
        " "
    } else {
        ""
    };
    if !a.is_finite() {
        let t = if a.is_nan() { "nan" } else { "inf" };
        let t = if upper {
            t.to_uppercase()
        } else {
            t.to_string()
        };
        return pad_num(spec, sign, "", &t, false);
    }
    let prec = spec.prec.unwrap_or(6);
    let body = match conv.to_ascii_lowercase() {
        b'f' => {
            let mut s = format!("{a:.prec$}");
            if spec.alt && prec == 0 {
                s.push('.');
            }
            s
        }
        b'e' => {
            let (mut m, e) = exp_parts(a, prec);
            if spec.alt && prec == 0 {
                m.push('.');
            }
            m + &exp_suffix(e, upper)
        }
        b'g' => {
            let p = if prec == 0 { 1 } else { prec };
            let (_, x) = exp_parts(a, p - 1);
            let mut s = if x < -4 || x >= p as i32 {
                let (m, e) = exp_parts(a, p - 1);
                let m = if spec.alt { m } else { trim_zeros(&m) };
                m + &exp_suffix(e, upper)
            } else {
                let fp = (p as i32 - 1 - x).max(0) as usize;
                let f = format!("{a:.fp$}");
                if spec.alt { f } else { trim_zeros(&f) }
            };
            if spec.alt && !s.contains('.') {
                match s.find(['e', 'E']) {
                    Some(k) => s.insert(k, '.'),
                    None => s.push('.'),
                }
            }
            s
        }
        _ => {
            let s = hex_float(a, spec.prec, upper);
            return pad_num(spec, sign, &s[..2], &s[2..], true);
        }
    };
    pad_num(spec, sign, "", &body, true)
}

fn trim_zeros(s: &str) -> String {
    if !s.contains('.') {
        return s.to_string();
    }
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// `printf [-v var] format [arguments]`
pub fn printf(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut i = 1;
    let mut var: Option<Vec<u8>> = None;
    while let Some(arg) = a.get(i) {
        match arg.as_slice() {
            b"-v" => {
                let Some(v) = a.get(i + 1) else {
                    sh.error("printf: -v: option requires an argument");
                    crate::builtins::usage("printf: usage: printf [-v var] format [arguments]");
                    return Ok(2);
                };
                var = Some(v.clone());
                i += 2;
            }
            b"--" => {
                i += 1;
                break;
            }
            o if o.len() > 1 && o[0] == b'-' && o.len() > 2 && o.starts_with(b"-v") => {
                var = Some(o[2..].to_vec());
                i += 1;
            }
            o if o.len() > 1 && o[0] == b'-' => {
                sh.error(format!("printf: {}: invalid option", lossy(&o[..2])));
                crate::builtins::usage("printf: usage: printf [-v var] format [arguments]");
                return Ok(2);
            }
            _ => break,
        }
    }
    let Some(fmt) = a.get(i) else {
        crate::builtins::usage("printf: usage: printf [-v var] format [arguments]");
        return Ok(2);
    };
    if let Some(v) = &var
        && !crate::parser::is_name(v)
    {
        sh.error(format!("printf: `{}': not a valid identifier", lossy(v)));
        return Ok(2);
    }
    let args = &a[i + 1..];
    let mut buf = Vec::new();
    let status = format(sh, fmt, args, &mut buf);
    match var {
        Some(v) => {
            sh.set_var(&v, buf)?;
            Ok(status)
        }
        None => {
            if sys::write_all(1, &buf).is_err() {
                sh.error("printf: write error: Broken pipe");
                return Ok(1);
            }
            Ok(status)
        }
    }
}

/// Formats `args` with `fmt` into `buf`, reusing the format while
/// arguments remain. Returns the status.
pub fn format(sh: &mut Shell, fmt: &[u8], args: &[Vec<u8>], buf: &mut Vec<u8>) -> i32 {
    let mut ai = 0;
    let mut status = 0;
    let mut warnings: Vec<String> = Vec::new();
    'outer: loop {
        let start_ai = ai;
        let mut i = 0;
        while i < fmt.len() {
            let c = fmt[i];
            if c == b'\\' {
                i = escape_at(fmt, i + 1, EscapeMode::Format, buf, &mut |w| {
                    warnings.push(w.to_string())
                })
                .unwrap_or(fmt.len());
                continue;
            }
            if c != b'%' {
                buf.push(c);
                i += 1;
                continue;
            }
            i += 1;
            if fmt.get(i) == Some(&b'%') {
                buf.push(b'%');
                i += 1;
                continue;
            }
            let mut spec = Spec::default();
            while let Some(&f) = fmt.get(i) {
                match f {
                    b'-' => spec.left = true,
                    b'+' => spec.plus = true,
                    b' ' => spec.space = true,
                    b'#' => spec.alt = true,
                    b'0' => spec.zero = true,
                    b'\'' => {}
                    _ => break,
                }
                i += 1;
            }
            let next_num = |sh: &mut Shell, ai: &mut usize, st: &mut i32| -> i128 {
                let arg = args.get(*ai);
                *ai += 1;
                match arg {
                    None => 0,
                    Some(a) => {
                        let (v, e) = parse_int(a);
                        match e {
                            Some(NumErr::Invalid) => {
                                sh.error(format!("printf: {}: invalid number", lossy(a)));
                                *st = 1;
                            }
                            Some(NumErr::Range) => {
                                sh.error(format!(
                                    "printf: {}: Numerical result out of range",
                                    lossy(a)
                                ));
                                *st = 1;
                            }
                            None => {}
                        }
                        v
                    }
                }
            };
            if fmt.get(i) == Some(&b'*') {
                i += 1;
                let w = next_num(sh, &mut ai, &mut status);
                if w < 0 {
                    spec.left = true;
                }
                spec.width = w.unsigned_abs().min(1 << 20) as usize;
            } else {
                while let Some(d) = fmt.get(i).filter(|d| d.is_ascii_digit()) {
                    spec.width = (spec.width * 10 + usize::from(d - b'0')).min(1 << 20);
                    i += 1;
                }
            }
            if fmt.get(i) == Some(&b'.') {
                i += 1;
                if fmt.get(i) == Some(&b'*') {
                    i += 1;
                    let p = next_num(sh, &mut ai, &mut status);
                    spec.prec = (p >= 0).then_some(p.min(1 << 20) as usize);
                } else {
                    let mut p = 0usize;
                    while let Some(d) = fmt.get(i).filter(|d| d.is_ascii_digit()) {
                        p = (p * 10 + usize::from(d - b'0')).min(1 << 20);
                        i += 1;
                    }
                    spec.prec = Some(p);
                }
            }
            // Length modifiers mean nothing here.
            while fmt.get(i).is_some_and(|c| b"hjlLtz".contains(c)) {
                i += 1;
            }
            let mut time_fmt: Option<&[u8]> = None;
            if fmt.get(i) == Some(&b'(') {
                let Some(close) = fmt[i..].iter().position(|&c| c == b')') else {
                    sh.error("printf: `(': missing time format specification");
                    status = 1;
                    break 'outer;
                };
                time_fmt = Some(&fmt[i + 1..i + close]);
                i += close + 1;
                if fmt.get(i) != Some(&b'T') {
                    sh.error("printf: `(': missing time format specification");
                    status = 1;
                    break 'outer;
                }
            }
            let Some(&conv) = fmt.get(i) else {
                sh.error("printf: `%': missing format character");
                status = 1;
                break 'outer;
            };
            i += 1;
            let arg = args.get(ai);
            let formatted = match conv {
                b's' => {
                    ai += 1;
                    pad_str(&spec, arg.map_or(&[][..], Vec::as_slice))
                }
                b'b' => {
                    ai += 1;
                    let mut o = Vec::new();
                    let go_on =
                        expand_escapes(arg.map_or(&[][..], Vec::as_slice), EscapeMode::Arg, &mut o);
                    buf.extend_from_slice(&pad_str(&spec, &o));
                    if !go_on {
                        break 'outer;
                    }
                    continue;
                }
                b'q' => {
                    ai += 1;
                    pad_str(&spec, &quote(arg.map_or(&[][..], Vec::as_slice)))
                }
                b'Q' => {
                    ai += 1;
                    let mut s = arg.map_or(&[][..], Vec::as_slice);
                    if let Some(p) = spec.prec.take() {
                        s = &s[..p.min(s.len())];
                    }
                    pad_str(&spec, &quote(s))
                }
                b'c' => {
                    ai += 1;
                    let s = arg.and_then(|a| a.first()).map_or(Vec::new(), |c| vec![*c]);
                    let spec = Spec { prec: None, ..spec };
                    pad_str(&spec, &s)
                }
                b'd' | b'i' | b'o' | b'u' | b'x' | b'X' => {
                    let v = next_num(sh, &mut ai, &mut status);
                    fmt_int(&spec, conv, v)
                }
                b'f' | b'F' | b'e' | b'E' | b'g' | b'G' | b'a' | b'A' => {
                    ai += 1;
                    let v = match arg {
                        None => 0.0,
                        Some(a) => {
                            let (v, e) = parse_float(a);
                            if e.is_some() {
                                sh.error(format!("printf: {}: invalid number", lossy(a)));
                                status = 1;
                            }
                            v
                        }
                    };
                    fmt_float(&spec, conv, v)
                }
                b'T' if time_fmt.is_some() => {
                    ai += 1;
                    let t = match arg {
                        None => -1,
                        Some(a) => {
                            let (v, e) = parse_int(a);
                            if e.is_some() {
                                sh.error(format!("printf: {}: invalid number", lossy(a)));
                                status = 1;
                            }
                            v.clamp(i64::MIN as i128, i64::MAX as i128) as i64
                        }
                    };
                    let t = if t == -1 || t == -2 {
                        crate::tz::now()
                    } else {
                        t
                    };
                    let tz = sh.vars.get(b"TZ").map(<[u8]>::to_vec);
                    let tm = crate::tz::localtime(t, tz.as_deref());
                    let tf = time_fmt.unwrap_or_default();
                    let tf = if tf.is_empty() { b"%X".as_slice() } else { tf };
                    pad_str(&spec, &crate::tz::strftime(tf, &tm))
                }
                _ => {
                    sh.error(format!(
                        "printf: `{}': invalid format character",
                        conv as char
                    ));
                    status = 1;
                    break 'outer;
                }
            };
            buf.extend_from_slice(&formatted);
        }
        if ai == start_ai || ai >= args.len() {
            break;
        }
    }
    for w in warnings {
        sh.error(format!("printf: {w}"));
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(spec: &str, conv: u8, v: f64) -> String {
        let mut s = Spec::default();
        let mut it = spec.bytes().peekable();
        while let Some(&c) = it.peek() {
            match c {
                b'-' => s.left = true,
                b'+' => s.plus = true,
                b'#' => s.alt = true,
                b'0' => s.zero = true,
                _ => break,
            }
            it.next();
        }
        let rest: String = it.map(char::from).collect();
        if let Some((w, p)) = rest.split_once('.') {
            s.width = w.parse().unwrap_or(0);
            s.prec = Some(p.parse().unwrap_or(0));
        } else {
            s.width = rest.parse().unwrap_or(0);
        }
        String::from_utf8(fmt_float(&s, conv, v)).unwrap()
    }

    #[test]
    fn floats() {
        assert_eq!(f("5.2", b'f', 2.5), " 2.50");
        assert_eq!(f("-8.3", b'e', 1234.5), "1.234e+03");
        assert_eq!(f("+", b'g', 0.0001), "+0.0001");
        assert_eq!(f("", b'g', 1e-5), "1e-05");
        assert_eq!(f("", b'g', 123456789.0), "1.23457e+08");
        assert_eq!(f("#", b'g', 1.0), "1.00000");
        assert_eq!(f("", b'G', 1e20), "1E+20");
        assert_eq!(f("", b'a', 1.0), "0x8p-3");
        assert_eq!(f("", b'A', 255.5), "0XF.F8P+4");
        assert_eq!(f(".2", b'a', 1.0), "0x8.00p-3");
        assert_eq!(f("", b'a', 0.0), "0x0p+0");
        assert_eq!(f("", b'e', -0.0), "-0.000000e+00");
    }

    #[test]
    fn quoting() {
        assert_eq!(quote(b"a b"), b"a\\ b".to_vec());
        assert_eq!(quote(b""), b"''".to_vec());
        assert_eq!(quote(b"~x"), b"\\~x".to_vec());
        assert_eq!(quote(b"a\nb"), b"$'a\\nb'".to_vec());
        assert_eq!(quote(b"\xff"), b"$'\\377'".to_vec());
    }
}
