//! How readline lists possible completions: the columns (down then
//! across, or across with `print-completions-horizontally`), the marks
//! of `mark-directories` and `visible-stats`, the colors of
//! `colored-stats` and `colored-completion-prefix` (from `LS_COLORS`),
//! and the `...` of `completion-prefix-display-length`.
//!
//! [`lines`] gives the lines of the listing; the caller shows them, with
//! the `--More--` pager of `page-completions`.

use super::display::text_width;
use oscall::fs::FileType;

/// One candidate to list.
#[derive(Clone, Debug, Default)]
pub struct Entry {
    /// What is shown: the candidate, or for a file name its last
    /// component (readline's `printable_part`).
    pub shown: Vec<u8>,
    /// For a file name, the path to look at (marks and colors).
    pub path: Option<Vec<u8>>,
}

/// The readline variables a listing depends on.
#[derive(Clone, Debug, Default)]
pub struct Opts {
    /// The screen width.
    pub width: usize,
    /// `completion-display-width` (`-1`: the screen's).
    pub display_width: i64,
    /// `print-completions-horizontally`
    pub horizontal: bool,
    /// `mark-directories`
    pub mark_dirs: bool,
    /// `visible-stats`
    pub visible_stats: bool,
    /// `colored-stats`
    pub colored_stats: bool,
    /// `colored-completion-prefix`
    pub colored_prefix: bool,
    /// `completion-prefix-display-length`
    pub prefix_len: i64,
    /// `LS_COLORS`
    pub ls_colors: Option<Vec<u8>>,
}

/// The color table of `LS_COLORS`, with GNU `ls`'s defaults.
#[derive(Clone, Debug)]
struct Colors {
    /// Two-letter indicators (`di`, `ln`, `ex`...).
    ind: Vec<(Vec<u8>, Option<Vec<u8>>)>,
    /// `*suffix=color` entries.
    ext: Vec<(Vec<u8>, Vec<u8>)>,
}

const DEFAULT_COLORS: &[(&str, Option<&str>)] = &[
    ("lc", Some("\x1b[")),
    ("rc", Some("m")),
    ("ec", None),
    ("rs", Some("0")),
    ("no", None),
    ("fi", None),
    ("di", Some("01;34")),
    ("ln", Some("01;36")),
    ("pi", Some("33")),
    ("so", Some("01;35")),
    ("bd", Some("01;33")),
    ("cd", Some("01;33")),
    ("mi", None),
    ("or", None),
    ("ex", Some("01;32")),
    ("do", Some("01;35")),
    ("su", Some("37;41")),
    ("sg", Some("30;43")),
    ("st", Some("37;44")),
    ("ow", Some("34;42")),
    ("tw", Some("30;42")),
    ("ca", Some("30;41")),
    ("mh", None),
    ("cl", Some("\x1b[K")),
];

/// The value of an `LS_COLORS` entry, with its escapes (`\e`, `^[`,
/// octal) decoded.
fn decode(v: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < v.len() {
        let c = v[i];
        i += 1;
        match c {
            b'\\' if i < v.len() => {
                let e = v[i];
                i += 1;
                match e {
                    b'e' | b'E' => out.push(0x1b),
                    b'a' => out.push(7),
                    b'b' => out.push(8),
                    b'f' => out.push(12),
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'v' => out.push(11),
                    b'?' => out.push(0x7f),
                    b'_' => out.push(b' '),
                    b'0'..=b'7' => {
                        let mut n = u32::from(e - b'0');
                        while i < v.len() && (b'0'..=b'7').contains(&v[i]) {
                            n = n * 8 + u32::from(v[i] - b'0');
                            i += 1;
                        }
                        out.push(n as u8);
                    }
                    other => out.push(other),
                }
            }
            b'^' if i < v.len() => {
                let e = v[i];
                i += 1;
                out.push(if e == b'?' { 0x7f } else { e & 0x1f });
            }
            _ => out.push(c),
        }
    }
    out
}

