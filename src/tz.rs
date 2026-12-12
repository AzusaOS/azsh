//! Local time without libc: a reader of TZif files (`/etc/localtime`,
//! `/usr/share/zoneinfo/...`) and of POSIX `TZ` strings, and `strftime`.
//!
//! [`localtime`] converts seconds since the epoch to broken-down local
//! time for a `TZ` value (the process's or the shell's), as the C library
//! would; [`strftime`] formats it, in the C locale.

/// Broken-down time, as C's `struct tm`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tm {
    /// The year (e.g. 2024).
    pub year: i64,
    /// Month, 0 to 11.
    pub mon: u32,
    /// Day of the month, 1 to 31.
    pub mday: u32,
    /// Hours, 0 to 23.
    pub hour: u32,
    /// Minutes.
    pub min: u32,
    /// Seconds.
    pub sec: u32,
    /// Day of the week, 0 (Sunday) to 6.
    pub wday: u32,
    /// Day of the year, 0 to 365.
    pub yday: u32,
    /// Daylight saving time in effect.
    pub isdst: bool,
    /// Seconds east of UTC.
    pub gmtoff: i64,
    /// The zone abbreviation (`UTC`, `CEST`...).
    pub zone: String,
    /// Seconds since the epoch this was made from.
    pub epoch: i64,
}

/// Days since 1970-01-01 of a civil date (proleptic Gregorian).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of a day since the epoch: (year, month 1-12, day).
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

/// Broken-down time of `t + off` seconds, labelled with the zone.
pub fn breakdown(t: i64, off: i64, isdst: bool, zone: &str) -> Tm {
    let lt = t + off;
    let days = lt.div_euclid(86_400);
    let secs = lt.rem_euclid(86_400);
    let (year, mon, mday) = civil_from_days(days);
    let yday = (days - days_from_civil(year, 1, 1)) as u32;
    Tm {
        year,
        mon: mon - 1,
        mday,
        hour: (secs / 3600) as u32,
        min: (secs / 60 % 60) as u32,
        sec: (secs % 60) as u32,
        wday: (days + 4).rem_euclid(7) as u32,
        yday,
        isdst,
        gmtoff: off,
        zone: zone.to_string(),
        epoch: t,
    }
}

// ---- POSIX TZ strings ----------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
enum Rule {
    /// `Jn`: day 1..365, February 29 never counted.
    Julian1(u32),
    /// `n`: day 0..365, February 29 counted.
    Julian0(u32),
    /// `Mm.w.d`
    Month(u32, u32, u32),
}

/// A POSIX `TZ` value such as `CET-1CEST,M3.5.0,M10.5.0/3`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PosixTz {
    std: String,
    std_off: i64,
    dst: Option<(String, i64, Rule, i64, Rule, i64)>,
}

struct Cursor<'a> {
    s: &'a [u8],
    i: usize,
}

