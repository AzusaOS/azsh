//! Shell patterns: `*`, `?`, `[...]`, with `\` quoting the next byte.
//!
//! Expansion marks quoted bytes of a word by putting a backslash before
//! them in its pattern form, so one matcher serves `case`, `[[ == ]]`,
//! `${x#pat}` and file name generation.

/// Whether `pat` has an unquoted `*`, `?` or `[`.
pub fn has_magic(pat: &[u8]) -> bool {
    let mut i = 0;
    while i < pat.len() {
        match pat[i] {
            b'\\' => i += 1,
            b'*' | b'?' | b'[' => return true,
            _ => {}
        }
        i += 1;
    }
    false
}

/// Removes the quoting backslashes of a pattern.
pub fn unescape(pat: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pat.len());
    let mut i = 0;
    while i < pat.len() {
        if pat[i] == b'\\' && i + 1 < pat.len() {
            i += 1;
        }
        out.push(pat[i]);
        i += 1;
    }
    out
}

/// Puts a backslash before every byte a pattern would treat specially.
pub fn escape(text: &[u8], out: &mut Vec<u8>) {
    for &b in text {
        if matches!(b, b'*' | b'?' | b'[' | b']' | b'\\') {
            out.push(b'\\');
        }
        out.push(b);
    }
}

/// Matches a bracket expression at `pat[i..]` (just after `[`) against
/// `c`. Returns whether it matched and the index after `]`, or `None` if
/// the bracket is not closed (then `[` is an ordinary byte).
fn bracket(pat: &[u8], mut i: usize, c: u8) -> Option<(bool, usize)> {
    let negate = matches!(pat.get(i), Some(b'!' | b'^'));
    if negate {
        i += 1;
    }
    let mut matched = false;
    let mut first = true;
    loop {
        let &b = pat.get(i)?;
        if b == b']' && !first {
            return Some((matched != negate, i + 1));
        }
        first = false;
        if b == b'[' && pat.get(i + 1) == Some(&b':') {
            let rest = &pat[i + 2..];
            if let Some(end) = rest.windows(2).position(|w| w == b":]") {
                let class = &rest[..end];
                matched |= match class {
                    b"alpha" => c.is_ascii_alphabetic(),
                    b"digit" => c.is_ascii_digit(),
                    b"alnum" => c.is_ascii_alphanumeric(),
                    b"upper" => c.is_ascii_uppercase(),
                    b"lower" => c.is_ascii_lowercase(),
                    b"space" => c.is_ascii_whitespace(),
                    b"blank" => c == b' ' || c == b'\t',
                    b"punct" => c.is_ascii_punctuation(),
                    b"xdigit" => c.is_ascii_hexdigit(),
                    b"cntrl" => c.is_ascii_control(),
                    b"print" => (0x20..0x7f).contains(&c),
                    b"graph" => (0x21..0x7f).contains(&c),
                    _ => false,
                };
                i += 2 + end + 2;
                continue;
            }
        }
        let (lo, next) = if b == b'\\' {
            (*pat.get(i + 1)?, i + 2)
        } else {
            (b, i + 1)
        };
        if pat.get(next) == Some(&b'-') && pat.get(next + 1).is_some_and(|&x| x != b']') {
            let (hi, after) = if pat[next + 1] == b'\\' {
                (*pat.get(next + 2)?, next + 3)
            } else {
                (pat[next + 1], next + 2)
            };
            matched |= lo <= c && c <= hi;
            i = after;
        } else {
            matched |= lo == c;
            i = next;
        }
    }
}

