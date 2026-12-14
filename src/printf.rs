//! The `printf` builtin, as bash has it: every C conversion plus `%b`,
//! `%q`, `%Q`, `%n`, `%S`, `%C` and `%(fmt)T`, `-v var`, and the format reused until the
//! arguments run out.

use crate::encoding::Encoding;
use crate::shell::{Exec, Shell, lossy};
use crate::sys;
use std::cell::Cell;

mod ext;

use ext::Ld;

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
    i: usize,
    mode: EscapeMode,
    out: &mut Vec<u8>,
    warn: &mut dyn FnMut(&str),
) -> Option<usize> {
    escape_in(s, i, mode, out, warn, Encoding::Utf8)
}

fn escape_in(
    s: &[u8],
    mut i: usize,
    mode: EscapeMode,
    out: &mut Vec<u8>,
    warn: &mut dyn FnMut(&str),
    encoding: Encoding,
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
                encoding.push_escape(v, out);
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
    expand_escapes_warn(s, mode, out, &mut |_| {}, Encoding::Utf8)
}

/// [`expand_escapes`], reporting errors through `warn`.
pub(crate) fn expand_escapes_warn(
    s: &[u8],
    mode: EscapeMode,
    out: &mut Vec<u8>,
    warn: &mut dyn FnMut(&str),
    encoding: Encoding,
) -> bool {
    let mut i = 0;
    while i < s.len() {
        if encoding.big5_pair(&s[i..]) {
            out.extend_from_slice(&s[i..i + 2]);
            i += 2;
            continue;
        }
        if s[i] != b'\\' {
            out.push(s[i]);
            i += 1;
            continue;
        }
        match escape_in(s, i + 1, mode, out, warn, encoding) {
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
    // Valid characters stay (but control ones), invalid bytes in octal.
    for chunk in s.utf8_chunks() {
        for ch in chunk.valid().chars() {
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
        for &c in chunk.invalid() {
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
/// Parses an integer argument: a signed one as `strtoimax`, an
/// unsigned one as `strtoumax` (negative numbers wrap).
fn parse_int(arg: &[u8], signed: bool) -> (i128, Option<NumErr>) {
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
    // The magnitude, saturated just past what 64 bits hold.
    const CAP: i128 = u64::MAX as i128 + 1;
    let mut mag: i128 = 0;
    let mut n = 0;
    for &c in digits {
        let Some(d) = (c as char).to_digit(radix) else {
            break;
        };
        mag = (mag * i128::from(radix) + i128::from(d)).min(CAP);
        n += 1;
    }
    let consumed = n > 0;
    let rest_ok = digits[n..].is_empty();
    // As `strtoimax` (signed) or `strtoumax`: out of range is clamped.
    let (v, overflow) = if signed {
        let v = if neg { -mag } else { mag };
        let c = v.clamp(i64::MIN as i128, i64::MAX as i128);
        (c, c != v)
    } else if mag == CAP {
        (u64::MAX as i128, true)
    } else if neg {
        ((mag as u64).wrapping_neg() as i128, false)
    } else {
        (mag, false)
    };
    let err = if !consumed || !rest_ok {
        Some(NumErr::Invalid)
    } else if overflow {
        Some(NumErr::Range)
    } else {
        None
    };
    (v, err)
}

/// What bash says of a number it could not read (`sh_invalidnum`).
fn bad_number(a: &[u8]) -> &'static str {
    match a {
        [b'0', d, ..] if d.is_ascii_digit() => "invalid octal number",
        [b'0', b'x', ..] => "invalid hex number",
        _ => "invalid number",
    }
}

/// Parses a floating-point argument, like `strtold` (an x87 `long
/// double`, see [`ext`]).
fn parse_float(arg: &[u8]) -> (Ld, Option<NumErr>) {
    if arg.starts_with(b"'") || arg.starts_with(b"\"") {
        let (v, e) = parse_int(arg, true);
        return (ext::from_int(v), e);
    }
    let s = arg.trim_ascii_start();
    let (v, used, range) = ext::parse(s);
    if used == 0 || used < s.len() {
        return (v, Some(NumErr::Invalid));
    }
    (v, range.then_some(NumErr::Range))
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
    /// The precision was a `.` alone (no digits).
    prec_bare: bool,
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
    pad_text(spec, s, s.len())
}

fn pad_text(spec: &Spec, s: &[u8], width: usize) -> Vec<u8> {
    let spaces = spec.width.saturating_sub(width);
    let mut o = Vec::with_capacity(s.len() + spaces);
    if !spec.left {
        o.resize(spaces, b' ');
    }
    o.extend_from_slice(s);
    if spec.left {
        o.resize(s.len() + spaces, b' ');
    }
    o
}

/// Width and precision of wide conversions count characters. The output
/// buffer and %n still count bytes.
fn wide_text(spec: &Spec, bytes: &[u8], first: bool) -> Vec<u8> {
    let max = if first { 1 } else { usize::MAX };
    let limit = spec.prec.unwrap_or(max).min(max);
    let text = String::from_utf8_lossy(bytes);
    let mut end = 0;
    let mut count = 0;
    for c in text.chars().take(limit) {
        end += c.len_utf8();
        count += 1;
    }
    // Bash leaves only the padding for an invalid multibyte sequence.
    let shown = bytes
        .get(..end)
        .filter(|s| std::str::from_utf8(s).is_ok())
        .unwrap_or_default();
    pad_text(spec, shown, count)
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

fn exp_suffix(e: i64, upper: bool) -> String {
    format!(
        "{}{}{:02}",
        if upper { 'E' } else { 'e' },
        if e < 0 { '-' } else { '+' },
        e.unsigned_abs()
    )
}

/// `%a` as glibc prints a `long double` on x86 (as bash does): the
/// first hex digit holds four bits of the 64-bit mantissa.
/// `m * 2^e` is the value (`e` the exponent of the mantissa's lowest
/// bit); subnormals keep their leading zero digits, as glibc prints them.
fn hex_float(m: u64, e: i32, prec: Option<usize>, upper: bool) -> String {
    let mut mant = m;
    let mut exp = if m == 0 { 0 } else { e + 60 };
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

fn fmt_float(spec: &Spec, conv: u8, v: Ld) -> Vec<u8> {
    let upper = conv.is_ascii_uppercase();
    let neg = v.is_neg();
    let sign = if neg {
        "-"
    } else if spec.plus {
        "+"
    } else if spec.space {
        " "
    } else {
        ""
    };
    let Ld::Finite { m, e, .. } = v else {
        let t = if matches!(v, Ld::Nan(_)) {
            "nan"
        } else {
            "inf"
        };
        let t = if upper {
            t.to_uppercase()
        } else {
            t.to_string()
        };
        return pad_num(spec, sign, "", &t, false);
    };
    let prec = spec.prec.unwrap_or(6);
    let body = match conv.to_ascii_lowercase() {
        b'f' => {
            let mut s = ext::fixed(m, e, prec);
            if spec.alt && prec == 0 {
                s.push('.');
            }
            s
        }
        b'e' => {
            let (mut d, x) = ext::scientific(m, e, prec);
            if spec.alt && prec == 0 {
                d.push('.');
            }
            d + &exp_suffix(x, upper)
        }
        b'g' => {
            let p = if prec == 0 { 1 } else { prec };
            let (d, x) = ext::scientific(m, e, p - 1);
            let mut s = if x < -4 || x >= p as i64 {
                let d = if spec.alt { d } else { trim_zeros(&d) };
                d + &exp_suffix(x, upper)
            } else {
                let fp = (p as i64 - 1 - x).max(0) as usize;
                let f = ext::fixed(m, e, fp);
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
            let mut s = hex_float(m, e, spec.prec, upper);
            // `#`: a point even without digits after it.
            if spec.alt
                && !s.contains('.')
                && let Some(k) = s.find(['p', 'P'])
            {
                s.insert(k, '.');
            }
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
    // `-v name` or `-v name[subscript]`.
    let target = match var.as_deref() {
        None => None,
        Some(v) => match crate::builtins::AssignmentTarget::parse(sh, v) {
            Some(target) => Some(target),
            None => {
                sh.error(format!("printf: `{}': not a valid identifier", lossy(v)));
                return Ok(2);
            }
        },
    };
    let args = &a[i + 1..];
    let mut buf = Vec::new();
    let status = format_to(sh, fmt, args, &mut buf, var.is_none());
    match target {
        Some(target) => {
            target.assign(sh, "printf", buf)?;
            Ok(status)
        }
        None => {
            if let Err(e) = sys::write_all(1, &buf) {
                sh.error(format!("printf: write error: {}", sys::strerror(e)));
                return Ok(1);
            }
            Ok(status)
        }
    }
}

/// Formats `args` with `fmt` into `buf`, reusing the format while
/// arguments remain. Returns the status.
pub fn format(sh: &mut Shell, fmt: &[u8], args: &[Vec<u8>], buf: &mut Vec<u8>) -> i32 {
    format_to(sh, fmt, args, buf, false)
}

/// Writes an error message. With `stream`, the complete lines formatted
/// so far are written first: bash's standard output is line-buffered.
fn perr(sh: &Shell, buf: &mut Vec<u8>, stream: Option<&Cell<usize>>, msg: impl AsRef<str>) {
    if let Some(flushed) = stream
        && let Some(nl) = buf.iter().rposition(|&c| c == b'\n')
    {
        let _ = sys::write_all(1, &buf[..=nl]);
        buf.drain(..=nl);
        flushed.set(flushed.get() + nl + 1);
    }
    sh.error(msg);
}

/// [`format`]; with `stream`, complete lines are written out before an
/// error message.
fn format_to(sh: &mut Shell, fmt: &[u8], args: &[Vec<u8>], buf: &mut Vec<u8>, stream: bool) -> i32 {
    let encoding = sh.encoding();
    let mut ai = 0;
    let mut status = 0;
    let mut warnings: Vec<String> = Vec::new();
    // %n starts over on every pass through the format. A diagnostic can
    // flush complete lines before the count is requested.
    let flushed = Cell::new(0);
    let stream = stream.then_some(&flushed);
    'outer: loop {
        let start_ai = ai;
        let start_bytes = flushed.get() + buf.len();
        let mut i = 0;
        while i < fmt.len() {
            if encoding.big5_pair(&fmt[i..]) {
                buf.extend_from_slice(&fmt[i..i + 2]);
                i += 2;
                continue;
            }
            let c = fmt[i];
            if c == b'\\' {
                i = escape_in(
                    fmt,
                    i + 1,
                    EscapeMode::Format,
                    buf,
                    &mut |w| warnings.push(w.to_string()),
                    encoding,
                )
                .unwrap_or(fmt.len());
                for w in warnings.drain(..) {
                    perr(sh, buf, stream, format!("printf: {w}"));
                }
                continue;
            }
            if c != b'%' {
                buf.push(c);
                i += 1;
                continue;
            }
            let spec_start = i;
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
            let next_num = |sh: &mut Shell,
                            buf: &mut Vec<u8>,
                            ai: &mut usize,
                            st: &mut i32,
                            signed: bool|
             -> i128 {
                let arg = args.get(*ai);
                *ai += 1;
                match arg {
                    None => 0,
                    Some(a) => {
                        let (v, e) = parse_int(a, signed);
                        match e {
                            Some(NumErr::Invalid) => {
                                perr(
                                    sh,
                                    buf,
                                    stream,
                                    format!("printf: {}: {}", lossy(a), bad_number(a)),
                                );
                                *st = 1;
                            }
                            Some(NumErr::Range) => {
                                perr(
                                    sh,
                                    buf,
                                    stream,
                                    format!("printf: {}: Numerical result out of range", lossy(a)),
                                );
                                *st = 1;
                            }
                            None => {}
                        }
                        v
                    }
                }
            };
            // A `*` width or precision: an `int`; out of its range, an
            // error, and none.
            let star =
                |sh: &mut Shell, buf: &mut Vec<u8>, ai: &mut usize, st: &mut i32| -> Option<i128> {
                    let mut err = 0;
                    let v = next_num(sh, buf, ai, &mut err, true);
                    if err != 0 {
                        *st = err;
                    }
                    if (i32::MIN as i128..=i32::MAX as i128).contains(&v) {
                        return Some(v);
                    }
                    if err == 0 {
                        let a = args.get(*ai - 1).map_or(Default::default(), |a| lossy(a));
                        perr(
                            sh,
                            buf,
                            stream,
                            format!("printf: {a}: Numerical result out of range"),
                        );
                        *st = 1;
                    }
                    None
                };
            if fmt.get(i) == Some(&b'*') {
                i += 1;
                let w = star(sh, buf, &mut ai, &mut status).unwrap_or(0);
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
                    let p = star(sh, buf, &mut ai, &mut status).unwrap_or(-1);
                    spec.prec = (p >= 0).then_some(p.min(1 << 20) as usize);
                } else {
                    let mut p = 0usize;
                    spec.prec_bare = !fmt.get(i).is_some_and(u8::is_ascii_digit);
                    while let Some(d) = fmt.get(i).filter(|d| d.is_ascii_digit()) {
                        p = (p * 10 + usize::from(d - b'0')).min(1 << 20);
                        i += 1;
                    }
                    spec.prec = Some(p);
                }
            }
            let mut long = false;
            while fmt.get(i).is_some_and(|c| b"hjlLtz".contains(c)) {
                long |= fmt[i] == b'l';
                i += 1;
            }
            let mut time_fmt: Option<&[u8]> = None;
            if fmt.get(i) == Some(&b'(') {
                // Parentheses inside the strftime template can be literal.
                let start = i + 1;
                let mut depth = 1;
                i = start;
                while depth != 0 && i < fmt.len() {
                    match fmt[i] {
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    i += 1;
                }
                if fmt.get(i) != Some(&b'T') {
                    let suffix = fmt.get(i).copied().unwrap_or(0) as char;
                    perr(
                        sh,
                        buf,
                        stream,
                        format!("printf: warning: `{suffix}': invalid time format specification"),
                    );
                    buf.push(b'%');
                    i = spec_start + 1;
                    continue;
                }
                time_fmt = Some(&fmt[start..i - 1]);
            }
            let Some(&conv) = fmt.get(i) else {
                perr(
                    sh,
                    buf,
                    stream,
                    format!(
                        "printf: `{}': missing format character",
                        lossy(&fmt[spec_start..])
                    ),
                );
                status = 1;
                break 'outer;
            };
            i += 1;
            let arg = args.get(ai);
            if matches!(conv, b'S' | b'C')
                || (long && matches!(conv, b's' | b'c') && sh.utf8_locale())
            {
                ai += 1;
                let first = matches!(conv, b'C' | b'c');
                let mut bytes = arg.map_or(&[][..], Vec::as_slice);
                if first && bytes.is_empty() {
                    bytes = b"\0";
                }
                if !sh.utf8_locale() && !(if first { &bytes[..1] } else { bytes }).is_ascii() {
                    perr(
                        sh,
                        buf,
                        stream,
                        "printf: Invalid or incomplete multibyte or wide character",
                    );
                    status = 1;
                    break 'outer;
                }
                buf.extend_from_slice(&wide_text(&spec, bytes, first));
                continue;
            }
            let formatted = match conv {
                b's' => {
                    ai += 1;
                    pad_str(&spec, arg.map_or(&[][..], Vec::as_slice))
                }
                b'b' => {
                    ai += 1;
                    let mut o = Vec::new();
                    let go_on = expand_escapes_warn(
                        arg.map_or(&[][..], Vec::as_slice),
                        EscapeMode::Arg,
                        &mut o,
                        &mut |w| warnings.push(w.to_string()),
                        encoding,
                    );
                    for w in warnings.drain(..) {
                        perr(sh, buf, stream, format!("printf: {w}"));
                    }
                    buf.extend_from_slice(&pad_str(&spec, &o));
                    if !go_on {
                        break 'outer;
                    }
                    continue;
                }
                // `%#q`: in single quotes, as `${v@Q}`.
                b'q' => {
                    ai += 1;
                    let s = arg.map_or(&[][..], Vec::as_slice);
                    let q = if spec.alt {
                        crate::params::quote_q(s)
                    } else {
                        quote(s)
                    };
                    pad_str(&spec, &q)
                }
                b'Q' => {
                    ai += 1;
                    let mut s = arg.map_or(&[][..], Vec::as_slice);
                    // A precision cuts the argument before quoting; bash
                    // applies a bare `.` to the result (nothing is left).
                    if !spec.prec_bare
                        && let Some(p) = spec.prec.take()
                    {
                        s = &s[..p.min(s.len())];
                    }
                    let q = if spec.alt {
                        crate::params::quote_q(s)
                    } else {
                        quote(s)
                    };
                    pad_str(&spec, &q)
                }
                b'n' => {
                    ai += 1;
                    if let Some(name) = arg.filter(|v| !v.is_empty()) {
                        if !crate::parser::is_name(name) {
                            perr(
                                sh,
                                buf,
                                stream,
                                format!("printf: `{}': not a valid identifier", lossy(name)),
                            );
                            status = 1;
                            break 'outer;
                        }
                        let count = flushed.get() + buf.len() - start_bytes;
                        // Bash diagnoses a readonly destination but keeps
                        // formatting and does not change printf's status.
                        let _ = sh.set_var(name, count.to_string());
                    }
                    continue;
                }
                b'c' => {
                    ai += 1;
                    // An empty or missing argument is a NUL byte, as C's.
                    let s = vec![arg.and_then(|a| a.first().copied()).unwrap_or(0)];
                    let spec = Spec { prec: None, ..spec };
                    pad_str(&spec, &s)
                }
                b'd' | b'i' | b'o' | b'u' | b'x' | b'X' => {
                    let v = next_num(sh, buf, &mut ai, &mut status, matches!(conv, b'd' | b'i'));
                    fmt_int(&spec, conv, v)
                }
                b'f' | b'F' | b'e' | b'E' | b'g' | b'G' | b'a' | b'A' => {
                    ai += 1;
                    let v = match arg {
                        None => ext::from_f64(0.0),
                        Some(a) => {
                            let (v, e) = parse_float(a);
                            match e {
                                Some(NumErr::Invalid) => {
                                    perr(
                                        sh,
                                        buf,
                                        stream,
                                        format!("printf: {}: {}", lossy(a), bad_number(a)),
                                    );
                                    status = 1;
                                }
                                Some(NumErr::Range) => {
                                    perr(
                                        sh,
                                        buf,
                                        stream,
                                        format!(
                                            "printf: {}: Numerical result out of range",
                                            lossy(a)
                                        ),
                                    );
                                    status = 1;
                                }
                                None => {}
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
                            let (v, e) = parse_int(a, true);
                            if e.is_some() {
                                perr(
                                    sh,
                                    buf,
                                    stream,
                                    format!("printf: {}: {}", lossy(a), bad_number(a)),
                                );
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
                    perr(
                        sh,
                        buf,
                        stream,
                        format!("printf: `{}': invalid format character", conv as char),
                    );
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
        perr(sh, buf, stream, format!("printf: {w}"));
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
        String::from_utf8(fmt_float(&s, conv, ext::from_f64(v))).unwrap()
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
