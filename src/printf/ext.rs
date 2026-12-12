//! `long double` as bash's `printf` uses it on x86: the x87 80-bit
//! extended format (64-bit mantissa, exponents down to 2^-16445 and up
//! to 2^16383), parsed as `strtold` does (correctly rounded) and printed
//! exactly, as glibc's `printf` does.
//!
//! Both directions go through a small arbitrary-precision integer: every
//! finite value is `m * 2^e`, whose decimal expansion is exact
//! (`m * 5^-e` digits for a negative `e`).

/// An unsigned big integer: 32-bit limbs, least significant first.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Big(Vec<u32>);

impl Big {
    fn from_u64(v: u64) -> Big {
        let mut b = Big(vec![v as u32, (v >> 32) as u32]);
        b.trim();
        b
    }

    fn trim(&mut self) {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
    }

    fn is_zero(&self) -> bool {
        self.0.is_empty()
    }

    fn bits(&self) -> i64 {
        match self.0.last() {
            None => 0,
            Some(&top) => (self.0.len() as i64 - 1) * 32 + i64::from(32 - top.leading_zeros()),
        }
    }

    fn mul_small(&mut self, m: u32) {
        let mut carry = 0u64;
        for x in &mut self.0 {
            let v = u64::from(*x) * u64::from(m) + carry;
            *x = v as u32;
            carry = v >> 32;
        }
        if carry > 0 {
            self.0.push(carry as u32);
        }
    }

    fn add_small(&mut self, a: u32) {
        let mut carry = u64::from(a);
        for x in &mut self.0 {
            if carry == 0 {
                return;
            }
            let v = u64::from(*x) + carry;
            *x = v as u32;
            carry = v >> 32;
        }
        if carry > 0 {
            self.0.push(carry as u32);
        }
    }

    fn mul_pow(&mut self, base: u32, mut k: u64) {
        // Chunks that fit in 32 bits.
        let (chunk, n) = match base {
            5 => (1_220_703_125u32, 13),
            10 => (1_000_000_000u32, 9),
            _ => (base, 1),
        };
        while k >= n {
            self.mul_small(chunk);
            k -= n;
        }
        for _ in 0..k {
            self.mul_small(base);
        }
    }

    fn shl(&self, n: i64) -> Big {
        if self.is_zero() || n == 0 {
            return self.clone();
        }
        let (w, b) = ((n / 32) as usize, (n % 32) as u32);
        let mut v = vec![0u32; w];
        let mut carry = 0u32;
        for &x in &self.0 {
            if b == 0 {
                v.push(x);
            } else {
                v.push(x << b | carry);
                carry = x >> (32 - b);
            }
        }
        if carry > 0 {
            v.push(carry);
        }
        let mut r = Big(v);
        r.trim();
        r
    }

    fn cmp(&self, o: &Big) -> std::cmp::Ordering {
        self.0
            .len()
            .cmp(&o.0.len())
            .then_with(|| self.0.iter().rev().cmp(o.0.iter().rev()))
    }

    /// `self -= o` (`o` not greater).
    fn sub(&mut self, o: &Big) {
        let mut borrow = 0i64;
        for (i, x) in self.0.iter_mut().enumerate() {
            let v = i64::from(*x) - i64::from(o.0.get(i).copied().unwrap_or(0)) - borrow;
            borrow = i64::from(v < 0);
            *x = v.rem_euclid(1 << 32) as u32;
        }
        self.trim();
    }

    /// Decimal digits (`"0"` for zero).
    fn to_decimal(&self) -> String {
        if self.is_zero() {
            return "0".into();
        }
        let mut v = self.0.clone();
        let mut chunks = Vec::new();
        while !v.is_empty() {
            let mut rem = 0u64;
            for x in v.iter_mut().rev() {
                let cur = (rem << 32) | u64::from(*x);
                *x = (cur / 1_000_000_000) as u32;
                rem = cur % 1_000_000_000;
            }
            while v.last() == Some(&0) {
                v.pop();
            }
            chunks.push(rem as u32);
        }
        let mut s = chunks.last().map(u32::to_string).unwrap_or_default();
        for c in chunks.iter().rev().skip(1) {
            s.push_str(&format!("{c:09}"));
        }
        s
    }
}

/// A `long double`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ld {
    /// `m * 2^e`: the 64-bit mantissa (top bit set unless subnormal or
    /// zero) and the exponent of its lowest bit.
    Finite {
        neg: bool,
        m: u64,
        e: i32,
    },
    Inf(bool),
    Nan(bool),
}

