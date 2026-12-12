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

// ---- chmod ------------------------------------------------------------------------

/// The process's umask (read without changing it).
fn umask() -> u32 {
    // SAFETY: umask takes a mode and returns the previous one.
    let old = unsafe { oscall::raw::linux::syscall!(UMASK, 0o022usize) }.unwrap_or(0o022);
    // SAFETY: as above; restores the mask.
    let _ = unsafe { oscall::raw::linux::syscall!(UMASK, old) };
    old as u32 & 0o777
}

/// Applies a mode (`755`, `u+x,go-w`, `a=r`, `g=u`...) to `old`. `None`
/// when it is invalid.
pub(super) fn apply_mode(spec: &[u8], old: u32, is_dir: bool) -> Option<u32> {
    if !spec.is_empty() && spec.iter().all(|b| (b'0'..=b'7').contains(b)) {
        let v = u32::from_str_radix(std::str::from_utf8(spec).ok()?, 8).ok()?;
        if v > 0o7777 {
            return None;
        }
        // As GNU: up to 4 digits; fewer than 5 keep the directory's
        // set-id bits.
        let keep = if is_dir && spec.len() < 5 {
            old & 0o6000
        } else {
            0
        };
        return Some(v | keep);
    }
    let mut mode = old & 0o7777;
    for clause in spec.split(|&b| b == b',') {
        let mut i = 0;
        let mut who = 0u32;
        while i < clause.len() && b"ugoa".contains(&clause[i]) {
            who |= match clause[i] {
                b'u' => 0o4700,
                b'g' => 0o2070,
                b'o' => 0o1007,
                _ => 0o7777,
            };
            i += 1;
        }
        let masked = who == 0;
        if masked {
            who = 0o7777;
        }
        if i >= clause.len() {
            return None;
        }
        while i < clause.len() {
            let op = clause[i];
            if !b"+-=".contains(&op) {
                return None;
            }
            i += 1;
            let mut bits = 0u32;
            while i < clause.len() && !b"+-=".contains(&clause[i]) {
                bits |= match clause[i] {
                    b'r' => 0o444,
                    b'w' => 0o222,
                    b'x' => 0o111,
                    b'X' if is_dir || mode & 0o111 != 0 => 0o111,
                    b'X' => 0,
                    b's' => 0o6000,
                    b't' => 0o1000,
                    // Copy another class's bits.
                    c @ (b'u' | b'g' | b'o') => {
                        let (shift, src) = match c {
                            b'u' => (6, (mode >> 6) & 7),
                            b'g' => (3, (mode >> 3) & 7),
                            _ => (0, mode & 7),
                        };
                        let _ = shift;
                        src * 0o111
                    }
                    _ => return None,
                };
                i += 1;
            }
            let mut eff = bits & who;
            if masked {
                eff &= !umask() | 0o7000;
            }
            match op {
                b'+' => mode |= eff,
                b'-' => mode &= !eff,
                _ => {
                    // `=` clears the class's bits (set-id kept on
                    // directories unless given).
                    let mut clear = who & 0o777;
                    if !is_dir {
                        clear |= who & 0o7000;
                    }
                    mode = (mode & !clear) | eff;
                }
            }
        }
    }
    Some(mode)
}

fn chmod_one(path: &[u8], spec: &[u8], recursive: bool) -> i32 {
    let m = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) => {
            err(
                "chmod",
                format!(
                    "cannot access '{}': {}",
                    String::from_utf8_lossy(path),
                    sys::strerror(e)
                ),
            );
            return 1;
        }
    };
    use oscall::fs::unix::MetadataExt;
    let Some(mode) = apply_mode(spec, m.raw_mode() & 0o7777, m.is_dir()) else {
        err(
            "chmod",
            format!("invalid mode: '{}'", String::from_utf8_lossy(spec)),
        );
        return 1;
    };
    let mut status = 0;
    if let Err(e) = fs::set_permissions(path, fs::Permissions::from_mode(mode)) {
        err(
            "chmod",
            format!(
                "changing permissions of '{}': {}",
                String::from_utf8_lossy(path),
                sys::strerror(e)
            ),
        );
        status = 1;
    }
    if recursive
        && m.is_dir()
        && let Ok(mut d) = fs::Dir::open(path)
    {
        let mut names = Vec::new();
        while let Ok(Some(e)) = d.next() {
            let n = e.name();
            if n != b"." && n != b".." {
                names.push(n.to_vec());
            }
        }
        for n in names {
            let p = join(path, &n);
            if fs::symlink_metadata(&p[..]).is_ok_and(|m| m.is_symlink()) {
                continue;
            }
            status |= chmod_one(&p, spec, true);
        }
    }
    status
}

