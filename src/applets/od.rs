//! `od`, as GNU od: `-A d|o|x|n`, `-t a c d[N] o[N] u[N] x[N] f[N]` (with
//! `z`), the legacy `-b -c -d -i -l -o -s -x`, `-j`, `-N`, `-v`, `-w`.

use super::{err, quote};
use crate::sys;

/// An output type: kind (`a c d o u x f`) and size in bytes.
#[derive(Clone, Copy)]
struct Type {
    kind: u8,
    size: usize,
    /// `z`: the printable characters after the line.
    text: bool,
}

/// The widest text of a value of this type (without the separator).
fn digits(t: Type) -> usize {
    let bits = t.size * 8;
    match t.kind {
        b'a' | b'c' => 3,
        b'x' => t.size * 2,
        b'o' => bits.div_ceil(3),
        b'u' => {
            let max = if bits >= 128 {
                u128::MAX
            } else {
                (1u128 << bits) - 1
            };
            max.to_string().len()
        }
        b'd' => {
            let min = -(1i128 << (bits - 1));
            min.to_string().len()
        }
        _ => {
            if t.size == 4 {
                15
            } else {
                24
            }
        }
    }
}

/// A float as `%g` with the shortest exact digits: `plain` and `sci`
/// are its `{}` and `{:e}` texts.
fn float_text(plain: String, sci: String, finite: bool) -> String {
    if !finite {
        return plain.replace("NaN", "nan");
    }
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if (-4..17).contains(&exp) {
        plain
    } else {
        format!("{mant}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
    }
}

const NAMES: [&str; 33] = [
    "nul", "soh", "stx", "etx", "eot", "enq", "ack", "bel", "bs", "ht", "nl", "vt", "ff", "cr",
    "so", "si", "dle", "dc1", "dc2", "dc3", "dc4", "nak", "syn", "etb", "can", "em", "sub", "esc",
    "fs", "gs", "rs", "us", "sp",
];

/// One value of type `t` from `b` (little-endian, zero-padded).
fn value(t: Type, b: &[u8]) -> String {
    let mut raw = [0u8; 16];
    raw[..b.len()].copy_from_slice(b);
    let u = u128::from_le_bytes(raw);
    let bits = t.size * 8;
    match t.kind {
        b'c' => {
            let c = b[0];
            match c {
                0 => "\\0".into(),
                7 => "\\a".into(),
                8 => "\\b".into(),
                9 => "\\t".into(),
                10 => "\\n".into(),
                11 => "\\v".into(),
                12 => "\\f".into(),
                13 => "\\r".into(),
                0x20..=0x7e => (c as char).to_string(),
                _ => format!("{c:03o}"),
            }
        }
        b'a' => {
            let c = b[0] & 0x7f;
            match c {
                0..=0x20 => NAMES[usize::from(c)].to_string(),
                0x7f => "del".into(),
                _ => (c as char).to_string(),
            }
        }
        b'x' => format!("{u:0w$x}", w = t.size * 2),
        b'o' => format!("{u:0w$o}", w = bits.div_ceil(3)),
        b'u' => u.to_string(),
        b'd' => {
            let shift = 128 - bits;
            (((u << shift) as i128) >> shift).to_string()
        }
        _ => {
            if t.size == 4 {
                let f = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                float_text(format!("{f}"), format!("{f:e}"), f.is_finite())
            } else {
                let mut a = [0u8; 8];
                a[..b.len().min(8)].copy_from_slice(&b[..b.len().min(8)]);
                let f = f64::from_le_bytes(a);
                float_text(format!("{f}"), format!("{f:e}"), f.is_finite())
            }
        }
    }
}

/// A `-t` type string: one or more types (`x1z`, `d2`, `ca`).
fn parse_types(s: &[u8], out: &mut Vec<Type>) -> Result<(), String> {
    let mut i = 0;
    while i < s.len() {
        let kind = s[i];
        i += 1;
        let default = match kind {
            b'a' | b'c' => 1,
            b'd' | b'o' | b'u' | b'x' => 4,
            b'f' => 8,
            c => {
                return Err(format!(
                    "invalid character '{}' in type string {}",
                    c as char,
                    quote(s)
                ));
            }
        };
        let mut size = default;
        if kind != b'a' && kind != b'c' && i < s.len() {
            let start = i;
            while i < s.len() && s[i].is_ascii_digit() {
                i += 1;
            }
            if i > start {
                size = std::str::from_utf8(&s[start..i])
                    .ok()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
            } else if i < s.len() {
                let named = match (kind, s[i]) {
                    (b'f', b'F') => Some(4),
                    (b'f', b'D') | (b'f', b'L') => Some(8),
                    (_, b'C') => Some(1),
                    (_, b'S') => Some(2),
                    (_, b'I') => Some(4),
                    (_, b'L') => Some(8),
                    _ => None,
                };
                if let Some(n) = named {
                    size = n;
                    i += 1;
                }
            }
        }
        let ok = match kind {
            b'f' => matches!(size, 4 | 8),
            b'a' | b'c' => true,
            _ => matches!(size, 1 | 2 | 4 | 8),
        };
        if !ok {
            return Err(format!(
                "invalid type string {};\nthis system doesn't provide a {}-byte integral type",
                quote(s),
                size
            ));
        }
        let text = s.get(i) == Some(&b'z');
        if text {
            i += 1;
        }
        out.push(Type { kind, size, text });
    }
    Ok(())
}

/// `od [-A RADIX] [-t TYPE]... [-bcdiloxsv] [-j SKIP] [-N COUNT] [-w[N]] [FILE]...`
pub fn od(argv: &[Vec<u8>]) -> i32 {
    use super::HasArg::{No, Optional, Yes};
    const LONG: &[super::LongOpt] = &[
        ("address-radix", b'A', Yes),
        ("skip-bytes", b'j', Yes),
        ("read-bytes", b'N', Yes),
        ("format", b't', Yes),
        ("output-duplicates", b'v', No),
        ("width", b'w', Optional),
        ("help", 0x80, No),
        ("version", 0x81, No),
    ];
    let Some((opts, ops)) = super::getopt("od", argv, "A:j:N:t:vw::abcdfhilosx", LONG, false)
    else {
        return 1;
    };
    let mut radix = b'o';
    let mut types: Vec<Type> = Vec::new();
    let mut skip: u64 = 0;
    let mut count: Option<u64> = None;
    let mut dups = false;
    let mut width = 16usize;
    let num = |v: &[u8]| -> Option<u64> {
        let (v, base) = if let Some(h) = v.strip_prefix(b"0x").or_else(|| v.strip_prefix(b"0X")) {
            (h, 16)
        } else if v.len() > 1 && v[0] == b'0' {
            (&v[1..], 8)
        } else {
            (v, 10)
        };
        let digits = v
            .iter()
            .take_while(|c| (**c as char).is_digit(base))
            .count();
        let n = u64::from_str_radix(std::str::from_utf8(&v[..digits]).ok()?, base).ok()?;
        let mult: u64 = match &v[digits..] {
            b"" => 1,
            b"b" => 512,
            b"k" | b"K" | b"KiB" => 1024,
            b"kB" | b"KB" => 1000,
            b"m" | b"M" | b"MiB" => 1 << 20,
            b"MB" => 1_000_000,
            b"G" | b"GiB" => 1 << 30,
            _ => return None,
        };
        n.checked_mul(mult)
    };
    for (c, v) in &opts {
        let v = v.clone().unwrap_or_default();
        let r = match c {
            b'A' => {
                if v.len() != 1 || !b"doxn".contains(&v[0]) {
                    err(
                        "od",
                        format!(
                            "invalid output address radix '{}'; it must be one character from [doxn]",
                            String::from_utf8_lossy(&v)
                        ),
                    );
                    return 1;
                }
                radix = v[0];
                Ok(())
            }
            b't' => parse_types(&v, &mut types),
            b'j' => match num(&v) {
                Some(n) => {
                    skip = n;
                    Ok(())
                }
                None => Err(format!("invalid skip-bytes argument {}", quote(&v))),
            },
            b'N' => match num(&v) {
                Some(n) => {
                    count = Some(n);
                    Ok(())
                }
                None => Err(format!("invalid read-bytes argument {}", quote(&v))),
            },
            b'v' => {
                dups = true;
                Ok(())
            }
            b'w' => {
                if v.is_empty() {
                    width = 32;
                    Ok(())
                } else {
                    match super::number::<usize>(&v).filter(|&n| n > 0) {
                        Some(n) => {
                            width = n;
                            Ok(())
                        }
                        None => Err(format!("invalid -w argument {}", quote(&v))),
                    }
                }
            }
            b'a' => parse_types(b"a", &mut types),
            b'b' => parse_types(b"o1", &mut types),
            b'c' => parse_types(b"c", &mut types),
            b'd' => parse_types(b"u2", &mut types),
            b'f' => parse_types(b"f4", &mut types),
            b'h' | b'x' => parse_types(b"x2", &mut types),
            b'i' => parse_types(b"d4", &mut types),
            b'l' => parse_types(b"d8", &mut types),
            b'o' => parse_types(b"o2", &mut types),
            b's' => parse_types(b"d2", &mut types),
            0x80 => return super::help("od", "[OPTION]... [FILE]..."),
            0x81 => return super::version("od"),
            _ => Ok(()),
        };
        if let Err(e) = r {
            err("od", e);
            return 1;
        }
    }
    if types.is_empty() {
        types.push(Type {
            kind: b'o',
            size: 2,
            text: false,
        });
    }
    // The input: the files one after the other.
    let mut data = Vec::new();
    let mut status = 0;
    let files = if ops.is_empty() {
        vec![b"-".to_vec()]
    } else {
        ops
    };
    for f in &files {
        match super::read_input("od", f) {
            Some(d) => data.extend_from_slice(&d),
            None => status = 1,
        }
    }
    let start = usize::try_from(skip).unwrap_or(usize::MAX);
    if start > data.len() {
        err("od", "cannot skip past end of combined input");
        return 1;
    }
    let mut data = &data[start..];
    if let Some(n) = count {
        data = &data[..usize::try_from(n).unwrap_or(usize::MAX).min(data.len())];
    }
    // Fields of all the types line up: each is as wide as the widest
    // type needs for as many bytes.
    let field_of = |t: &Type| {
        types
            .iter()
            .map(|u| ((digits(*u) + 1) * t.size).div_ceil(u.size))
            .max()
            .unwrap_or(4)
    };
    let addr = |n: u64| -> String {
        match radix {
            b'd' => format!("{n:07}"),
            b'x' => format!("{n:06x}"),
            b'n' => String::new(),
            _ => format!("{n:07o}"),
        }
    };
    let addr_width = addr(0).len();
    let mut out = String::new();
    let mut prev: Option<&[u8]> = None;
    let mut starred = false;
    let mut off = 0usize;
    while off < data.len() {
        let line = &data[off..(off + width).min(data.len())];
        if !dups && prev == Some(line) && line.len() == width {
            if !starred {
                out.push_str("*\n");
                starred = true;
            }
            off += width;
            continue;
        }
        starred = false;
        prev = Some(line);
        for (k, t) in types.iter().enumerate() {
            if k == 0 {
                out.push_str(&addr(skip + off as u64));
            } else {
                out.push_str(&" ".repeat(addr_width));
            }
            let field = field_of(t);
            let mut used = 0;
            for chunk in line.chunks(t.size) {
                let v = value(*t, chunk);
                out.push_str(&format!("{v:>field$}"));
                used += field;
            }
            if t.text {
                let full = width.div_ceil(t.size) * field;
                out.push_str(&" ".repeat(full - used + 2));
                out.push('>');
                for &b in line {
                    out.push(if (0x20..0x7f).contains(&b) {
                        b as char
                    } else {
                        '.'
                    });
                }
                out.push('<');
            }
            out.push('\n');
        }
        off += width;
        if out.len() > 1 << 16 {
            if sys::write_all(1, out.as_bytes()).is_err() {
                return 1;
            }
            out.clear();
        }
    }
    if radix != b'n' {
        out.push_str(&addr(skip + data.len() as u64));
        out.push('\n');
    }
    if sys::write_all(1, out.as_bytes()).is_err() {
        return 1;
    }
    status
}
