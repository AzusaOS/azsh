//! Applets that change files: mkdir, rmdir, rm, cp, mv, ln, touch.

use super::{base, err, fail, join, parse_flags};
use crate::sys;
use oscall::fs;

fn need_operands(name: &str, ops: &[Vec<u8>], n: usize) -> bool {
    if ops.len() < n {
        err(name, "missing operand");
        return false;
    }
    true
}

pub fn mkdir(argv: &[Vec<u8>]) -> i32 {
    let Some((flags, ops)) = parse_flags("mkdir", argv, b"p") else {
        return 1;
    };
    if !need_operands("mkdir", &ops, 1) {
        return 1;
    }
    let parents = flags.contains(&b'p');
    let mut status = 0;
    for d in ops {
        if parents {
            let mut cur = Vec::new();
            for (i, comp) in d.split(|&b| b == b'/').enumerate() {
                if i > 0 {
                    cur.push(b'/');
                }
                cur.extend_from_slice(comp);
                if comp.is_empty() || fs::metadata(&cur[..]).is_ok_and(|m| m.is_dir()) {
                    continue;
                }
                if let Err(e) = fs::create_dir(&cur[..]) {
                    fail("mkdir", &cur, e);
                    status = 1;
                    break;
                }
            }
        } else if let Err(e) = fs::create_dir(&d[..]) {
            fail("mkdir", &d, e);
            status = 1;
        }
    }
    status
}

pub fn rmdir(argv: &[Vec<u8>]) -> i32 {
    let Some((_, ops)) = parse_flags("rmdir", argv, b"") else {
        return 1;
    };
    if !need_operands("rmdir", &ops, 1) {
        return 1;
    }
    let mut status = 0;
    for d in ops {
        if let Err(e) = fs::remove_dir(&d[..]) {
            fail("rmdir", &d, e);
            status = 1;
        }
    }
    status
}

fn remove_tree(path: &[u8]) -> Result<(), (Vec<u8>, sys::Error)> {
    let meta = fs::symlink_metadata(path).map_err(|e| (path.to_vec(), e))?;
    if meta.is_dir() {
        let mut names = Vec::new();
        {
            let mut d = fs::Dir::open(path).map_err(|e| (path.to_vec(), e))?;
            while let Some(e) = d.next().map_err(|e| (path.to_vec(), e))? {
                if e.name() != b"." && e.name() != b".." {
                    names.push(e.name().to_vec());
                }
            }
        }
        for n in names {
            remove_tree(&join(path, &n))?;
        }
        fs::remove_dir(path).map_err(|e| (path.to_vec(), e))
    } else {
        fs::remove_file(path).map_err(|e| (path.to_vec(), e))
    }
}

pub fn rm(argv: &[Vec<u8>]) -> i32 {
    let Some((flags, ops)) = parse_flags("rm", argv, b"rRfdv") else {
        return 1;
    };
    let force = flags.contains(&b'f');
    let recursive = flags.contains(&b'r') || flags.contains(&b'R');
    if ops.is_empty() && !force {
        err("rm", "missing operand");
        return 1;
    }
    let mut status = 0;
    for p in ops {
        let meta = match fs::symlink_metadata(&p[..]) {
            Ok(m) => m,
            Err(e) => {
                if !force {
                    fail("rm", &p, e);
                    status = 1;
                }
                continue;
            }
        };
        let r = if meta.is_dir() {
            if recursive {
                remove_tree(&p)
            } else if flags.contains(&b'd') {
                fs::remove_dir(&p[..]).map_err(|e| (p.clone(), e))
            } else {
                err(
                    "rm",
                    format!(
                        "cannot remove '{}': Is a directory",
                        String::from_utf8_lossy(&p)
                    ),
                );
                status = 1;
                continue;
            }
        } else {
            fs::remove_file(&p[..]).map_err(|e| (p.clone(), e))
        };
        if let Err((path, e)) = r {
            fail("rm", &path, e);
            status = 1;
        }
    }
    status
}

/// The destination of `src` given `dst`: inside it when it is a directory.
fn target(src: &[u8], dst: &[u8]) -> Vec<u8> {
    if fs::metadata(dst).is_ok_and(|m| m.is_dir()) {
        join(dst, base(src))
    } else {
        dst.to_vec()
    }
}