/// `chmod [-R] MODE FILE...`
pub fn chmod(argv: &[Vec<u8>]) -> i32 {
    let mut recursive = false;
    let mut rest = Vec::new();
    for a in &argv[1..] {
        match a.as_slice() {
            b"-R" | b"--recursive" => recursive = true,
            b"-f" | b"-v" | b"-c" => {}
            _ => rest.push(a.clone()),
        }
    }
    if rest.len() < 2 {
        err("chmod", "missing operand");
        return 1;
    }
    let spec = rest.remove(0);
    if apply_mode(&spec, 0, false).is_none() {
        err(
            "chmod",
            format!("invalid mode: '{}'", String::from_utf8_lossy(&spec)),
        );
        let _ = sys::write_all(2, b"Try 'chmod --help' for more information.\n");
        return 1;
    }
    let mut status = 0;
    for p in rest {
        status |= chmod_one(&p, &spec, recursive);
    }
    status
}

// ---- readlink, realpath -----------------------------------------------------------

/// How much of a path must exist to canonicalize it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Need {
    /// Every component (`-e`).
    All,
    /// All but the last (`-f`, realpath's default).
    Parent,
    /// None (`-m`).
    Nothing,
}

/// The absolute path of `path` without `.`, `..` and (with `follow`)
/// symbolic links.
fn canonical(path: &[u8], need: Need, follow: bool) -> Result<Vec<u8>, sys::Error> {
    let mut cur: Vec<Vec<u8>> = Vec::new();
    let mut todo: Vec<Vec<u8>> = Vec::new();
    let push_parts = |todo: &mut Vec<Vec<u8>>, p: &[u8]| {
        let parts: Vec<Vec<u8>> = p
            .split(|&b| b == b'/')
            .filter(|c| !c.is_empty())
            .map(<[u8]>::to_vec)
            .collect();
        for c in parts.into_iter().rev() {
            todo.push(c);
        }
    };
    if !path.starts_with(b"/") {
        let cwd = sys::getcwd()?;
        for c in cwd.split(|&b| b == b'/').filter(|c| !c.is_empty()) {
            cur.push(c.to_vec());
        }
    }
    push_parts(&mut todo, path);
    let mut links = 0;
    let render = |cur: &[Vec<u8>]| {
        let mut s = Vec::new();
        for c in cur {
            s.push(b'/');
            s.extend_from_slice(c);
        }
        if s.is_empty() {
            s.push(b'/');
        }
        s
    };
    let mut missing = false;
    while let Some(c) = todo.pop() {
        if c == b"." {
            continue;
        }
        if c == b".." {
            cur.pop();
            continue;
        }
        cur.push(c);
        if missing {
            continue;
        }
        let p = render(&cur);
        let last = todo.is_empty();
        match fs::symlink_metadata(&p[..]) {
            Ok(m) if m.is_symlink() && follow => {
                links += 1;
                if links > 40 {
                    return Err(sys::Error::from_raw_os_error(40));
                }
                let t = fs::read_link_vec(&p[..])?;
                cur.pop();
                if t.starts_with(b"/") {
                    cur.clear();
                }
                push_parts(&mut todo, &t);
            }
            Ok(m) => {
                if !last && !m.is_dir() && need != Need::Nothing {
                    return Err(sys::Error::from_raw_os_error(20));
                }
            }
            Err(e) => {
                if need == Need::All || (need == Need::Parent && !last) {
                    return Err(e);
                }
                missing = true;
            }
        }
    }
    Ok(render(&cur))
}

