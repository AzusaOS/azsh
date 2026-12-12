//! Dates as GNU `date -d` (and `touch -d`) reads them, and GNU `date`'s
//! own conversions: `@SECONDS`, ISO 8601 and US dates, month names,
//! times with `am`/`pm` and zones (`UTC`, `+02:00`, `EST`...), days of
//! the week (`next monday`), relative items (`3 days ago`, `tomorrow`,
//! `last month`, `+1 week`) and `TZ="ZONE"` in front.

use crate::tz;

/// A token of a date string.
#[derive(Clone, Debug, PartialEq)]
enum Tok {
    /// A number: value, digit count, sign (`+`/`-` written), fraction
    /// (nanoseconds) when it had one.
    Num {
        value: i64,
        digits: usize,
        sign: Option<i8>,
        frac: Option<u32>,
    },
    Word(String),
    Colon,
    Comma,
    Slash,
}

fn tokenize(s: &str) -> Option<Vec<Tok>> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c == b'(' {
            // A comment, nested parentheses allowed.
            let mut depth = 0;
            while i < b.len() {
                match b[i] {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            continue;
        }
        let sign = match c {
            b'+' => Some(1),
            b'-' => Some(-1),
            _ => None,
        };
        let mut j = i;
        if sign.is_some() {
            j += 1;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if j >= b.len() || !b[j].is_ascii_digit() {
                // A sign without a number separates (`1-jan-2020`).
                i += 1;
                continue;
            }
        }
        if b[j].is_ascii_digit() {
            let start = j;
            let mut v: i64 = 0;
            while j < b.len() && b[j].is_ascii_digit() {
                v = v.checked_mul(10)?.checked_add(i64::from(b[j] - b'0'))?;
                j += 1;
            }
            let digits = j - start;
            let mut frac = None;
            if j + 1 < b.len() && matches!(b[j], b'.' | b',') && b[j + 1].is_ascii_digit() {
                j += 1;
                let mut ns: u64 = 0;
                let mut n = 0;
                while j < b.len() && b[j].is_ascii_digit() {
                    if n < 9 {
                        ns = ns * 10 + u64::from(b[j] - b'0');
                        n += 1;
                    }
                    j += 1;
                }
                while n < 9 {
                    ns *= 10;
                    n += 1;
                }
                frac = Some(ns as u32);
            }
            out.push(Tok::Num {
                value: v * i64::from(sign.unwrap_or(1)),
                digits,
                sign,
                frac,
            });
            i = j;
            continue;
        }
        if c.is_ascii_alphabetic() {
            let mut w = String::new();
            while i < b.len() && (b[i].is_ascii_alphabetic() || b[i] == b'.') {
                if b[i] != b'.' {
                    w.push(b[i].to_ascii_lowercase() as char);
                }
                i += 1;
            }
            out.push(Tok::Word(w));
            continue;
        }
        out.push(match c {
            b':' => Tok::Colon,
            b',' => Tok::Comma,
            b'/' => Tok::Slash,
            b'.' => {
                i += 1;
                continue;
            }
            _ => return None,
        });
        i += 1;
    }
    Some(out)
}

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];
const DAYS: [&str; 7] = [
    "sunday",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
];

fn month_of(w: &str) -> Option<u32> {
    if w == "sept" {
        return Some(9);
    }
    MONTHS
        .iter()
        .position(|m| *m == w || (w.len() == 3 && m.starts_with(w)))
        .map(|i| i as u32 + 1)
}

fn day_of(w: &str) -> Option<u32> {
    let extra = [("tues", 2), ("wednes", 3), ("thur", 4), ("thurs", 4)];
    if let Some((_, d)) = extra.iter().find(|(n, _)| *n == w) {
        return Some(*d);
    }
    DAYS.iter()
        .position(|d| *d == w || (w.len() == 3 && d.starts_with(w)))
        .map(|i| i as u32)
}

fn ordinal_of(w: &str) -> Option<i64> {
    Some(match w {
        "last" => -1,
        "this" => 0,
        "next" | "first" => 1,
        "third" => 3,
        "fourth" => 4,
        "fifth" => 5,
        "sixth" => 6,
        "seventh" => 7,
        "eighth" => 8,
        "ninth" => 9,
        "tenth" => 10,
        "eleventh" => 11,
        "twelfth" => 12,
        _ => return None,
    })
}