impl Cursor<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn name(&mut self) -> Option<String> {
        if self.peek() == Some(b'<') {
            let start = self.i + 1;
            let end = start + self.s[start..].iter().position(|&b| b == b'>')?;
            self.i = end + 1;
            return String::from_utf8(self.s[start..end].to_vec()).ok();
        }
        let start = self.i;
        while self.peek().is_some_and(|b| b.is_ascii_alphabetic()) {
            self.i += 1;
        }
        (self.i - start >= 3).then(|| String::from_utf8_lossy(&self.s[start..self.i]).into())
    }

    fn num(&mut self) -> Option<i64> {
        let start = self.i;
        while self.peek().is_some_and(|b| b.is_ascii_digit()) {
            self.i += 1;
        }
        std::str::from_utf8(&self.s[start..self.i])
            .ok()?
            .parse()
            .ok()
    }

    /// `[+-]hh[:mm[:ss]]`, in seconds.
    fn time(&mut self) -> Option<i64> {
        let sign = match self.peek() {
            Some(b'-') => {
                self.i += 1;
                -1
            }
            Some(b'+') => {
                self.i += 1;
                1
            }
            _ => 1,
        };
        let mut t = self.num()? * 3600;
        for mul in [60, 1] {
            if self.peek() != Some(b':') {
                break;
            }
            self.i += 1;
            t += self.num()? * mul;
        }
        Some(sign * t)
    }

    fn rule(&mut self) -> Option<(Rule, i64)> {
        let r = match self.peek()? {
            b'J' => {
                self.i += 1;
                Rule::Julian1(self.num()? as u32)
            }
            b'M' => {
                self.i += 1;
                let m = self.num()? as u32;
                if self.peek() != Some(b'.') {
                    return None;
                }
                self.i += 1;
                let w = self.num()? as u32;
                if self.peek() != Some(b'.') {
                    return None;
                }
                self.i += 1;
                let d = self.num()? as u32;
                Rule::Month(m, w, d)
            }
            _ => Rule::Julian0(self.num()? as u32),
        };
        let t = if self.peek() == Some(b'/') {
            self.i += 1;
            self.time()?
        } else {
            7200
        };
        Some((r, t))
    }
}

impl PosixTz {
    /// Parses a POSIX `TZ` string.
    pub fn parse(s: &[u8]) -> Option<PosixTz> {
        let mut c = Cursor { s, i: 0 };
        let std = c.name()?;
        // POSIX offsets are west of UTC: negate.
        let std_off = -c.time()?;
        if c.peek().is_none() {
            return Some(PosixTz {
                std,
                std_off,
                dst: None,
            });
        }
        let dst = c.name()?;
        let dst_off = match c.peek() {
            Some(b',') | None => std_off + 3600,
            _ => -c.time()?,
        };
        let (start, start_t, end, end_t) = if c.peek() == Some(b',') {
            c.i += 1;
            let (s, st) = c.rule()?;
            if c.peek() != Some(b',') {
                return None;
            }
            c.i += 1;
            let (e, et) = c.rule()?;
            (s, st, e, et)
        } else {
            // The US rules, as glibc defaults to.
            (Rule::Month(3, 2, 0), 7200, Rule::Month(11, 1, 0), 7200)
        };
        Some(PosixTz {
            std,
            std_off,
            dst: Some((dst, dst_off, start, start_t, end, end_t)),
        })
    }

    /// Day of the year (0-based) a rule falls on in `year`.
    fn rule_day(rule: &Rule, year: i64) -> i64 {
        match *rule {
            Rule::Julian1(n) => {
                let n = i64::from(n.clamp(1, 365));
                if is_leap(year) && n >= 60 { n } else { n - 1 }
            }
            Rule::Julian0(n) => i64::from(n.min(365)),
            Rule::Month(m, w, d) => {
                let m = m.clamp(1, 12);
                let first = days_from_civil(year, m, 1);
                let wday_first = (first + 4).rem_euclid(7);
                let mut day = (i64::from(d) - wday_first).rem_euclid(7);
                let mdays = [
                    31,
                    if is_leap(year) { 29 } else { 28 },
                    31,
                    30,
                    31,
                    30,
                    31,
                    31,
                    30,
                    31,
                    30,
                    31,
                ][m as usize - 1];
                day += 7 * (i64::from(w.clamp(1, 5)) - 1);
                while day >= mdays {
                    day -= 7;
                }
                first + day - days_from_civil(year, 1, 1)
            }
        }
    }