impl Colors {
    fn new(ls_colors: Option<&[u8]>) -> Colors {
        let mut c = Colors {
            ind: DEFAULT_COLORS
                .iter()
                .map(|(k, v)| (k.as_bytes().to_vec(), v.map(|s| s.as_bytes().to_vec())))
                .collect(),
            ext: Vec::new(),
        };
        let Some(spec) = ls_colors else {
            return c;
        };
        for item in spec.split(|&b| b == b':') {
            let Some(eq) = item.iter().position(|&b| b == b'=') else {
                continue;
            };
            let (k, v) = (&item[..eq], decode(&item[eq + 1..]));
            if let Some(suffix) = k.strip_prefix(b"*") {
                c.ext.retain(|(s, _)| s != suffix);
                c.ext.push((suffix.to_vec(), v));
            } else if let Some(slot) = c.ind.iter_mut().find(|(n, _)| n == k) {
                slot.1 = Some(v);
            }
        }
        c
    }

    fn get(&self, k: &str) -> Option<&[u8]> {
        self.ind
            .iter()
            .find(|(n, _)| n == k.as_bytes())
            .and_then(|(_, v)| v.as_deref())
    }

    fn colored(&self, k: &str) -> bool {
        self.get(k)
            .is_some_and(|v| !v.is_empty() && v != b"0" && v != b"00")
    }

    fn put(&self, k: &str, out: &mut Vec<u8>) {
        if let Some(v) = self.get(k) {
            out.extend_from_slice(v);
        }
    }

    fn sequence(&self, color: &[u8], out: &mut Vec<u8>) {
        if self.colored("no") {
            // Back to the default first.
            self.put("lc", out);
            self.put("rc", out);
        }
        self.put("lc", out);
        out.extend_from_slice(color);
        self.put("rc", out);
    }

    /// `_rl_set_normal_color`
    fn normal(&self, out: &mut Vec<u8>) {
        if self.colored("no") {
            self.put("lc", out);
            self.put("no", out);
            self.put("rc", out);
        }
    }

    /// The color of the file at `path`, as `ls` picks it.
    fn of_file(&self, path: &[u8], name: &[u8]) -> Option<Vec<u8>> {
        let lm = oscall::fs::symlink_metadata(path).ok();
        let kind = match &lm {
            None => "mi",
            Some(m) => match m.file_type() {
                FileType::Symlink => {
                    let target = oscall::fs::metadata(path).ok();
                    match target {
                        None if self.colored("or") => "or",
                        None => "ln",
                        Some(t) if self.get("ln") == Some(b"target") => {
                            return self.of_meta(&t, name);
                        }
                        Some(_) => "ln",
                    }
                }
                _ => return self.of_meta(m, name),
            },
        };
        self.get(kind).map(<[u8]>::to_vec)
    }

    fn of_meta(&self, m: &oscall::fs::Metadata, name: &[u8]) -> Option<Vec<u8>> {
        let mode = m.permissions().mode();
        let kind = match m.file_type() {
            FileType::Directory => {
                if mode & 0o1002 == 0o1002 && self.colored("tw") {
                    "tw"
                } else if mode & 0o002 != 0 && self.colored("ow") {
                    "ow"
                } else if mode & 0o1000 != 0 && self.colored("st") {
                    "st"
                } else {
                    "di"
                }
            }
            FileType::Fifo => "pi",
            FileType::Socket => "so",
            FileType::BlockDevice => "bd",
            FileType::CharDevice => "cd",
            FileType::Symlink => "ln",
            _ => {
                if mode & 0o4000 != 0 && self.colored("su") {
                    "su"
                } else if mode & 0o2000 != 0 && self.colored("sg") {
                    "sg"
                } else if mode & 0o111 != 0 && self.colored("ex") {
                    "ex"
                } else {
                    if let Some((_, v)) = self.ext.iter().find(|(s, _)| name.ends_with(s)) {
                        return Some(v.clone());
                    }
                    "fi"
                }
            }
        };
        self.get(kind).map(<[u8]>::to_vec)
    }

    /// The color of the common prefix (`colored-completion-prefix`).
    fn prefix(&self) -> Option<Vec<u8>> {
        if let Some((_, v)) = self
            .ext
            .iter()
            .find(|(s, _)| s == b"readline-colored-completion-prefix")
        {
            return Some(v.clone());
        }
        self.get("so").map(<[u8]>::to_vec)
    }