/// Relative units: (years, months, days, seconds) for one.
fn unit_of(w: &str) -> Option<(i64, i64, i64, i64)> {
    let w = w.strip_suffix('s').filter(|s| !s.is_empty()).unwrap_or(w);
    Some(match w {
        "year" => (1, 0, 0, 0),
        "month" => (0, 1, 0, 0),
        "fortnight" => (0, 0, 14, 0),
        "week" => (0, 0, 7, 0),
        "day" => (0, 0, 1, 0),
        "hour" => (0, 0, 0, 3600),
        "minute" | "min" => (0, 0, 0, 60),
        "second" | "sec" => (0, 0, 0, 1),
        _ => return None,
    })
}

/// Zone abbreviations GNU knows, in seconds east of UTC.
fn zone_of(w: &str) -> Option<i64> {
    let h = |x: f64| (x * 3600.0) as i64;
    Some(match w {
        "gmt" | "ut" | "utc" | "z" | "wet" => 0,
        "west" | "bst" | "wat" | "cet" | "met" | "mez" => h(1.0),
        "art" | "brt" | "adt" | "clst" => h(-3.0),
        "brst" => h(-2.0),
        "nst" => h(-3.5),
        "ndt" => h(-2.5),
        "ast" | "clt" | "edt" => h(-4.0),
        "est" | "cdt" => h(-5.0),
        "cst" | "mdt" => h(-6.0),
        "mst" | "pdt" => h(-7.0),
        "pst" | "akdt" => h(-8.0),
        "akst" | "hadt" => h(-9.0),
        "hst" | "hast" => h(-10.0),
        "cest" | "mest" | "mesz" | "eet" | "cat" | "sast" => h(2.0),
        "eest" | "eat" | "msk" => h(3.0),
        "msd" => h(4.0),
        "ist" => h(5.5),
        "sgt" => h(8.0),
        "kst" | "jst" => h(9.0),
        "gst" => h(10.0),
        "nzst" => h(12.0),
        "nzdt" => h(13.0),
        _ => return None,
    })
}

#[derive(Default)]
struct Parts {
    date: Option<(i64, u32, u32)>,
    year_digits: usize,
    year_given: bool,
    time: Option<(i64, i64, i64, u32)>,
    times_seen: u32,
    dates_seen: u32,
    day: Option<(i64, u32)>,
    zone: Option<i64>,
    rel: (i64, i64, i64, i64, i64),
    rels_seen: bool,
}

/// A year as written: two digits are 1969 to 2068.
fn year_of(v: i64, digits: usize) -> i64 {
    if digits == 2 {
        if v < 69 { v + 2000 } else { v + 1900 }
    } else {
        v
    }
}

fn is_num(t: Option<&Tok>) -> bool {
    matches!(t, Some(Tok::Num { .. }))
}

fn unsigned(t: Option<&Tok>) -> Option<(i64, usize)> {
    match t {
        Some(Tok::Num {
            value,
            digits,
            sign: None,
            frac: None,
        }) => Some((*value, *digits)),
        _ => None,
    }
}

fn signed(t: Option<&Tok>) -> Option<(i64, usize)> {
    match t {
        Some(Tok::Num {
            value,
            digits,
            sign: Some(_),
            frac: None,
        }) => Some((*value, *digits)),
        _ => None,
    }
}

/// A numeric zone offset (`+H`, `+HH`, `+HHMM`, with `:MM` after
/// `tokens[k]`). Returns seconds east and the tokens used.
fn zone_offset(tokens: &[Tok], k: usize) -> Option<(i64, usize)> {
    let (v, digits) = signed(tokens.get(k))?;
    let neg = v < 0;
    let a = v.abs();
    if tokens.get(k + 1) == Some(&Tok::Colon)
        && let Some((m, _)) = unsigned(tokens.get(k + 2))
    {
        if a > 24 || m > 59 {
            return None;
        }
        let s = a * 3600 + m * 60;
        return Some((if neg { -s } else { s }, 3));
    }
    let s = match digits {
        1 | 2 => a * 3600,
        3 | 4 => (a / 100) * 3600 + (a % 100) * 60,
        _ => return None,
    };
    if s > 24 * 3600 {
        return None;
    }
    Some((if neg { -s } else { s }, 1))
}