/// `readlink [-f|-e|-m] [-n] FILE...`
pub fn readlink(argv: &[Vec<u8>]) -> i32 {
    let Some((flags, ops)) = parse_flags("readlink", argv, b"femnqsvz") else {
        return 1;
    };
    let need = if flags.contains(&b'e') {
        Some(Need::All)
    } else if flags.contains(&b'm') {
        Some(Need::Nothing)
    } else if flags.contains(&b'f') {
        Some(Need::Parent)
    } else {
        None
    };
    if !need_operands("readlink", &ops, 1) {
        return 1;
    }
    let mut status = 0;
    let mut out = Vec::new();
    for p in &ops {
        let r = match need {
            Some(n) => canonical(p, n, true),
            None => fs::read_link_vec(&p[..]),
        };
        match r {
            Ok(t) => {
                out.extend_from_slice(&t);
                if !(flags.contains(&b'n') && ops.len() == 1) {
                    out.push(if flags.contains(&b'z') { 0 } else { b'\n' });
                }
            }
            Err(e) => {
                status = 1;
                if flags.contains(&b'v') {
                    fail("readlink", p, e);
                }
            }
        }
    }
    let _ = sys::write_all(1, &out);
    status
}

/// `realpath [-e|-m] [-s] [-q] FILE...`
pub fn realpath(argv: &[Vec<u8>]) -> i32 {
    let Some((flags, ops)) = parse_flags("realpath", argv, b"emsqLPz") else {
        return 1;
    };
    let need = if flags.contains(&b'e') {
        Need::All
    } else if flags.contains(&b'm') {
        Need::Nothing
    } else {
        Need::Parent
    };
    if !need_operands("realpath", &ops, 1) {
        return 1;
    }
    let mut status = 0;
    let mut out = Vec::new();
    for p in &ops {
        match canonical(p, need, !flags.contains(&b's')) {
            Ok(t) => {
                out.extend_from_slice(&t);
                out.push(if flags.contains(&b'z') { 0 } else { b'\n' });
            }
            Err(e) => {
                status = 1;
                if !flags.contains(&b'q') {
                    fail("realpath", p, e);
                }
            }
        }
    }
    let _ = sys::write_all(1, &out);
    status
}

// ---- stat -------------------------------------------------------------------------

/// `YYYY-MM-DD HH:MM:SS.NNNNNNNNN +ZZZZ` in local time.
fn stat_time(secs: i64, nanos: i64) -> String {
    let tm = crate::tz::localtime(secs, super::getenv(b"TZ").as_deref());
    let s = crate::tz::strftime(b"%Y-%m-%d %H:%M:%S", &tm);
    let z = crate::tz::strftime(b"%z", &tm);
    format!(
        "{}.{nanos:09} {}",
        String::from_utf8_lossy(&s),
        String::from_utf8_lossy(&z)
    )
}

/// The `%F` text of a file type.
fn type_name(m: &std::fs::Metadata) -> &'static str {
    use std::os::unix::fs::FileTypeExt;
    let t = m.file_type();
    if t.is_dir() {
        "directory"
    } else if t.is_symlink() {
        "symbolic link"
    } else if t.is_fifo() {
        "fifo"
    } else if t.is_socket() {
        "socket"
    } else if t.is_block_device() {
        "block special file"
    } else if t.is_char_device() {
        "character special file"
    } else if m.len() == 0 {
        "regular empty file"
    } else {
        "regular file"
    }
}

