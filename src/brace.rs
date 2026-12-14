//! Brace expansion: `{a,b}`, `{1..10..2}`, `{a..z}`, the first of the
//! word expansions.
//!
//! It works on the parts of a word, so that quoting is kept: only bytes
//! of unquoted literal text can be braces or commas, and every other part
//! (quoted text, `$x`, `$(...)`) is carried along whole.

use crate::ast::{Subscript, Word, WordPart};

/// One piece of a word: an unquoted byte, or a part that is not literal
/// text.
#[derive(Clone, Debug, PartialEq)]
enum Atom {
    Byte(u8),
    Part(WordPart),
}

fn atoms(w: &Word) -> Vec<Atom> {
    let mut out = Vec::new();
    for p in w {
        match p {
            WordPart::Lit(s) => out.extend(s.iter().map(|&b| Atom::Byte(b))),
            other => out.push(Atom::Part(other.clone())),
        }
    }
    out
}

fn word(atoms: &[Atom]) -> Word {
    let mut out: Word = Vec::new();
    let mut lit = Vec::new();
    // After a `$name` written without braces: name characters that
    // follow are part of the name, as bash expands braces in the text.
    let mut name_open = false;
    for a in atoms {
        match a {
            Atom::Byte(b) => {
                if name_open
                    && (b.is_ascii_alphanumeric() || *b == b'_')
                    && let Some(WordPart::Param(p)) = out.last_mut()
                {
                    p.name.push(*b);
                    continue;
                }
                name_open = false;
                lit.push(*b);
            }
            Atom::Part(p) => {
                if !lit.is_empty() {
                    out.push(WordPart::Lit(std::mem::take(&mut lit)));
                }
                name_open = matches!(p, WordPart::Param(p) if p.bare);
                out.push(p.clone());
            }
        }
    }
    if !lit.is_empty() {
        out.push(WordPart::Lit(lit));
    }
    out
}

/// Whether a word may need brace expansion: it has an unquoted `{`.
fn has_brace(w: &Word) -> bool {
    w.iter()
        .any(|p| matches!(p, WordPart::Lit(s) if s.contains(&b'{')))
}

/// Brace-expands a word into the words it stands for (the word itself
/// when there is nothing to expand).
pub fn expand(w: &Word) -> Vec<Word> {
    if let Some(words) = quoted_subscripts(w) {
        return words.iter().flat_map(expand).collect();
    }
    if !has_brace(w) {
        return vec![w.clone()];
    }
    let had_tilde = matches!(w.first(), Some(WordPart::Tilde(_)));
    let atoms = atoms(w);
    let out = expand_atoms(&atoms);
    // `{3..3}` is one word, but expanded.
    if out.len() == 1 && out[0] == atoms {
        return vec![w.clone()];
    }
    out.iter()
        .map(|a| {
            let mut w = word(a);
            if !had_tilde {
                tilde(&mut w);
            }
            w
        })
        .collect()
}

/// In `"${a["{1..3}"]}"` the inner quotes put the braces outside
/// the surrounding quotes. Each alternative repeats the entire word.
fn quoted_subscripts(w: &Word) -> Option<Vec<Word>> {
    for (outer, part) in w.iter().enumerate() {
        let WordPart::DQuote(parts) = part else {
            continue;
        };
        for (inner, part) in parts.iter().enumerate() {
            let WordPart::Param(p) = part else { continue };
            let Some(Subscript::Expr(index)) = &p.index else {
                continue;
            };
            let [WordPart::DQuote(text)] = index.as_slice() else {
                continue;
            };
            if !text
                .iter()
                .any(|p| matches!(p, WordPart::Quoted(s) if s.contains(&b'{')))
            {
                continue;
            }
            let unquoted = text
                .iter()
                .map(|p| match p {
                    WordPart::Quoted(s) => WordPart::Lit(s.clone()),
                    _ => p.clone(),
                })
                .collect();
            let mut words = Vec::new();
            for index in expand(&unquoted) {
                let mut param = p.clone();
                param.index = Some(Subscript::Expr(vec![WordPart::DQuote(index)]));
                let mut parts = parts.clone();
                parts[inner] = WordPart::Param(param);
                let mut word = w.clone();
                word[outer] = WordPart::DQuote(parts);
                words.push(word);
            }
            return Some(words);
        }
    }
    None
}