fn copy_tree(src: &[u8], dst: &[u8], recursive: bool) -> Result<(), (Vec<u8>, sys::Error)> {
    let meta = fs::metadata(src).map_err(|e| (src.to_vec(), e))?;
    if meta.is_dir() {
        if !recursive {
            return Err((
                src.to_vec(),
                sys::Error::from_raw_os_error(oscall::raw::linux::errno::EISDIR),
            ));
        }
        if fs::metadata(dst).is_err() {
            fs::create_dir(dst).map_err(|e| (dst.to_vec(), e))?;
        }
        let mut names = Vec::new();
        {
            let mut d = fs::Dir::open(src).map_err(|e| (src.to_vec(), e))?;
            while let Some(e) = d.next().map_err(|e| (src.to_vec(), e))? {
                if e.name() != b"." && e.name() != b".." {
                    names.push(e.name().to_vec());
                }
            }
        }
        for n in names {
            copy_tree(&join(src, &n), &join(dst, &n), true)?;
        }
        Ok(())
    } else {
        fs::copy(src, dst).map(drop).map_err(|e| (dst.to_vec(), e))
    }
}

/// `SRC... DST`: the pairs to act on, or `None` after reporting misuse.
fn pairs(name: &str, ops: &[Vec<u8>]) -> Option<Vec<(Vec<u8>, Vec<u8>)>> {
    if !need_operands(name, ops, 2) {
        return None;
    }
    let (dst, srcs) = ops.split_last()?;
    if srcs.len() > 1 && !fs::metadata(&dst[..]).is_ok_and(|m| m.is_dir()) {
        err(
            name,
            format!(
                "target '{}' is not a directory",
                String::from_utf8_lossy(dst)
            ),
        );
        return None;
    }
    Some(srcs.iter().map(|s| (s.clone(), target(s, dst))).collect())
}

pub fn cp(argv: &[Vec<u8>]) -> i32 {
    let Some((flags, ops)) = parse_flags("cp", argv, b"rRfpa") else {
        return 1;
    };
    let recursive = flags.iter().any(|f| matches!(f, b'r' | b'R' | b'a'));
    let Some(list) = pairs("cp", &ops) else {
        return 1;
    };
    let mut status = 0;
    for (s, d) in list {
        if let Err((p, e)) = copy_tree(&s, &d, recursive) {
            if e.raw_os_error() == oscall::raw::linux::errno::EISDIR && p == s {
                err(
                    "cp",
                    format!(
                        "-r not specified; omitting directory '{}'",
                        String::from_utf8_lossy(&s)
                    ),
                );
            } else {
                fail("cp", &p, e);
            }
            status = 1;
        }
    }
    status
}

pub fn mv(argv: &[Vec<u8>]) -> i32 {
    let Some((_, ops)) = parse_flags("mv", argv, b"f") else {
        return 1;
    };
    let Some(list) = pairs("mv", &ops) else {
        return 1;
    };
    let mut status = 0;
    for (s, d) in list {
        match fs::rename(&s[..], &d[..]) {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == oscall::raw::linux::errno::EXDEV => {
                let r = copy_tree(&s, &d, true).and_then(|()| remove_tree(&s));
                if let Err((p, e)) = r {
                    fail("mv", &p, e);
                    status = 1;
                }
            }
            Err(e) => {
                fail("mv", &s, e);
                status = 1;
            }
        }
    }
    status
}

pub fn ln(argv: &[Vec<u8>]) -> i32 {
    let Some((flags, ops)) = parse_flags("ln", argv, b"sfn") else {
        return 1;
    };
    let symbolic = flags.contains(&b's');
    let force = flags.contains(&b'f');
    let list = if ops.len() == 1 {
        vec![(ops[0].clone(), base(&ops[0]).to_vec())]
    } else {
        let Some(l) = pairs("ln", &ops) else { return 1 };
        l
    };
    let mut status = 0;
    for (s, d) in list {
        if force {
            let _ = fs::remove_file(&d[..]);
        }
        let r = if symbolic {
            fs::symlink(&s[..], &d[..])
        } else {
            fs::hard_link(&s[..], &d[..])
        };
        if let Err(e) = r {
            fail("ln", &d, e);
            status = 1;
        }
    }
    status
}

pub fn touch(argv: &[Vec<u8>]) -> i32 {
    let Some((flags, ops)) = parse_flags("touch", argv, b"c") else {
        return 1;
    };
    if !need_operands("touch", &ops, 1) {
        return 1;
    }
    let mut status = 0;
    for p in ops {
        if fs::metadata(&p[..]).is_err() {
            if flags.contains(&b'c') {
                continue;
            }
            match sys::open(&p, sys::OpenMode::Append) {
                Ok(fd) => sys::close(fd),
                Err(e) => {
                    fail("touch", &p, e);
                    status = 1;
                }
            }
            continue;
        }
        let now = match oscall::time::now() {
            Ok(t) => t,
            Err(e) => {
                fail("touch", &p, e);
                status = 1;
                continue;
            }
        };
        let times = fs::FileTimes::new().accessed(now).modified(now);
        if let Err(e) = fs::set_times(&p[..], times) {
            fail("touch", &p, e);
            status = 1;
        }
    }
    status
}