fn stat_format(fmt: &[u8], path: &[u8], m: &std::fs::Metadata, escapes: bool) -> Vec<u8> {
    use std::os::unix::fs::MetadataExt;
    let mut out = Vec::new();
    let mut i = 0;
    let user = |id: u32, file: &str| {
        std::fs::read(file)
            .ok()
            .and_then(|d| {
                d.split(|&b| b == b'\n').find_map(|l| {
                    let f: Vec<&[u8]> = l.split(|&b| b == b':').collect();
                    (f.len() > 2 && f[2] == id.to_string().as_bytes()).then(|| f[0].to_vec())
                })
            })
            .unwrap_or_else(|| b"UNKNOWN".to_vec())
    };
    while i < fmt.len() {
        let c = fmt[i];
        i += 1;
        if escapes && c == b'\\' && i < fmt.len() {
            let e = fmt[i];
            i += 1;
            let v = match e {
                b'n' => b'\n',
                b't' => b'\t',
                b'\\' => b'\\',
                b'"' => b'"',
                b'a' => 7,
                b'r' => b'\r',
                other => {
                    out.push(b'\\');
                    other
                }
            };
            out.push(v);
            continue;
        }
        if c != b'%' || i >= fmt.len() {
            out.push(c);
            continue;
        }
        let d = fmt[i];
        i += 1;
        let mode = m.mode();
        let s: Vec<u8> = match d {
            b'%' => b"%".to_vec(),
            b'n' => path.to_vec(),
            b'N' => {
                let mut v = format!("'{}'", String::from_utf8_lossy(path)).into_bytes();
                if m.file_type().is_symlink()
                    && let Ok(t) = fs::read_link_vec(path)
                {
                    v.extend_from_slice(
                        format!(" -> '{}'", String::from_utf8_lossy(&t)).as_bytes(),
                    );
                }
                v
            }
            b's' => m.len().to_string().into_bytes(),
            b'a' => format!("{:o}", mode & 0o7777).into_bytes(),
            b'A' => super::ls::mode_string_raw(mode, type_char(m)).into_bytes(),
            b'f' => format!("{mode:x}").into_bytes(),
            b'F' => type_name(m).as_bytes().to_vec(),
            b'h' => m.nlink().to_string().into_bytes(),
            b'i' => m.ino().to_string().into_bytes(),
            b'u' => m.uid().to_string().into_bytes(),
            b'g' => m.gid().to_string().into_bytes(),
            b'U' => user(m.uid(), "/etc/passwd"),
            b'G' => user(m.gid(), "/etc/group"),
            b'b' => m.blocks().to_string().into_bytes(),
            b'B' => b"512".to_vec(),
            b'o' => m.blksize().to_string().into_bytes(),
            b'd' => m.dev().to_string().into_bytes(),
            b'D' => format!("{:x}", m.dev()).into_bytes(),
            b't' => format!("{:x}", fs::unix::device_major(m.rdev())).into_bytes(),
            b'T' => format!("{:x}", fs::unix::device_minor(m.rdev())).into_bytes(),
            b'x' => stat_time(m.atime(), m.atime_nsec()).into_bytes(),
            b'y' => stat_time(m.mtime(), m.mtime_nsec()).into_bytes(),
            b'z' => stat_time(m.ctime(), m.ctime_nsec()).into_bytes(),
            b'w' => b"-".to_vec(),
            b'X' => m.atime().to_string().into_bytes(),
            b'Y' => m.mtime().to_string().into_bytes(),
            b'Z' => m.ctime().to_string().into_bytes(),
            b'W' => b"0".to_vec(),
            other => vec![b'?', other],
        };
        out.extend_from_slice(&s);
    }
    out
}

fn type_char(m: &std::fs::Metadata) -> char {
    use std::os::unix::fs::FileTypeExt;
    let t = m.file_type();
    if t.is_dir() {
        'd'
    } else if t.is_symlink() {
        'l'
    } else if t.is_block_device() {
        'b'
    } else if t.is_char_device() {
        'c'
    } else if t.is_fifo() {
        'p'
    } else if t.is_socket() {
        's'
    } else {
        '-'
    }
}