/// Whether `text` matches all of `pat`.
pub fn matches(pat: &[u8], text: &[u8]) -> bool {
    // Iterative matcher with backtracking to the last `*`.
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        let mut advanced = false;
        if p < pat.len() {
            match pat[p] {
                b'*' => {
                    star = Some((p, t));
                    p += 1;
                    continue;
                }
                b'?' => {
                    p += 1;
                    t += 1;
                    advanced = true;
                }
                b'[' => {
                    if let Some((ok, next)) = bracket(pat, p + 1, text[t]) {
                        if ok {
                            p = next;
                            t += 1;
                            advanced = true;
                        }
                    } else if text[t] == b'[' {
                        p += 1;
                        t += 1;
                        advanced = true;
                    }
                }
                b'\\' if p + 1 < pat.len() => {
                    if pat[p + 1] == text[t] {
                        p += 2;
                        t += 1;
                        advanced = true;
                    }
                }
                c => {
                    if c == text[t] {
                        p += 1;
                        t += 1;
                        advanced = true;
                    }
                }
            }
        }
        if !advanced {
            match star {
                Some((sp, st)) => {
                    p = sp + 1;
                    t = st + 1;
                    star = Some((sp, st + 1));
                }
                None => return false,
            }
        }
    }
    pat[p..].iter().all(|&c| c == b'*')
}

/// Expands a file name pattern. Returns the sorted matches, empty when
/// nothing matches.
pub fn glob(pat: &[u8]) -> Vec<Vec<u8>> {
    let absolute = pat.first() == Some(&b'/');
    let comps: Vec<&[u8]> = pat
        .split(|&b| b == b'/')
        .filter(|c| !c.is_empty())
        .collect();
    let mut bases: Vec<Vec<u8>> = vec![if absolute { b"/".to_vec() } else { Vec::new() }];
    for (i, comp) in comps.iter().enumerate() {
        let last = i + 1 == comps.len();
        let mut next = Vec::new();
        for base in &bases {
            if !has_magic(comp) {
                let mut p = base.clone();
                p.extend_from_slice(&unescape(comp));
                if last {
                    if oscall::fs::symlink_metadata(&p[..]).is_ok() {
                        next.push(p);
                    }
                } else {
                    p.push(b'/');
                    next.push(p);
                }
                continue;
            }
            let dir: &[u8] = if base.is_empty() { b"." } else { base };
            let Ok(mut d) = oscall::fs::Dir::open(dir) else {
                continue;
            };
            let mut names = Vec::new();
            while let Ok(Some(e)) = d.next() {
                let name = e.name();
                if name == b"." || name == b".." {
                    continue;
                }
                if name.first() == Some(&b'.') && comp.first() != Some(&b'.') {
                    continue;
                }
                if matches(comp, name) {
                    names.push(name.to_vec());
                }
            }
            names.sort();
            for name in names {
                let mut p = base.clone();
                p.extend_from_slice(&name);
                if !last {
                    if !oscall::fs::metadata(&p[..]).is_ok_and(|m| m.is_dir()) {
                        continue;
                    }
                    p.push(b'/');
                }
                next.push(p);
            }
        }
        bases = next;
        if bases.is_empty() {
            break;
        }
    }
    if pat.ends_with(b"/") {
        for b in &mut bases {
            if !b.ends_with(b"/") {
                b.push(b'/');
            }
        }
    }
    bases.sort();
    bases
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_matching() {
        assert!(matches(b"*.rs", b"main.rs"));
        assert!(!matches(b"*.rs", b"main.c"));
        assert!(matches(b"a?c", b"abc"));
        assert!(matches(b"[a-c]x", b"bx"));
        assert!(!matches(b"[!a-c]x", b"bx"));
        assert!(matches(b"[[:digit:]]*", b"9lives"));
        assert!(matches(b"*", b""));
        assert!(matches(b"a*b*c", b"aXXbYYc"));
        assert!(!matches(b"a*b*c", b"aXXbYY"));
        assert!(matches(b"\\*", b"*"));
        assert!(!matches(b"\\*", b"x"));
        assert!(matches(b"[x", b"[x"));
    }

    #[test]
    fn magic_and_escape() {
        assert!(has_magic(b"a*"));
        assert!(!has_magic(b"a\\*"));
        let mut e = Vec::new();
        escape(b"a*b", &mut e);
        assert_eq!(e, b"a\\*b");
        assert_eq!(unescape(&e), b"a*b");
    }
}