/// The exponent of the lowest mantissa bit of the smallest subnormal.
const MIN_LOW: i64 = -16445;
/// The largest exponent of a leading bit.
const MAX_LEAD: i64 = 16383;

impl Ld {
    pub fn is_neg(self) -> bool {
        match self {
            Ld::Finite { neg, .. } | Ld::Inf(neg) | Ld::Nan(neg) => neg,
        }
    }

    /// Rounds `num / den` (positive) to the nearest `long double`, ties
    /// to even. Returns it, and whether it overflowed or underflowed (a
    /// tiny inexact result, as `strtold` sets `ERANGE`).
    fn from_ratio(neg: bool, num: &Big, den: &Big) -> (Ld, bool) {
        if num.is_zero() {
            return (Ld::Finite { neg, m: 0, e: 0 }, false);
        }
        // q = floor(num / den * 2^-l) has 66 or 67 bits.
        let l = num.bits() - den.bits() - 66;
        let (mut r, d) = if l <= 0 {
            (num.shl(-l), den.clone())
        } else {
            (num.clone(), den.shl(l))
        };
        let mut q: u128 = 0;
        for i in (0..=68).rev() {
            let t = d.shl(i);
            if t.cmp(&r) != std::cmp::Ordering::Greater {
                r.sub(&t);
                q |= 1 << i;
            }
        }
        let exact_rest = r.is_zero();
        let lead = l + (128 - i64::from(q.leading_zeros())) - 1;
        if lead > MAX_LEAD {
            return (Ld::Inf(neg), true);
        }
        let low = (lead - 63).max(MIN_LOW);
        let drop = low - l;
        let (mut kept, guard, sticky) = if drop >= 128 {
            (0u128, false, q != 0 || !exact_rest)
        } else {
            let kept = q >> drop;
            let guard = drop >= 1 && q >> (drop - 1) & 1 == 1;
            let mask = if drop >= 2 {
                (1u128 << (drop - 1)) - 1
            } else {
                0
            };
            (kept, guard, q & mask != 0 || !exact_rest)
        };
        let inexact = guard || sticky;
        if guard && (sticky || kept & 1 == 1) {
            kept += 1;
        }
        let mut low = low;
        if kept >> 64 != 0 {
            kept >>= 1;
            low += 1;
            if low + 63 > MAX_LEAD {
                return (Ld::Inf(neg), true);
            }
        }
        let tiny = kept >> 63 == 0;
        let ld = Ld::Finite {
            neg,
            m: kept as u64,
            e: if kept == 0 { 0 } else { low as i32 },
        };
        (ld, tiny && inexact)
    }

    /// The exact decimal expansion of a finite value: its digits (no
    /// leading zeros; `"0"` for zero) and where the decimal point goes
    /// (digits before it; may be negative or beyond the digits).
    fn decimal(m: u64, e: i32) -> (Vec<u8>, i64) {
        if m == 0 {
            return (b"0".to_vec(), 1);
        }
        let mut b = Big::from_u64(m);
        if e >= 0 {
            let s = b.shl(i64::from(e)).to_decimal().into_bytes();
            let n = s.len() as i64;
            (s, n)
        } else {
            let k = i64::from(-e);
            b.mul_pow(5, k as u64);
            let s = b.to_decimal().into_bytes();
            let n = s.len() as i64;
            (s, n - k)
        }
    }
}