/// `stat [-L] [-c FORMAT | --printf FORMAT] FILE...`
pub fn stat(argv: &[Vec<u8>]) -> i32 {
    let mut deref = false;
    let mut fmt: Option<(Vec<u8>, bool)> = None;
    let mut files = Vec::new();
    let mut i = 1;
    while let Some(a) = argv.get(i) {
        match a.as_slice() {
            b"-L" | b"--dereference" => deref = true,
            b"-c" | b"--format" | b"--printf" => {
                i += 1;
                let Some(f) = argv.get(i) else {
                    err("stat", "option requires an argument -- 'c'");
                    return 1;
                };
                fmt = Some((f.clone(), a == b"--printf"));
            }
            _ if a.starts_with(b"--format=") => fmt = Some((a[9..].to_vec(), false)),
            _ if a.starts_with(b"--printf=") => fmt = Some((a[9..].to_vec(), true)),
            _ if a.starts_with(b"-c") && a.len() > 2 => fmt = Some((a[2..].to_vec(), false)),
            _ => files.push(a.clone()),
        }
        i += 1;
    }
    if !need_operands("stat", &files, 1) {
        return 1;
    }
    let mut status = 0;
    let mut out = Vec::new();
    for p in &files {
        let os = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(p);
        let r = if deref {
            std::fs::metadata(os)
        } else {
            std::fs::symlink_metadata(os)
        };
        let m = match r {
            Ok(m) => m,
            Err(e) => {
                let e = sys::Error::from_raw_os_error(e.raw_os_error().unwrap_or(0));
                err(
                    "stat",
                    format!(
                        "cannot statx '{}': {}",
                        String::from_utf8_lossy(p),
                        sys::strerror(e)
                    ),
                );
                status = 1;
                continue;
            }
        };
        match &fmt {
            Some((f, printf)) => {
                out.extend_from_slice(&stat_format(f, p, &m, *printf));
                if !printf {
                    out.push(b'\n');
                }
            }
            None => {
                let f = b"  File: %N\n  Size: %-10s\tBlocks: %-10b IO Block: %-6o %F\n\
Device: %Hd,%Ld\tInode: %-11i Links: %h\n\
Access: (%04a/%A)  Uid: (%5u/%8U)   Gid: (%5g/%8G)\n\
Access: %x\nModify: %y\nChange: %z\n Birth: %w\n";
                out.extend_from_slice(&stat_default(f, p, &m));
            }
        }
    }
    let _ = sys::write_all(1, &out);
    status
}