    /// `colored_stat_end`
    fn end(&self, out: &mut Vec<u8>) {
        if self.get("ec").is_some() {
            self.put("ec", out);
        } else {
            self.put("lc", out);
            self.put("rs", out);
            self.put("rc", out);
        }
        self.put("cl", out);
    }
}

/// The `visible-stats` character of `path`.
fn stat_char(path: &[u8]) -> Option<u8> {
    let m = oscall::fs::symlink_metadata(path).ok()?;
    match m.file_type() {
        FileType::Directory => Some(b'/'),
        FileType::CharDevice => Some(b'%'),
        FileType::BlockDevice => Some(b'#'),
        FileType::Symlink => Some(b'@'),
        FileType::Socket => Some(b'='),
        FileType::Fifo => Some(b'|'),
        FileType::File if crate::sys::is_executable(path) => Some(b'*'),
        _ => None,
    }
}

fn is_dir(path: &[u8]) -> bool {
    oscall::fs::metadata(path).is_ok_and(|m| m.is_dir())
}

/// Writes `s` as readline does: control characters as `^X`. Returns
/// the width written.
fn put_text(s: &[u8], out: &mut Vec<u8>) -> usize {
    let mut w = 0;
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c < 0x20 || c == 0x7f {
            out.push(b'^');
            out.push(if c == 0x7f { b'?' } else { c | 0x40 });
            w += 2;
            i += 1;
        } else {
            let n = super::display::char_len(s, i);
            out.extend_from_slice(&s[i..i + n]);
            w += text_width(&s[i..i + n]);
            i += n;
        }
    }
    w
}

/// One entry as readline's `print_filename` writes it. `prefix`: the
/// bytes of the common prefix (to shorten or color). Returns the width.
fn print_entry(e: &Entry, prefix: usize, o: &Opts, colors: &Colors, out: &mut Vec<u8>) -> usize {
    let colored_stats = o.colored_stats && e.path.is_some();
    let mut prefix = prefix.min(e.shown.len());
    if o.prefix_len > 0 && prefix >= e.shown.len() {
        prefix = 0;
    }
    let file_color = |out: &mut Vec<u8>| {
        if let Some(p) = &e.path {
            colors.normal(out);
            if let Some(c) = colors.of_file(p, &e.shown) {
                colors.sequence(&c, out);
            }
        }
    };
    if colored_stats && (prefix == 0 || !o.colored_prefix) {
        file_color(out);
    }
    let mut w = 0;
    let mut rest = &e.shown[..];
    if prefix > 0 && o.prefix_len > 0 {
        let c = if e.shown[prefix] == b'.' { b'_' } else { b'.' };
        out.extend_from_slice(&[c, c, c]);
        w = 3;
        rest = &e.shown[prefix..];
    } else if prefix > 0 && o.colored_prefix {
        colors.normal(out);
        if let Some(c) = colors.prefix() {
            colors.sequence(&c, out);
        }
        w += put_text(&e.shown[..prefix], out);
        colors.end(out);
        if colored_stats {
            file_color(out);
        }
        rest = &e.shown[prefix..];
    }
    w += put_text(rest, out);
    if colored_stats {
        colors.end(out);
    }
    if let Some(p) = &e.path
        && (o.visible_stats || o.colored_stats || o.mark_dirs)
    {
        let ch = if o.visible_stats {
            stat_char(p)
        } else if o.mark_dirs && is_dir(p) {
            Some(b'/')
        } else {
            None
        };
        if let Some(ch) = ch {
            out.push(ch);
            w += 1;
        }
    }
    w
}