/// Parses `s` as `strtold` does (decimal, hexadecimal, `inf`, `nan`;
/// a sign first). Returns the value, how many bytes were used (0: none),
/// and whether the result was out of range.
pub fn parse(s: &[u8]) -> (Ld, usize, bool) {
    let mut i = 0;
    let neg = match s.first() {
        Some(b'-') => {
            i = 1;
            true
        }
        Some(b'+') => {
            i = 1;
            false
        }
        _ => false,
    };
    let rest = &s[i..];
    let lower: Vec<u8> = rest.iter().take(8).map(u8::to_ascii_lowercase).collect();
    if lower.starts_with(b"infinity") {
        return (Ld::Inf(neg), i + 8, false);
    }
    if lower.starts_with(b"inf") {
        return (Ld::Inf(neg), i + 3, false);
    }
    if lower.starts_with(b"nan") {
        return (Ld::Nan(neg), i + 3, false);
    }
    let hex = lower.starts_with(b"0x")
        && rest.get(2).is_some_and(|c| {
            c.is_ascii_hexdigit() || (*c == b'.' && rest.get(3).is_some_and(u8::is_ascii_hexdigit))
        });
    let radix: u32 = if hex { 16 } else { 10 };
    let mut j = if hex { 2 } else { 0 };
    let mut mant = Big(Vec::new());
    let mut digits = 0usize;
    let mut frac_digits: i64 = 0;
    let mut dot = false;
    // Digits beyond what can matter only need to be known non-zero.
    let mut sticky = false;
    while j < rest.len() {
        let c = rest[j];
        if c == b'.' && !dot {
            dot = true;
            j += 1;
            continue;
        }
        let Some(d) = (c as char).to_digit(radix) else {
            break;
        };
        let limit = if hex { 40 } else { 1000 };
        if digits < limit {
            if !(mant.is_zero() && d == 0) {
                digits += 1;
            }
            mant.mul_small(radix);
            mant.add_small(d);
            if dot {
                frac_digits += 1;
            }
        } else {
            sticky |= d != 0;
            if !dot {
                frac_digits -= 1;
            }
        }
        j += 1;
    }
    let mant_digits = j - if hex { 2 } else { 0 } - usize::from(dot);
    if mant_digits == 0 {
        if hex {
            // `0x` alone is the number 0 followed by `x`.
            return (Ld::Finite { neg, m: 0, e: 0 }, i + 1, false);
        }
        return (Ld::Finite { neg, m: 0, e: 0 }, 0, false);
    }
    if sticky {
        // Stands for the dropped digits: below the last kept one.
        mant.mul_small(radix);
        mant.add_small(1);
        frac_digits += 1;
    }
    let exp_char = if hex { b'p' } else { b'e' };
    let mut exp: i64 = 0;
    if j < rest.len() && rest[j].to_ascii_lowercase() == exp_char {
        let mut k = j + 1;
        let eneg = match rest.get(k) {
            Some(b'-') => {
                k += 1;
                true
            }
            Some(b'+') => {
                k += 1;
                false
            }
            _ => false,
        };
        let st = k;
        let mut v: i64 = 0;
        while k < rest.len() && rest[k].is_ascii_digit() {
            v = (v * 10 + i64::from(rest[k] - b'0')).min(1 << 40);
            k += 1;
        }
        if k > st {
            exp = if eneg { -v } else { v };
            j = k;
        }
    }
    let used = i + j;
    if mant.is_zero() {
        return (Ld::Finite { neg, m: 0, e: 0 }, used, false);
    }
    let one = Big::from_u64(1);
    if hex {
        let e2 = exp - 4 * frac_digits;
        let (num, den) = if e2 >= 0 {
            if e2 > 20000 {
                return (Ld::Inf(neg), used, true);
            }
            (mant.shl(e2), one)
        } else {
            if -e2 > 20000 {
                return (Ld::Finite { neg, m: 0, e: 0 }, used, true);
            }
            (mant, one.shl(-e2))
        };
        let (v, r) = Ld::from_ratio(neg, &num, &den);
        return (v, used, r);
    }
    let e10 = exp - frac_digits;
    let mag = e10 + mant.to_decimal().len() as i64;
    if mag > 4934 {
        return (Ld::Inf(neg), used, true);
    }
    if mag < -4952 {
        return (Ld::Finite { neg, m: 0, e: 0 }, used, true);
    }
    let (num, den) = if e10 >= 0 {
        let mut n = mant;
        n.mul_pow(10, e10 as u64);
        (n, one)
    } else {
        let mut d = one;
        d.mul_pow(10, (-e10) as u64);
        (mant, d)
    };
    let (v, r) = Ld::from_ratio(neg, &num, &den);
    (v, used, r)
}

/// The exact `long double` of a finite `f64`.
pub fn from_f64(v: f64) -> Ld {
    let neg = v.is_sign_negative();
    if v.is_nan() {
        return Ld::Nan(neg);
    }
    if v.is_infinite() {
        return Ld::Inf(neg);
    }
    let bits = v.to_bits();
    let be = ((bits >> 52) & 0x7ff) as i32;
    let f = bits & ((1 << 52) - 1);
    let (m, e) = match (be, f) {
        (0, 0) => return Ld::Finite { neg, m: 0, e: 0 },
        (0, f) => (f, -1074),
        (be, f) => ((1 << 52) | f, be - 1075),
    };
    let shift = m.leading_zeros() as i32;
    Ld::Finite {
        neg,
        m: m << shift,
        e: e - shift,
    }
}

/// The exact `long double` of an integer (rounded past 64 bits).
pub fn from_int(v: i128) -> Ld {
    let neg = v < 0;
    let a = v.unsigned_abs();
    let mut b = Big(vec![
        a as u32,
        (a >> 32) as u32,
        (a >> 64) as u32,
        (a >> 96) as u32,
    ]);
    b.trim();
    Ld::from_ratio(neg, &b, &Big::from_u64(1)).0
}