/// The default `stat` report: [`stat_format`] plus the padding and
/// device split it uses.
fn stat_default(f: &[u8], p: &[u8], m: &std::fs::Metadata) -> Vec<u8> {
    use std::os::unix::fs::MetadataExt;
    let text = String::from_utf8_lossy(f).into_owned();
    let pad = |w: usize, left: bool, v: String, zero: bool| {
        if left {
            format!("{v:<w$}")
        } else if zero {
            format!("{v:0>w$}")
        } else {
            format!("{v:>w$}")
        }
    };
    let field = |c: u8| String::from_utf8_lossy(&stat_format(&[b'%', c], p, m, false)).into_owned();
    let mut out = String::new();
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'%' {
            let ch = text[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        i += 1;
        let left = b[i] == b'-';
        if left {
            i += 1;
        }
        let zero = b[i] == b'0';
        let start = i;
        while b[i].is_ascii_digit() {
            i += 1;
        }
        let w: usize = text[start..i].parse().unwrap_or(0);
        let c = b[i];
        i += 1;
        let v = match c {
            b'H' => {
                i += 1;
                fs::unix::device_major(m.dev()).to_string()
            }
            b'L' => {
                i += 1;
                fs::unix::device_minor(m.dev()).to_string()
            }
            c => field(c),
        };
        out.push_str(&pad(w, left, v, zero));
    }
    out.into_bytes()
}

// ---- mktemp -----------------------------------------------------------------------

/// `mktemp [-d] [-u] [-q] [-p DIR | -t] [TEMPLATE]`
pub fn mktemp(argv: &[Vec<u8>]) -> i32 {
    let mut dir_mode = false;
    let mut dry = false;
    let mut quiet = false;
    let mut tmpdir: Option<Vec<u8>> = None;
    let mut use_tmpdir = false;
    let mut template: Option<Vec<u8>> = None;
    let mut i = 1;
    while let Some(a) = argv.get(i) {
        match a.as_slice() {
            b"-p" | b"--tmpdir" => {
                i += 1;
                tmpdir = argv.get(i).cloned();
                use_tmpdir = true;
            }
            _ if a.starts_with(b"--tmpdir=") => {
                tmpdir = Some(a[9..].to_vec());
                use_tmpdir = true;
            }
            _ if a.starts_with(b"-") && a.len() > 1 => {
                for &c in &a[1..] {
                    match c {
                        b'd' => dir_mode = true,
                        b'u' => dry = true,
                        b'q' => quiet = true,
                        b't' => use_tmpdir = true,
                        _ => {
                            err("mktemp", format!("invalid option -- '{}'", c as char));
                            return 1;
                        }
                    }
                }
            }
            _ => template = Some(a.clone()),
        }
        i += 1;
    }
    let explicit = template.is_some();
    let template = template.unwrap_or_else(|| b"tmp.XXXXXXXXXX".to_vec());
    let xs = template.iter().rev().take_while(|&&b| b == b'X').count();
    if xs < 3 {
        if !quiet {
            err(
                "mktemp",
                format!(
                    "too few X's in template '{}'",
                    String::from_utf8_lossy(&template)
                ),
            );
        }
        return 1;
    }
    let base_dir = if use_tmpdir || !explicit {
        let d = tmpdir
            .filter(|d| !d.is_empty())
            .or_else(|| super::getenv(b"TMPDIR").filter(|d| !d.is_empty()))
            .unwrap_or_else(|| b"/tmp".to_vec());
        Some(d)
    } else {
        None
    };
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    for _ in 0..100 {
        let mut name = template.clone();
        let n = name.len();
        let mut r = [0u8; 32];
        let _ = oscall::rand::fill(&mut r);
        for (k, b) in name[n - xs..].iter_mut().enumerate() {
            *b = CHARS[usize::from(r[k % 32]) % CHARS.len()];
        }
        let path = match &base_dir {
            Some(d) => join(d, &name),
            None => name,
        };
        if dry {
            if fs::symlink_metadata(&path[..]).is_ok() {
                continue;
            }
        } else if dir_mode {
            match fs::create_dir_with_mode(&path[..], 0o700) {
                Ok(()) => {}
                Err(e) if e.raw_os_error() == 17 => continue,
                Err(e) => {
                    if !quiet {
                        fail("mktemp", &path, e);
                    }
                    return 1;
                }
            }
        } else {
            let o = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600);
            match fs::open(&path[..], &o) {
                Ok(h) => drop(h),
                Err(e) if e.raw_os_error() == 17 => continue,
                Err(e) => {
                    if !quiet {
                        err(
                            "mktemp",
                            format!(
                                "failed to create file via template '{}': {}",
                                String::from_utf8_lossy(&template),
                                sys::strerror(e)
                            ),
                        );
                    }
                    return 1;
                }
            }
        }
        let mut out = path;
        out.push(b'\n');
        let _ = sys::write_all(1, &out);
        return 0;
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes() {
        assert_eq!(apply_mode(b"640", 0o777, false), Some(0o640));
        assert_eq!(apply_mode(b"u+x,g-r", 0o640, false), Some(0o700));
        assert_eq!(apply_mode(b"a=r", 0o700, false), Some(0o444));
        assert_eq!(apply_mode(b"go=", 0o555, false), Some(0o500));
        assert_eq!(apply_mode(b"u=rwx,g=u", 0o500, false), Some(0o770));
        assert_eq!(apply_mode(b"u+s,o+t", 0o770, false), Some(0o5770));
        assert_eq!(apply_mode(b"999", 0, false), None);
        assert_eq!(apply_mode(b"u", 0, false), None);
    }
}