/// The lines (without their ends) listing `entries`, whose common
/// prefix is `lcd` (as shown).
pub fn lines(entries: &[Entry], lcd: &[u8], o: &Opts) -> Vec<Vec<u8>> {
    let colors = Colors::new(o.ls_colors.as_deref());
    if entries.len() == 1 {
        let mut l = Vec::new();
        print_entry(&entries[0], 0, o, &colors, &mut l);
        return vec![l];
    }
    let mut max = entries
        .iter()
        .map(|e| text_width(&e.shown))
        .max()
        .unwrap_or(0);
    // The common prefix: shortened to `...`, or colored.
    // (`lcd` is a printable part: it has a `/` only at its end.)
    let slash = lcd.iter().rposition(|&c| c == b'/');
    let mut sind = 0;
    if o.prefix_len > 0 {
        let (common, n) = match slash {
            Some(p) => (text_width(&lcd[p..]), lcd.len() - p),
            None => (text_width(lcd), lcd.len()),
        };
        if common <= max && n <= max && common as i64 > o.prefix_len && common > 3 {
            max -= common - 3;
            sind = n;
        }
    } else if o.colored_prefix {
        let (common, n) = match slash {
            Some(p) => (text_width(&lcd[p..]), lcd.len() - p - 1),
            None => (text_width(lcd), lcd.len()),
        };
        if common <= max && n <= max {
            sind = n;
        }
    }
    let screen = if o.display_width >= 0 && (o.display_width as usize) <= o.width {
        o.display_width as usize
    } else {
        o.width
    };
    let max = max + 2;
    let mut limit = screen / max;
    if limit != 1 && limit * max == screen {
        limit -= 1;
    }
    let limit = limit.max(1);
    let count = entries.len().div_ceil(limit);
    let mut out = Vec::new();
    let pad = |l: &mut Vec<u8>, printed: usize| {
        if max <= printed {
            l.push(b' ');
        } else {
            l.extend(std::iter::repeat_n(b' ', max - printed));
        }
    };
    if !o.horizontal {
        for i in 0..count {
            let mut l = Vec::new();
            let mut k = i;
            for j in 0..limit {
                let Some(e) = entries.get(k) else {
                    break;
                };
                let printed = print_entry(e, sind, o, &colors, &mut l);
                if j + 1 < limit {
                    pad(&mut l, printed);
                }
                k += count;
            }
            out.push(l);
        }
    } else {
        let mut l = Vec::new();
        for (i, e) in entries.iter().enumerate() {
            let printed = print_entry(e, sind, o, &colors, &mut l);
            if i + 1 < entries.len() {
                if limit == 1 || (i + 1) % limit == 0 {
                    out.push(std::mem::take(&mut l));
                } else {
                    pad(&mut l, printed);
                }
            }
        }
        out.push(l);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(s: &str) -> Entry {
        Entry {
            shown: s.as_bytes().to_vec(),
            path: None,
        }
    }

    fn opts(width: usize) -> Opts {
        Opts {
            width,
            display_width: -1,
            mark_dirs: true,
            ..Opts::default()
        }
    }

    #[test]
    fn down_then_across() {
        let items: Vec<Entry> = ["a", "bb", "c", "d", "e"].iter().map(|s| e(s)).collect();
        // 4 wide columns, 10 columns of screen: 2 a row.
        let l = lines(&items, b"", &opts(10));
        assert_eq!(l, [&b"a   d"[..], b"bb  e", b"c   "]);
        // A screen exactly as wide as the columns takes one fewer.
        let l = lines(&items, b"", &opts(12));
        assert_eq!(l.len(), 3);
        let mut o = opts(10);
        o.horizontal = true;
        assert_eq!(lines(&items, b"", &o), [&b"a   bb"[..], b"c   d", b"e"]);
    }

    #[test]
    fn prefix_display() {
        let items = [e("foo.c"), e("foo.h")];
        let mut o = opts(40);
        o.prefix_len = 2;
        assert_eq!(lines(&items, b"foo.", &o), [&b"...c  ...h  "[..]]);
        let mut o = opts(40);
        o.colored_prefix = true;
        assert_eq!(
            lines(&items, b"foo.", &o)[0],
            b"\x1b[01;35mfoo.\x1b[0m\x1b[Kc  \x1b[01;35mfoo.\x1b[0m\x1b[Kh  "
        );
    }

    #[test]
    fn ls_colors() {
        let c = Colors::new(Some(
            b"di=01;34:*.c=33:*readline-colored-completion-prefix=32",
        ));
        assert_eq!(c.prefix().as_deref(), Some(&b"32"[..]));
        assert_eq!(c.ext[0], (b".c".to_vec(), b"33".to_vec()));
        assert_eq!(decode(b"\\e[1m^[x"), b"\x1b[1m\x1bx");
    }
}