/// Rounds the digit string to its first `n` digits, half to even on the
/// exact rest. Returns the digits and whether rounding carried out (the
/// result is then `1` followed by zeros, one digit longer).
fn round_digits(d: &[u8], n: i64) -> (Vec<u8>, bool) {
    if n < 0 {
        return (Vec::new(), false);
    }
    let n = n as usize;
    if n >= d.len() {
        let mut v = d.to_vec();
        v.resize(n, b'0');
        return (v, false);
    }
    let mut kept = d[..n].to_vec();
    let rest = &d[n..];
    let up = match rest[0] {
        b'6'..=b'9' => true,
        b'5' => {
            rest[1..].iter().any(|&c| c != b'0')
                || kept.last().is_some_and(|&c| (c - b'0') % 2 == 1)
        }
        _ => false,
    };
    if !up {
        return (kept, false);
    }
    for k in (0..kept.len()).rev() {
        if kept[k] == b'9' {
            kept[k] = b'0';
        } else {
            kept[k] += 1;
            return (kept, false);
        }
    }
    kept.insert(0, b'1');
    (kept, true)
}

/// `%f` digits of `m * 2^e` with `prec` decimals.
pub fn fixed(m: u64, e: i32, prec: usize) -> String {
    let (d, point) = Ld::decimal(m, e);
    // Round at `point + prec` digits from the start; pad the front so
    // the point falls inside.
    let (d, point) = if point <= 0 {
        let mut z = vec![b'0'; (1 - point) as usize];
        z.extend_from_slice(&d);
        (z, 1)
    } else {
        (d, point)
    };
    let (mut kept, carry) = round_digits(&d, point + prec as i64);
    let point = if carry { point + 1 } else { point } as usize;
    // Leading zeros of the integer part (from the padding) go.
    let mut int: Vec<u8> = kept.drain(..point).collect();
    while int.len() > 1 && int[0] == b'0' {
        int.remove(0);
    }
    let mut s = String::from_utf8(int).unwrap_or_default();
    if prec > 0 {
        s.push('.');
        s.push_str(std::str::from_utf8(&kept).unwrap_or(""));
    }
    s
}

/// `%e` parts of `m * 2^e`: `d.ddd` with `prec` decimals, and the
/// decimal exponent.
pub fn scientific(m: u64, e: i32, prec: usize) -> (String, i64) {
    if m == 0 {
        let mut s = String::from("0");
        if prec > 0 {
            s.push('.');
            s.push_str(&"0".repeat(prec));
        }
        return (s, 0);
    }
    let (d, point) = Ld::decimal(m, e);
    let (kept, carry) = round_digits(&d, prec as i64 + 1);
    let x = point - 1 + i64::from(carry);
    let kept = if carry { &kept[..prec + 1] } else { &kept[..] };
    let mut s = String::from(kept[0] as char);
    if prec > 0 {
        s.push('.');
        s.push_str(std::str::from_utf8(&kept[1..]).unwrap_or(""));
    }
    (s, x)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn val(s: &str) -> (u64, i32) {
        match parse(s.as_bytes()).0 {
            Ld::Finite { m, e, .. } => (m, e),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn parsing() {
        assert_eq!(val("1"), (1 << 63, -63));
        assert_eq!(val("0.5"), (1 << 63, -64));
        // 0.1 rounded to 64 bits: 0xcccccccccccccccd * 2^-67.
        assert_eq!(val("0.1"), (0xcccc_cccc_cccc_cccd, -67));
        assert_eq!(val("0x1p-16445"), (1, -16445));
        assert!(matches!(parse(b"1e5000").0, Ld::Inf(false)));
        assert!(parse(b"1e5000").2);
        assert!(parse(b"1e-4950").2);
        assert!(!parse(b"0x1p-16445").2);
        assert_eq!(parse(b"12abc").1, 2);
        assert_eq!(parse(b"-inf").0, Ld::Inf(true));
    }

    #[test]
    fn formatting() {
        let (m, e) = val("0.1");
        assert_eq!(fixed(m, e, 20), "0.10000000000000000000");
        let (m, e) = val("2.5");
        assert_eq!(fixed(m, e, 0), "2");
        let (m, e) = val("9.9995");
        assert_eq!(scientific(m, e, 3), ("1.000".to_string(), 1));
        let (m, e) = val("1e400");
        assert_eq!(scientific(m, e, 6), ("1.000000".to_string(), 400));
        assert_eq!(fixed(0, 0, 2), "0.00");
        let (m, e) = val("0.000123");
        assert_eq!(fixed(m, e, 3), "0.000");
        assert_eq!(fixed(m, e, 4), "0.0001");
    }
}