fn apply_meridian(h: i64, w: Option<&Tok>) -> Option<(i64, bool)> {
    match w {
        Some(Tok::Word(m)) if m == "am" || m == "pm" => {
            if !(1..=12).contains(&h) {
                return None;
            }
            let h = h % 12 + if m == "pm" { 12 } else { 0 };
            Some((h, true))
        }
        _ => Some((h, false)),
    }
}

fn parse_items(tokens: &[Tok], p: &mut Parts) -> Option<()> {
    let mut k = 0;
    while k < tokens.len() {
        let t = &tokens[k];
        let next = tokens.get(k + 1);
        match t {
            Tok::Num {
                value,
                digits,
                sign,
                frac,
            } => {
                let (value, digits) = (*value, *digits);
                // A time: H:M[:S[.frac]] [am|pm] [zone].
                if sign.is_none() && frac.is_none() && next == Some(&Tok::Colon) {
                    let (mi, _) = unsigned(tokens.get(k + 2))?;
                    let mut used = 3;
                    let (mut s, mut ns) = (0, 0);
                    if tokens.get(k + 3) == Some(&Tok::Colon) {
                        match tokens.get(k + 4) {
                            Some(Tok::Num {
                                value,
                                sign: None,
                                frac,
                                ..
                            }) => {
                                s = *value;
                                ns = frac.unwrap_or(0);
                                used = 5;
                            }
                            _ => return None,
                        }
                    }
                    let (h, mer) = apply_meridian(value, tokens.get(k + used))?;
                    if mer {
                        used += 1;
                    }
                    if p.time.is_some() {
                        return None;
                    }
                    p.time = Some((h, mi, s, ns));
                    p.times_seen += 1;
                    k += used;
                    if let Some((z, n)) = zone_offset(tokens, k) {
                        if p.zone.is_some() {
                            return None;
                        }
                        p.zone = Some(z);
                        k += n;
                    }
                    continue;
                }
                // `10pm`
                if sign.is_none()
                    && frac.is_none()
                    && matches!(next, Some(Tok::Word(m)) if m == "am" || m == "pm")
                {
                    let (h, _) = apply_meridian(value, next)?;
                    if p.time.is_some() {
                        return None;
                    }
                    p.time = Some((h, 0, 0, 0));
                    p.times_seen += 1;
                    k += 2;
                    if let Some((z, n)) = zone_offset(tokens, k) {
                        p.zone = Some(z);
                        k += n;
                    }
                    continue;
                }
                // ISO 8601: Y-M-D, then maybe `T`.
                if sign.is_none()
                    && let (Some((m, _)), Some((d, _))) = (signed(next), signed(tokens.get(k + 2)))
                    && m < 0
                    && d < 0
                {
                    set_date(p, year_of(value, digits), -m, -d, digits)?;
                    k += 3;
                    if matches!(tokens.get(k), Some(Tok::Word(w)) if w == "t")
                        && is_num(tokens.get(k + 1))
                    {
                        k += 1;
                    }
                    continue;
                }
                // US or Y/M/D.
                if sign.is_none() && next == Some(&Tok::Slash) {
                    let (b, _) = unsigned(tokens.get(k + 2))?;
                    if tokens.get(k + 3) == Some(&Tok::Slash) {
                        let (c, cd) = unsigned(tokens.get(k + 4))?;
                        if digits >= 3 {
                            set_date(p, value, b, c, digits)?;
                        } else {
                            set_date(p, year_of(c, cd), value, b, cd)?;
                        }
                        k += 5;
                    } else {
                        set_date_no_year(p, value, b)?;
                        k += 3;
                    }
                    continue;
                }
                // `1-jan-2020`, `5 Jan`
                if sign.is_none()
                    && let Some(Tok::Word(w)) = next
                    && let Some(m) = month_of(w)
                {
                    if let Some((y, yd)) = signed(tokens.get(k + 2))
                        && y < 0
                    {
                        set_date(p, year_of(-y, yd), i64::from(m), value, yd)?;
                        k += 3;
                    } else {
                        set_date_no_year(p, i64::from(m), value)?;
                        k += 2;
                    }
                    continue;
                }
                // A relative item: N UNIT [ago].
                if frac.is_none()
                    && let Some(Tok::Word(w)) = next
                    && let Some(u) = unit_of(w)
                {
                    let mut n = value;
                    k += 2;
                    if matches!(tokens.get(k), Some(Tok::Word(a)) if a == "ago") {
                        n = -n;
                        k += 1;
                    }
                    add_rel(p, u, n);
                    continue;
                }
                // `N monday`
                if sign.is_none()
                    && let Some(Tok::Word(w)) = next
                    && let Some(d) = day_of(w)
                {
                    p.day = Some((value, d));
                    k += 2;
                    continue;
                }
                if sign.is_some() || frac.is_some() {
                    return None;
                }
                // A number alone: a year, a date or a time.
                if p.dates_seen > 0
                    && !p.year_given
                    && !p.rels_seen
                    && (p.times_seen > 0 || digits > 2)
                {
                    let (_, m, d) = p.date?;
                    p.date = Some((value, m, d));
                    p.year_given = true;
                    p.year_digits = digits;
                } else if digits > 4 {
                    set_date(
                        p,
                        value / 10000,
                        (value / 100) % 100,
                        value % 100,
                        digits - 4,
                    )?;
                } else {
                    if p.time.is_some() {
                        return None;
                    }
                    let (h, mi) = if digits <= 2 {
                        (value, 0)
                    } else {
                        (value / 100, value % 100)
                    };
                    p.time = Some((h, mi, 0, 0));
                    p.times_seen += 1;
                }
                k += 1;
            }
            Tok::Word(w) => {
                let w = w.as_str();
                if let Some(m) = month_of(w) {
                    // `Jan 5[, 2020]`, `jan-1-2020`
                    if let (Some((d, _)), Some((y, yd))) = (signed(next), signed(tokens.get(k + 2)))
                        && d < 0
                        && y < 0
                    {
                        set_date(p, year_of(-y, yd), i64::from(m), -d, yd)?;
                        k += 3;
                        continue;
                    }
                    if let Some((d, _)) = unsigned(next)
                        && tokens.get(k + 2) != Some(&Tok::Colon)
                    {
                        if tokens.get(k + 2) == Some(&Tok::Comma)
                            && let Some((y, yd)) = unsigned(tokens.get(k + 3))
                        {
                            set_date(p, year_of(y, yd), i64::from(m), d, yd)?;
                            k += 4;
                        } else {
                            set_date_no_year(p, i64::from(m), d)?;
                            k += 2;
                        }
                        continue;
                    }
                    return None;
                }
                if let Some(d) = day_of(w) {
                    if p.day.is_some() {
                        return None;
                    }
                    p.day = Some((0, d));
                    k += 1;
                    if tokens.get(k) == Some(&Tok::Comma) {
                        k += 1;
                    }
                    continue;
                }
                if let Some(o) = ordinal_of(w) {
                    match next {
                        Some(Tok::Word(n)) if unit_of(n).is_some() => {
                            add_rel(p, unit_of(n)?, o);
                            k += 2;
                            if matches!(tokens.get(k), Some(Tok::Word(a)) if a == "ago") {
                                return None;
                            }
                        }
                        Some(Tok::Word(n)) if day_of(n).is_some() => {
                            if p.day.is_some() {
                                return None;
                            }
                            p.day = Some((o, day_of(n)?));
                            k += 2;
                        }
                        _ => return None,
                    }
                    continue;
                }
                if let Some(u) = unit_of(w) {
                    let mut n = 1;
                    k += 1;
                    if matches!(tokens.get(k), Some(Tok::Word(a)) if a == "ago") {
                        n = -1;
                        k += 1;
                    }
                    add_rel(p, u, n);
                    continue;
                }
                match w {
                    "tomorrow" => add_rel(p, (0, 0, 1, 0), 1),
                    "yesterday" => add_rel(p, (0, 0, 1, 0), -1),
                    "today" | "now" => add_rel(p, (0, 0, 0, 0), 0),
                    _ => {
                        let z = zone_of(w)?;
                        if p.zone.is_some() {
                            return None;
                        }
                        k += 1;
                        let mut z = z;
                        if matches!(tokens.get(k), Some(Tok::Word(d)) if d == "dst") {
                            z += 3600;
                            k += 1;
                        } else if let Some((off, n)) = zone_offset(tokens, k) {
                            z += off;
                            k += n;
                        }
                        p.zone = Some(z);
                        continue;
                    }
                }
                k += 1;
            }
            Tok::Comma => k += 1,
            Tok::Colon | Tok::Slash => return None,
        }
    }
    Some(())
}