/// A `~` that brace expansion put at the start of a word is a tilde
/// prefix, as if it had been written there.
fn tilde(w: &mut Word) {
    let Some(WordPart::Lit(s)) = w.first() else {
        return;
    };
    if s.first() != Some(&b'~') {
        return;
    }
    let end = s.iter().position(|&b| b == b'/').unwrap_or(s.len());
    if end == s.len() && w.len() > 1 {
        return;
    }
    let user = &s[1..end];
    if !crate::parser::is_tilde_user(user) {
        return;
    }
    let user = user.to_vec();
    let rest = s[end..].to_vec();
    if rest.is_empty() {
        w.remove(0);
    } else {
        w[0] = WordPart::Lit(rest);
    }
    w.insert(0, WordPart::Tilde(user));
}

/// The index of the `}` closing the `{` at `open`.
fn closing(t: &[Atom], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, a) in t.iter().enumerate().skip(open) {
        match a {
            Atom::Byte(b'{') => depth += 1,
            Atom::Byte(b'}') => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Splits the inside of braces on its top-level commas; `None` if there
/// is none.
fn split_commas(t: &[Atom]) -> Option<Vec<&[Atom]>> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (i, a) in t.iter().enumerate() {
        match a {
            Atom::Byte(b'{') => depth += 1,
            Atom::Byte(b'}') => depth = depth.saturating_sub(1),
            Atom::Byte(b',') if depth == 0 => {
                out.push(&t[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    if out.is_empty() {
        return None;
    }
    out.push(&t[start..]);
    Some(out)
}

fn expand_atoms(t: &[Atom]) -> Vec<Vec<Atom>> {
    let mut from = 0;
    loop {
        let Some(open) = t[from..]
            .iter()
            .position(|a| *a == Atom::Byte(b'{'))
            .map(|i| i + from)
        else {
            return vec![t.to_vec()];
        };
        let Some(close) = closing(t, open) else {
            from = open + 1;
            continue;
        };
        let inner = &t[open + 1..close];
        let alts: Vec<Vec<Atom>> = if let Some(parts) = split_commas(inner) {
            parts.iter().flat_map(|p| expand_atoms(p)).collect()
        } else if let Some(seq) = sequence(inner) {
            seq
        } else {
            from = open + 1;
            continue;
        };
        let pre = &t[..open];
        let posts = expand_atoms(&t[close + 1..]);
        let mut out = Vec::with_capacity(alts.len() * posts.len());
        for a in &alts {
            for p in &posts {
                let mut w = pre.to_vec();
                w.extend_from_slice(a);
                w.extend_from_slice(p);
                out.push(w);
            }
        }
        return out;
    }
}

/// The text of atoms that are all unquoted bytes.
fn plain(t: &[Atom]) -> Option<Vec<u8>> {
    t.iter()
        .map(|a| match a {
            Atom::Byte(b) => Some(*b),
            Atom::Part(_) => None,
        })
        .collect()
}

fn parse_int(s: &[u8]) -> Option<i64> {
    let digits = s
        .strip_prefix(b"-")
        .or_else(|| s.strip_prefix(b"+"))
        .unwrap_or(s);
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(s).ok()?.parse().ok()
}

/// Zero-padded width of a sequence end: its length when it starts with
/// `0` (or `-0`) and has more digits.
fn pad_width(s: &[u8]) -> usize {
    let d = s
        .strip_prefix(b"-")
        .or_else(|| s.strip_prefix(b"+"))
        .unwrap_or(s);
    if d.len() > 1 && d[0] == b'0' {
        s.len()
    } else {
        0
    }
}

/// `x..y` or `x..y..step`: the words it gives, `None` if it is not one.
fn sequence(t: &[Atom]) -> Option<Vec<Vec<Atom>>> {
    let s = plain(t)?;
    let fields: Vec<&[u8]> = split_dots(&s)?;
    let (x, y) = (fields[0], fields[1]);
    let step = match fields.get(2) {
        Some(n) => parse_int(n)?.checked_abs()?.max(1),
        None => 1,
    };
    let bytes = |v: Vec<u8>| v.into_iter().map(Atom::Byte).collect::<Vec<_>>();
    if let (Some(a), Some(b)) = (parse_int(x), parse_int(y)) {
        let width = pad_width(x).max(pad_width(y));
        let mut out = Vec::new();
        let mut n = a;
        loop {
            let text = if width > 0 {
                if n < 0 {
                    format!("-{:0w$}", n.unsigned_abs(), w = width - 1)
                } else {
                    format!("{n:0width$}")
                }
            } else {
                n.to_string()
            };
            out.push(bytes(text.into_bytes()));
            if n == b {
                break;
            }
            let next = if a <= b {
                n.checked_add(step)?
            } else {
                n.checked_sub(step)?
            };
            if (a <= b && next > b) || (a > b && next < b) {
                break;
            }
            n = next;
        }
        return Some(out);
    }
    if x.len() == 1 && y.len() == 1 && x[0].is_ascii_alphabetic() && y[0].is_ascii_alphabetic() {
        let (a, b) = (x[0] as i64, y[0] as i64);
        let mut out = Vec::new();
        let mut n = a;
        loop {
            let c = n as u8;
            out.push(if c == b'\\' {
                // bash gives an empty word for the backslash.
                vec![Atom::Part(WordPart::Quoted(Vec::new()))]
            } else {
                vec![Atom::Byte(c)]
            });
            let next = if a <= b { n + step } else { n - step };
            if (a <= b && next > b) || (a > b && next < b) {
                break;
            }
            n = next;
        }
        return Some(out);
    }
    None
}

/// Splits `x..y` or `x..y..z` into its two or three fields.
fn split_dots(s: &[u8]) -> Option<Vec<&[u8]>> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(i) = rest.windows(2).position(|w| w == b"..") {
        out.push(&rest[..i]);
        rest = &rest[i + 2..];
    }
    out.push(rest);
    if !(2..=3).contains(&out.len()) || out.iter().any(|f| f.is_empty()) {
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Expands an all-literal word and flattens the results.
    fn ex(s: &str) -> Vec<String> {
        expand(&vec![WordPart::Lit(s.as_bytes().to_vec())])
            .iter()
            .map(|w| {
                let mut out = String::new();
                for p in w {
                    match p {
                        WordPart::Lit(s) | WordPart::Quoted(s) | WordPart::Escaped(s) => {
                            out.push_str(&String::from_utf8_lossy(s))
                        }
                        WordPart::Tilde(u) => {
                            out.push('~');
                            out.push_str(&String::from_utf8_lossy(u));
                        }
                        _ => out.push('?'),
                    }
                }
                out
            })
            .collect()
    }

    fn j(s: &str) -> String {
        ex(s).join(" ")
    }

    #[test]
    fn lists() {
        // Expected values from bash 5.3.
        assert_eq!(j("{a,b,c}"), "a b c");
        assert_eq!(j("x{1,2}y"), "x1y x2y");
        assert_eq!(j("{a,{b,c}d}e"), "ae bde cde");
        assert_eq!(j("{a}"), "{a}");
        assert_eq!(j("{a,}"), "a ");
        assert_eq!(j("{,a}"), " a");
        assert_eq!(j("{}"), "{}");
        assert_eq!(j("a{,}b"), "ab ab");
        assert_eq!(j("x{a}y{b,c}"), "x{a}yb x{a}yc");
        assert_eq!(j("{a{b,c}}"), "{ab} {ac}");
        assert_eq!(j("{a,b}{1,2}"), "a1 a2 b1 b2");
        assert_eq!(j("{{a,b},c}"), "a b c");
        assert_eq!(j("{a,b}}"), "a} b}");
        assert_eq!(j("{{a,b}"), "{a {b");
        assert_eq!(j("}{a,b}"), "}a }b");
        assert_eq!(j("{a,b"), "{a,b");
        assert_eq!(j("a{b,c}d{e,f}"), "abde abdf acde acdf");
    }

    #[test]
    fn sequences() {
        // Expected values from bash 5.3.
        assert_eq!(j("{1..5}"), "1 2 3 4 5");
        assert_eq!(j("x{3..3}y {f..f} {1..20..20} {a}"), "x3y f 1 {a}");
        assert_eq!(j("{01..10}"), "01 02 03 04 05 06 07 08 09 10");
        assert_eq!(j("{-3..3}"), "-3 -2 -1 0 1 2 3");
        assert_eq!(j("{5..1}"), "5 4 3 2 1");
        assert_eq!(j("{1..10..3}"), "1 4 7 10");
        assert_eq!(j("{10..1..3}"), "10 7 4 1");
        assert_eq!(j("{1..10..-3}"), "1 4 7 10");
        assert_eq!(j("{a..e}"), "a b c d e");
        assert_eq!(j("{e..a}"), "e d c b a");
        assert_eq!(j("{a..e..2}"), "a c e");
        assert_eq!(j("{-05..5..5}"), "-05 000 005");
        assert_eq!(j("{1..3..0}"), "1 2 3");
        assert_eq!(j("{Z..a}"), "Z [  ] ^ _ ` a");
        assert_eq!(j("{1..a}"), "{1..a}");
        assert_eq!(j("{1.5..3}"), "{1.5..3}");
        assert_eq!(j("{a..ee}"), "{a..ee}");
        assert_eq!(j("{0..10..05}"), "0 5 10");
        assert_eq!(j("{-1..-10..3}"), "-1 -4 -7 -10");
        assert_eq!(j("{001..3}"), "001 002 003");
        assert_eq!(j("{1..003}"), "001 002 003");
        assert_eq!(j("{-1..02}"), "-1 00 01 02");
        assert_eq!(j("{+1..3}"), "1 2 3");
        assert_eq!(j("{!..#}"), "{!..#}");
        assert_eq!(j("{a..-}"), "{a..-}");
        assert_eq!(j("x{-1..1}y"), "x-1y x0y x1y");
        assert_eq!(
            j("{9223372036854775806..9223372036854775807}"),
            "9223372036854775806 9223372036854775807"
        );
        assert_eq!(j("{1..9223372036854775808}"), "{1..9223372036854775808}");
        assert_eq!(j("{a..b..c}"), "{a..b..c}");
        assert_eq!(j("{1..2..}"), "{1..2..}");
        assert_eq!(j("{1...2}"), "{1...2}");
        assert_eq!(j("{..}"), "{..}");
        assert_eq!(j("{x..z}{a,b}"), "xa xb ya yb za zb");
    }

    #[test]
    fn quoting_is_kept() {
        // {a,"b,c"}: the quoted comma is text.
        let w = vec![
            WordPart::Lit(b"{a,".to_vec()),
            WordPart::Quoted(b"b,c".to_vec()),
            WordPart::Lit(b"}".to_vec()),
        ];
        let out = expand(&w);
        assert_eq!(out.len(), 2);
        assert_eq!(out[1], vec![WordPart::Quoted(b"b,c".to_vec())]);
        // "{"a,b}: a quoted brace does not open.
        let w = vec![
            WordPart::Quoted(b"{".to_vec()),
            WordPart::Lit(b"a,b}".to_vec()),
        ];
        assert_eq!(expand(&w), vec![w.clone()]);
    }

    #[test]
    fn tilde_after_braces() {
        assert_eq!(ex("~{,x}/a"), vec!["~/a", "~x/a"]);
        let w = &expand(&vec![WordPart::Lit(b"~{,x}".to_vec())])[0];
        assert_eq!(w, &vec![WordPart::Tilde(Vec::new())]);
    }
}
