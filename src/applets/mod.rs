//! Fallback utilities built into azsh, busybox style.
//!
//! They run only when a command is not found in `PATH` (`@/bin` included),
//! so a host without coreutils, or a machine where `/pkg/main` is not
//! mounted, still has the basics. They are also run directly when azsh is
//! started under one of their names (a link `ls -> azsh`), or with
//! `azsh --applet NAME ARGS...`.
//!
//! Each takes its whole `argv` and returns its exit status; they write to
//! descriptors 1 and 2, so a redirection of the shell applies to them.

mod fs;
mod ls;
mod text;

use crate::sys;

/// An applet: `argv` (name included) to exit status.
pub type Applet = fn(&[Vec<u8>]) -> i32;

const LIST: &[(&str, Applet)] = &[
    ("basename", text::basename),
    ("cat", text::cat),
    ("cp", fs::cp),
    ("dirname", text::dirname),
    ("head", text::head),
    ("ln", fs::ln),
    ("ls", ls::ls),
    ("mkdir", fs::mkdir),
    ("mv", fs::mv),
    ("rm", fs::rm),
    ("rmdir", fs::rmdir),
    ("sleep", text::sleep),
    ("touch", fs::touch),
    ("wc", text::wc),
];

/// The applet called `name`.
pub fn find(name: &[u8]) -> Option<Applet> {
    LIST.iter()
        .find(|(n, _)| n.as_bytes() == name)
        .map(|(_, f)| *f)
}

/// The names of all applets.
pub fn names() -> impl Iterator<Item = &'static str> {
    LIST.iter().map(|(n, _)| *n)
}

/// Writes `name: msg` to standard error.
fn err(name: &str, msg: impl AsRef<str>) {
    let line = format!("{name}: {}\n", msg.as_ref());
    let _ = sys::write_all(2, line.as_bytes());
}

/// Reports a failed operation on `path`.
fn fail(name: &str, path: &[u8], e: sys::Error) {
    err(
        name,
        format!("{}: {}", String::from_utf8_lossy(path), sys::strerror(e)),
    );
}

/// Splits `argv[1..]` into single-letter flags and operands, up to `--`.
/// Returns `None` (after reporting it) on a flag not in `allowed`.
fn parse_flags(name: &str, argv: &[Vec<u8>], allowed: &[u8]) -> Option<(Vec<u8>, Vec<Vec<u8>>)> {
    let mut flags = Vec::new();
    let mut ops = Vec::new();
    let mut only_ops = false;
    for a in &argv[1..] {
        if only_ops || a.len() < 2 || a[0] != b'-' {
            ops.push(a.clone());
        } else if a == b"--" {
            only_ops = true;
        } else {
            for &c in &a[1..] {
                if !allowed.contains(&c) {
                    err(name, format!("invalid option -- '{}'", c as char));
                    return None;
                }
                flags.push(c);
            }
        }
    }
    Some((flags, ops))
}

/// Joins a directory and a name.
fn join(dir: &[u8], name: &[u8]) -> Vec<u8> {
    let mut p = dir.to_vec();
    if !p.ends_with(b"/") {
        p.push(b'/');
    }
    p.extend_from_slice(name);
    p
}

/// The last component of a path.
fn base(path: &[u8]) -> &[u8] {
    let mut p = path;
    while p.len() > 1 && p.ends_with(b"/") {
        p = &p[..p.len() - 1];
    }
    if p == b"/" {
        return p;
    }
    p.rsplit(|&b| b == b'/').next().unwrap_or(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry() {
        assert!(find(b"ls").is_some());
        assert!(find(b"nope").is_none());
        let mut n: Vec<_> = names().collect();
        let sorted = {
            let mut s = n.clone();
            s.sort();
            s
        };
        assert_eq!(n, sorted, "keep LIST sorted");
        n.dedup();
        assert_eq!(n.len(), LIST.len());
    }

    #[test]
    fn paths() {
        assert_eq!(base(b"/a/b/"), b"b");
        assert_eq!(base(b"/"), b"/");
        assert_eq!(join(b"a/", b"b"), b"a/b");
    }
}