fn add_rel(p: &mut Parts, (y, m, d, s): (i64, i64, i64, i64), n: i64) {
    p.rel.0 += y * n;
    p.rel.1 += m * n;
    p.rel.2 += d * n;
    p.rel.3 += s * n;
    p.rels_seen = true;
}

fn set_date(p: &mut Parts, y: i64, m: i64, d: i64, year_digits: usize) -> Option<()> {
    if p.date.is_some() {
        return None;
    }
    p.date = Some((y, u32::try_from(m).ok()?, u32::try_from(d).ok()?));
    p.year_given = true;
    p.year_digits = year_digits;
    p.dates_seen += 1;
    Some(())
}

fn set_date_no_year(p: &mut Parts, m: i64, d: i64) -> Option<()> {
    if p.date.is_some() {
        return None;
    }
    p.date = Some((i64::MIN, u32::try_from(m).ok()?, u32::try_from(d).ok()?));
    p.dates_seen += 1;
    Some(())
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// The local time `local` (seconds, as if UTC) in `tz` as a time.
pub(super) fn local_to_utc(local: i64, tz: Option<&[u8]>) -> i64 {
    // The offset in effect at that local time (tried twice for changes).
    let off1 = tz::localtime(local, tz).gmtoff;
    let off2 = tz::localtime(local - off1, tz).gmtoff;
    local - off2
}

/// Parses a `date -d` string, relative to `now` (seconds, nanoseconds),
/// in zone `tz`. Returns seconds and nanoseconds since the epoch.
pub(super) fn parse(input: &[u8], tz: Option<&[u8]>, now: (i64, u32)) -> Option<(i64, u32)> {
    let s = std::str::from_utf8(input).ok()?.trim();
    // TZ="ZONE" in front.
    let (s, zone_rule): (&str, Option<Vec<u8>>) = match s.strip_prefix("TZ=\"") {
        Some(rest) => {
            let end = rest.find('"')?;
            (
                rest[end + 1..].trim(),
                Some(rest.as_bytes()[..end].to_vec()),
            )
        }
        None => (s, None),
    };
    let tz = zone_rule.as_deref().or(tz);
    if let Some(n) = s.strip_prefix('@') {
        let toks = tokenize(n)?;
        return match toks.as_slice() {
            [Tok::Num { value, frac, .. }] => {
                let ns = frac.unwrap_or(0);
                if *value < 0 && ns > 0 {
                    Some((value - 1, 1_000_000_000 - ns))
                } else {
                    Some((*value, ns))
                }
            }
            _ => None,
        };
    }
    let tokens = tokenize(s)?;
    let mut p = Parts::default();
    if tokens.is_empty() {
        // An empty date is the start of today.
        p.time = Some((0, 0, 0, 0));
    }
    parse_items(&tokens, &mut p)?;
    if p.times_seen > 1 || p.dates_seen > 1 {
        return None;
    }
    let base = tz::localtime(now.0, tz);
    let (mut y, mut m, mut d) = (base.year, base.mon + 1, base.mday);
    if let Some((py, pm, pd)) = p.date {
        if py != i64::MIN {
            y = py;
        }
        if !(1..=12).contains(&pm) || pd < 1 || pd > days_in_month(y, pm) {
            return None;
        }
        m = pm;
        d = pd;
    }
    let (h, mi, sec, ns) = match p.time {
        Some((h, mi, s, ns)) => {
            if !(0..24).contains(&h) || !(0..60).contains(&mi) || !(0..60).contains(&s) {
                return None;
            }
            (h, mi, s, ns)
        }
        None if p.date.is_some() || p.day.is_some() || (p.zone.is_some() && !p.rels_seen) => {
            (0, 0, 0, 0)
        }
        None => (
            i64::from(base.hour),
            i64::from(base.min),
            i64::from(base.sec),
            now.1,
        ),
    };
    let mut days = tz::days_from_civil(y, m, d);
    if let Some((ord, dn)) = p.day
        && p.date.is_none()
    {
        let wday = (days + 4).rem_euclid(7);
        let dn = i64::from(dn);
        days += (dn - wday + 7) % 7 + 7 * (ord - i64::from(ord > 0 && wday != dn));
    }
    // Years, months and days move the calendar date.
    let (ry, rm, rd, rs, _) = p.rel;
    if ry != 0 || rm != 0 || rd != 0 {
        let (cy, cm, cd) = civil_from_days(days);
        let months = cy * 12 + i64::from(cm) - 1 + ry * 12 + rm;
        let ny = months.div_euclid(12);
        let nm = (months.rem_euclid(12) + 1) as u32;
        days = tz::days_from_civil(ny, nm, 1) + i64::from(cd) - 1 + rd;
    }
    let local = days * 86400 + h * 3600 + mi * 60 + sec;
    let t = match p.zone {
        Some(z) => local - z,
        None => {
            let t = local_to_utc(local, tz);
            // A local time skipped by a change of offset does not exist.
            let back = tz::localtime(t, tz);
            let shown = tz::days_from_civil(back.year, back.mon + 1, back.mday) * 86400
                + i64::from(back.hour) * 3600
                + i64::from(back.min) * 60
                + i64::from(back.sec);
            if shown != local {
                return None;
            }
            t
        }
    };
    Some((t.checked_add(rs)?, ns))
}

/// Year, month and day of a day number (days since 1970-01-01).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Expands GNU `date`'s own conversions in `fmt` before `strftime`: `%N`
/// (nanoseconds, `%3N`...), `%q` (quarter), `%:z`, `%::z`, `%:::z`, the
/// `+` flag, and the `E`/`O` modifiers it does not take. The others are
/// left for [`tz::strftime`].
pub(super) fn date_extensions(fmt: &[u8], tm: &tz::Tm, nanos: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(fmt.len());
    let mut i = 0;
    while i < fmt.len() {
        if fmt[i] != b'%' {
            out.push(fmt[i]);
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        if i >= fmt.len() {
            out.push(b'%');
            break;
        }
        let mut flags = Vec::new();
        while i < fmt.len() && b"-_0^#+".contains(&fmt[i]) {
            flags.push(fmt[i]);
            i += 1;
        }
        let mut width: Option<usize> = None;
        while i < fmt.len() && fmt[i].is_ascii_digit() {
            width = Some(width.unwrap_or(0) * 10 + usize::from(fmt[i] - b'0'));
            i += 1;
        }
        let mut colons = 0;
        while i < fmt.len() && fmt[i] == b':' {
            colons += 1;
            i += 1;
        }
        let modifier = (i < fmt.len() && matches!(fmt[i], b'E' | b'O')).then(|| {
            i += 1;
            fmt[i - 1]
        });
        let Some(&conv) = fmt.get(i) else {
            out.extend_from_slice(&fmt[start..]);
            break;
        };
        i += 1;
        let spec = &fmt[start..i];
        let pad_char = |default: u8| -> Option<u8> {
            match flags.iter().rev().find(|f| b"-_0+".contains(f)) {
                Some(b'-') => None,
                Some(b'_') => Some(b' '),
                Some(b'0' | b'+') => Some(b'0'),
                _ => Some(default),
            }
        };
        let pad = |text: String, w: usize, default: u8| -> Vec<u8> {
            match pad_char(default) {
                None => text.into_bytes(),
                Some(c) => {
                    let mut v = Vec::new();
                    let (sign, digits) = match text.strip_prefix(['-', '+']) {
                        Some(d) if c == b'0' => (&text[..1], d),
                        _ => ("", text.as_str()),
                    };
                    v.extend_from_slice(sign.as_bytes());
                    for _ in (sign.len() + digits.len())..w {
                        v.push(c);
                    }
                    v.extend_from_slice(digits.as_bytes());
                    v
                }
            }
        };
        let bad_modifier = match modifier {
            Some(b'E') => !b"cCxXyY".contains(&conv),
            Some(_) => !b"deHImMSuUVwWy".contains(&conv),
            None => false,
        };
        if bad_modifier || (colons > 0 && conv != b'z') {
            // Shown as written: escaped for strftime.
            out.push(b'%');
            out.extend_from_slice(spec);
            continue;
        }
        match conv {
            b'N' => {
                let digits = format!("{nanos:09}");
                let w = width.unwrap_or(9);
                let mut s = if w <= 9 {
                    digits[..w].to_string()
                } else {
                    format!("{digits}{}", "0".repeat(w - 9))
                };
                if w == 0 {
                    s = digits;
                }
                out.extend_from_slice(s.as_bytes());
            }
            b'q' => {
                let q = (tm.mon / 3 + 1).to_string();
                out.extend_from_slice(&pad(q, width.unwrap_or(1), b'0'));
            }
            b'z' => {
                let o = tm.gmtoff;
                let sign = if o < 0 { '-' } else { '+' };
                let a = o.abs();
                let (h, m, s) = (a / 3600, a / 60 % 60, a % 60);
                let hours_only = flags.contains(&b'-');
                let text = match colons {
                    0 => format!("{sign}{:02}{m:02}", h),
                    1 if hours_only => format!("{sign}{h}:{m:02}"),
                    1 => format!("{sign}{h:02}:{m:02}"),
                    2 => format!("{sign}{h:02}:{m:02}:{s:02}"),
                    _ if s != 0 => format!("{sign}{h:02}:{m:02}:{s:02}"),
                    _ if m != 0 => format!("{sign}{h:02}:{m:02}"),
                    _ => format!("{sign}{h:02}"),
                };
                let plain =
                    colons == 0 && (width.is_some() || flags.iter().any(|f| b"-_0".contains(f)));
                if plain {
                    let body = (h * 100 + m).to_string();
                    let w = width.unwrap_or(5);
                    let s = match pad_char(b'0') {
                        None => format!("{sign}{body}"),
                        Some(b' ') => format!("{:>w$}", format!("{sign}{body}")),
                        Some(_) => format!("{sign}{body:0>pw$}", pw = w.saturating_sub(1)),
                    };
                    out.extend_from_slice(s.as_bytes());
                } else {
                    out.extend_from_slice(text.as_bytes());
                }
            }
            b'F' if flags.is_empty() && width.is_none() => {
                let mut f = super::datetime::date_extensions(b"%+4Y", tm, nanos);
                f.extend_from_slice(b"-%m-%d");
                out.extend_from_slice(&f);
            }
            b'Y' | b'G' | b'C' if flags.contains(&b'+') => {
                let v = match conv {
                    b'Y' => tm.year,
                    b'C' => tm.year.div_euclid(100),
                    _ => {
                        let s = tz::strftime(b"%G", tm);
                        String::from_utf8_lossy(&s).parse().unwrap_or(tm.year)
                    }
                };
                let natural = if conv == b'C' { 2 } else { 4 };
                let w = width.unwrap_or(natural);
                let digits = v.abs().to_string();
                if w > natural || digits.len() > natural {
                    let body = format!("{digits:0>width$}", width = w.saturating_sub(1));
                    out.push(if v < 0 { b'-' } else { b'+' });
                    out.extend_from_slice(body.as_bytes());
                } else {
                    out.extend_from_slice(format!("{v:0>w$}").as_bytes());
                }
            }
            _ => {
                // Left to strftime, `+` read as `0`.
                for &c in spec {
                    out.push(if c == b'+' { b'0' } else { c });
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: (i64, u32) = (1_800_000_000, 0); // 2027-01-15 08:00 UTC, a Friday
    fn p(s: &str) -> Option<i64> {
        parse(s.as_bytes(), Some(b"UTC0"), NOW).map(|t| t.0)
    }

    #[test]
    fn absolute() {
        assert_eq!(p("@1000000000"), Some(1_000_000_000));
        assert_eq!(p("2001-09-09 01:46:40"), Some(1_000_000_000));
        assert_eq!(p("2001-09-09T01:46:40Z"), Some(1_000_000_000));
        assert_eq!(p("2001-09-09 03:46:40 +0200"), Some(1_000_000_000));
        assert_eq!(p("Sep 9 2001 01:46:40"), Some(1_000_000_000));
        assert_eq!(p("9 Sep 2001 1:46:40 am"), Some(1_000_000_000));
        assert_eq!(p("09/09/2001 01:46:40"), Some(1_000_000_000));
        assert_eq!(p("20010909 0146"), Some(1_000_000_000 - 40));
        assert_eq!(p("2020-02-30"), None);
        assert_eq!(p("25:00"), None);
        assert_eq!(p("garbage"), None);
    }

    #[test]
    fn relative() {
        assert_eq!(p("tomorrow"), Some(NOW.0 + 86400));
        assert_eq!(p("2 days ago"), Some(NOW.0 - 2 * 86400));
        assert_eq!(p("1 hour"), Some(NOW.0 + 3600));
        assert_eq!(p("2020-01-31 +1 month"), p("2020-03-02"));
        assert_eq!(p("next friday"), p("2027-01-22"));
        assert_eq!(p("friday"), p("2027-01-15"));
        assert_eq!(p("last monday"), p("2027-01-11"));
        assert_eq!(p("2020-01-15 12:00 +1 day"), p("2020-01-16 11:00"));
    }
}