    /// Offset, DST flag and abbreviation at `t`.
    pub fn lookup(&self, t: i64) -> (i64, bool, String) {
        let Some((dst, dst_off, start, start_t, end, end_t)) = &self.dst else {
            return (self.std_off, false, self.std.clone());
        };
        let year = civil_from_days((t + self.std_off).div_euclid(86_400)).0;
        let y0 = days_from_civil(year, 1, 1) * 86_400;
        // Transitions are in local time: the start in standard time, the
        // end in daylight time.
        let s = y0 + Self::rule_day(start, year) * 86_400 + start_t - self.std_off;
        let e = y0 + Self::rule_day(end, year) * 86_400 + end_t - dst_off;
        let in_dst = if s < e {
            t >= s && t < e
        } else {
            !(t >= e && t < s)
        };
        if in_dst {
            (*dst_off, true, dst.clone())
        } else {
            (self.std_off, false, self.std.clone())
        }
    }
}

// ---- TZif -----------------------------------------------------------------------

/// A time zone read from a TZif file.
#[derive(Clone, Debug, Default)]
pub struct Zone {
    transitions: Vec<i64>,
    indices: Vec<u8>,
    types: Vec<(i64, bool, String)>,
    footer: Option<PosixTz>,
}

fn be32(b: &[u8]) -> i64 {
    i64::from(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

impl Zone {
    /// Parses TZif data (versions 1 to 4).
    pub fn parse(data: &[u8]) -> Option<Zone> {
        if data.len() < 44 || &data[..4] != b"TZif" {
            return None;
        }
        let version = data[4];
        let counts = |h: &[u8]| -> [usize; 6] {
            let mut c = [0; 6];
            for (k, item) in c.iter_mut().enumerate() {
                *item = be32(&h[20 + 4 * k..]) as usize;
            }
            c
        };
        // [isutcnt, isstdcnt, leapcnt, timecnt, typecnt, charcnt]
        let c1 = counts(data);
        let v1_len = c1[3] * 5 + c1[4] * 6 + c1[5] + c1[2] * 8 + c1[1] + c1[0];
        let (body, c, tsize) = if version >= b'2' {
            let h2 = data.get(44 + v1_len..)?;
            if h2.len() < 44 || &h2[..4] != b"TZif" {
                return None;
            }
            (&h2[44..], counts(h2), 8)
        } else {
            (&data[44..], c1, 4)
        };
        let (timecnt, typecnt, charcnt, leapcnt) = (c[3], c[4], c[5], c[2]);
        let need = timecnt * (tsize + 1) + typecnt * 6 + charcnt;
        if body.len() < need {
            return None;
        }
        let mut transitions = Vec::with_capacity(timecnt);
        for k in 0..timecnt {
            let b = &body[k * tsize..];
            transitions.push(if tsize == 8 {
                i64::from_be_bytes(b[..8].try_into().ok()?)
            } else {
                be32(b)
            });
        }
        let mut p = timecnt * tsize;
        let indices = body[p..p + timecnt].to_vec();
        p += timecnt;
        let chars = &body[p + typecnt * 6..p + typecnt * 6 + charcnt];
        let mut types = Vec::with_capacity(typecnt);
        for k in 0..typecnt {
            let t = &body[p + 6 * k..];
            let ai = t[5] as usize;
            let abbr = chars
                .get(ai..)
                .map(|s| {
                    let end = s.iter().position(|&b| b == 0).unwrap_or(s.len());
                    String::from_utf8_lossy(&s[..end]).into_owned()
                })
                .unwrap_or_default();
            types.push((be32(t), t[4] != 0, abbr));
        }
        p += typecnt * 6 + charcnt;
        let footer = if version >= b'2' {
            let rest = body.get(p + leapcnt * (tsize + 4) + c[1] + c[0]..)?;
            let rest = rest.strip_prefix(b"\n")?;
            let end = rest.iter().position(|&b| b == b'\n')?;
            PosixTz::parse(&rest[..end])
        } else {
            None
        };
        if types.is_empty() {
            return None;
        }
        Some(Zone {
            transitions,
            indices,
            types,
            footer,
        })
    }

    /// Offset, DST flag and abbreviation at `t`.
    pub fn lookup(&self, t: i64) -> (i64, bool, String) {
        if self.transitions.is_empty() || t < self.transitions[0] {
            if self.transitions.is_empty()
                && let Some(f) = &self.footer
            {
                return f.lookup(t);
            }
            // The first standard-time type, as the C library does.
            let ty = self.types.iter().find(|t| !t.1).unwrap_or(&self.types[0]);
            return ty.clone();
        }
        if t >= *self.transitions.last().unwrap_or(&i64::MAX)
            && let Some(f) = &self.footer
        {
            return f.lookup(t);
        }
        let i = self.transitions.partition_point(|&x| x <= t) - 1;
        let ty = self.indices[i] as usize;
        self.types
            .get(ty)
            .cloned()
            .unwrap_or((0, false, "UTC".into()))
    }
}

/// The zone a `TZ` value names (`None`: the system's `/etc/localtime`).
pub fn zone_for(tz: Option<&[u8]>) -> Zone {
    let utc = || Zone {
        types: vec![(0, false, "UTC".into())],
        ..Zone::default()
    };
    let read = |p: &[u8]| {
        std::fs::read(<std::ffi::OsStr as crate::shell::FromBytesCompat>::from_bytes_compat(p))
            .ok()
            .and_then(|d| Zone::parse(&d))
    };
    let Some(tz) = tz else {
        return read(b"/etc/localtime").unwrap_or_else(utc);
    };
    if tz.is_empty() {
        return utc();
    }
    let name = tz.strip_prefix(b":").unwrap_or(tz);
    let from_file = if name.starts_with(b"/") {
        read(name)
    } else if !name.contains(&b'.') || !name.starts_with(b".") {
        let dirs: [&[u8]; 3] = [
            b"/usr/share/zoneinfo/",
            b"/usr/lib/zoneinfo/",
            b"/usr/share/lib/zoneinfo/",
        ];
        dirs.iter().find_map(|d| {
            let mut p = d.to_vec();
            p.extend_from_slice(name);
            read(&p)
        })
    } else {
        None
    };
    if let Some(z) = from_file {
        return z;
    }
    match PosixTz::parse(tz) {
        Some(p) => Zone {
            types: vec![(p.std_off, false, p.std.clone())],
            footer: Some(p),
            ..Zone::default()
        },
        // An unknown name is UTC, under that name, as glibc does.
        None => utc(),
    }
}

/// Local time of `t` under `tz` (a `TZ` value; `None` for the system's).
pub fn localtime(t: i64, tz: Option<&[u8]>) -> Tm {
    let (off, dst, abbr) = zone_for(tz).lookup(t);
    breakdown(t, off, dst, &abbr)
}

/// Seconds since the epoch, from the realtime clock.
pub fn now() -> i64 {
    oscall::time::now().map(|ts| ts.secs).unwrap_or(0)
}

// ---- strftime -------------------------------------------------------------------

const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// ISO 8601 week-based year and week number.
fn iso_week(tm: &Tm) -> (i64, u32) {
    let wday = (tm.wday + 6) % 7; // Monday = 0
    let yday = i64::from(tm.yday);
    let week = (yday - i64::from(wday) + 10) / 7;
    if week < 1 {
        let py = tm.year - 1;
        let pdays = if is_leap(py) { 366 } else { 365 };
        let pyday = yday + pdays;
        return (py, ((pyday - i64::from(wday) + 10) / 7) as u32);
    }
    let days = if is_leap(tm.year) { 366 } else { 365 };
    if week == 53 && yday - i64::from(wday) + 3 >= days {
        return (tm.year + 1, 1);
    }
    (tm.year, week as u32)
}

/// Formats `tm` as C's `strftime` does in the C locale, with glibc's
/// flags (`-`, `_`, `0`, `^`, `#`) and field widths.
pub fn strftime(fmt: &[u8], tm: &Tm) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < fmt.len() {
        let c = fmt[i];
        i += 1;
        if c != b'%' || i >= fmt.len() {
            out.push(c);
            continue;
        }
        let start = i - 1;
        let mut pad: Option<u8> = None;
        let mut upper = false;
        let mut swap = false;
        while i < fmt.len() && matches!(fmt[i], b'-' | b'_' | b'0' | b'^' | b'#') {
            match fmt[i] {
                b'^' => upper = true,
                b'#' => swap = true,
                p => pad = Some(p),
            }
            i += 1;
        }
        let mut width: Option<usize> = None;
        while i < fmt.len() && fmt[i].is_ascii_digit() {
            width = Some(width.unwrap_or(0) * 10 + usize::from(fmt[i] - b'0'));
            i += 1;
        }
        while i < fmt.len() && matches!(fmt[i], b'E' | b'O') {
            i += 1;
        }
        let Some(&conv) = fmt.get(i) else {
            out.extend_from_slice(&fmt[start..]);
            break;
        };
        i += 1;
        // (text, is numeric, default width, default pad)
        let num = |v: i64, w: usize, p: u8| (v.to_string(), true, w, p);
        let txt = |s: String| (s, false, 0, b' ');
        let h12 = if tm.hour.is_multiple_of(12) {
            12
        } else {
            tm.hour % 12
        };
        let (text, numeric, dw, dp) = match conv {
            b'a' => txt(DAYS[tm.wday as usize % 7][..3].to_string()),
            b'A' => txt(DAYS[tm.wday as usize % 7].to_string()),
            b'b' | b'h' => txt(MONTHS[tm.mon as usize % 12][..3].to_string()),
            b'B' => txt(MONTHS[tm.mon as usize % 12].to_string()),
            b'c' => txt(String::from_utf8_lossy(&strftime(b"%a %b %e %H:%M:%S %Y", tm)).into()),
            b'C' => num(tm.year.div_euclid(100), 2, b'0'),
            b'd' => num(tm.mday.into(), 2, b'0'),
            b'D' => txt(String::from_utf8_lossy(&strftime(b"%m/%d/%y", tm)).into()),
            b'e' => num(tm.mday.into(), 2, b' '),
            b'F' => txt(String::from_utf8_lossy(&strftime(b"%Y-%m-%d", tm)).into()),
            b'g' => num(iso_week(tm).0.rem_euclid(100), 2, b'0'),
            b'G' => num(iso_week(tm).0, 1, b'0'),
            b'H' => num(tm.hour.into(), 2, b'0'),
            b'I' => num(h12.into(), 2, b'0'),
            b'j' => num(i64::from(tm.yday) + 1, 3, b'0'),
            b'k' => num(tm.hour.into(), 2, b' '),
            b'l' => num(h12.into(), 2, b' '),
            b'm' => num(i64::from(tm.mon) + 1, 2, b'0'),
            b'M' => num(tm.min.into(), 2, b'0'),
            b'n' => txt("\n".into()),
            b'p' => txt(if tm.hour < 12 { "AM" } else { "PM" }.into()),
            b'P' => txt(if tm.hour < 12 { "am" } else { "pm" }.into()),
            b'r' => txt(String::from_utf8_lossy(&strftime(b"%I:%M:%S %p", tm)).into()),
            b'R' => txt(String::from_utf8_lossy(&strftime(b"%H:%M", tm)).into()),
            b's' => num(tm.epoch, 1, b'0'),
            b'S' => num(tm.sec.into(), 2, b'0'),
            b't' => txt("\t".into()),
            b'T' => txt(String::from_utf8_lossy(&strftime(b"%H:%M:%S", tm)).into()),
            b'u' => num(if tm.wday == 0 { 7 } else { tm.wday.into() }, 1, b'0'),
            b'U' => num(((tm.yday + 7 - tm.wday) / 7).into(), 2, b'0'),
            b'V' => num(iso_week(tm).1.into(), 2, b'0'),
            b'w' => num(tm.wday.into(), 1, b'0'),
            b'W' => num(((tm.yday + 7 - (tm.wday + 6) % 7) / 7).into(), 2, b'0'),
            b'x' => txt(String::from_utf8_lossy(&strftime(b"%m/%d/%y", tm)).into()),
            b'X' => txt(String::from_utf8_lossy(&strftime(b"%H:%M:%S", tm)).into()),
            b'y' => num(tm.year.rem_euclid(100), 2, b'0'),
            b'Y' => num(tm.year, 1, b'0'),
            b'z' => {
                let o = tm.gmtoff;
                let a = o.abs();
                let s = format!(
                    "{}{:02}{:02}",
                    if o < 0 { '-' } else { '+' },
                    a / 3600,
                    a / 60 % 60
                );
                (s, false, 0, b'0')
            }
            b'Z' => txt(tm.zone.clone()),
            b'%' => txt("%".into()),
            _ => {
                out.extend_from_slice(&fmt[start..i]);
                continue;
            }
        };
        let mut text = text;
        if upper || (swap && conv != b'p') {
            text = if swap && conv == b'Z' {
                text.to_lowercase()
            } else {
                text.to_uppercase()
            };
        } else if swap && conv == b'p' {
            text = text.to_lowercase();
        }
        let (neg, digits) = match text.strip_prefix('-') {
            Some(d) if numeric => (true, d.to_string()),
            _ => (false, text),
        };
        let p = match pad {
            Some(b'-') => None,
            Some(b'_') => Some(b' '),
            Some(b'0') => Some(b'0'),
            _ => Some(dp),
        };
        let w = width.unwrap_or(if numeric { dw } else { 0 });
        let len = digits.chars().count() + usize::from(neg);
        let mut field = Vec::new();
        if let Some(p) = p
            && w > len
        {
            if p == b'0' && (numeric || conv == b'z') {
                if neg {
                    field.push(b'-');
                }
                field.resize(field.len() + w - len, b'0');
            } else {
                field.resize(w - len, b' ');
                if neg {
                    field.push(b'-');
                }
            }
        } else if neg {
            field.push(b'-');
        }
        field.extend_from_slice(digits.as_bytes());
        out.extend_from_slice(&field);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
    }

    #[test]
    fn posix_rules() {
        let tz = PosixTz::parse(b"CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
        // 2024-07-01 12:00 UTC
        assert_eq!(tz.lookup(1_719_835_200), (7200, true, "CEST".into()));
        // 2024-01-01 00:00 UTC
        assert_eq!(tz.lookup(1_704_067_200), (3600, false, "CET".into()));
        // 2024-03-31 01:00 UTC: DST starts
        assert_eq!(tz.lookup(1_711_846_800).0, 7200);
        assert_eq!(tz.lookup(1_711_846_799).0, 3600);
        let ny = PosixTz::parse(b"EST5EDT,M3.2.0,M11.1.0").unwrap();
        assert_eq!(ny.lookup(1_719_835_200).2, "EDT");
        assert_eq!(PosixTz::parse(b"<+0530>-5:30").unwrap().lookup(0).0, 19_800);
    }

    #[test]
    fn formats() {
        let tm = breakdown(1_000_000_000, 0, false, "UTC");
        assert_eq!(
            strftime(
                b"%Y-%m-%d %H:%M:%S %a %b %j %Z %z %s %e|%-d|%_H|%^a|%5Y",
                &tm
            ),
            b"2001-09-09 01:46:40 Sun Sep 252 UTC +0000 1000000000  9|9| 1|SUN|02001".to_vec()
        );
        assert_eq!(
            strftime(b"%G-W%V-%u %U %W", &tm),
            b"2001-W36-7 36 36".to_vec()
        );
        assert_eq!(
            strftime(b"%c|%D|%r", &tm),
            b"Sun Sep  9 01:46:40 2001|09/09/01|01:46:40 AM".to_vec()
        );
    }
}
