//! Applets that change files: mkdir, rmdir, rm, cp, mv, ln, touch, chmod,
//! and readlink, realpath, stat, mktemp.

use super::HasArg::{No, Optional, Yes};
use super::{LongOpt, ask, base, err, fail, getopt, join, parse_flags, qf, quote, usage_hint};
use crate::sys;
use oscall::fs;
use oscall::fs::unix::MetadataExt as _;

const ENOENT: i32 = 2;
const EEXIST: i32 = 17;
const EXDEV: i32 = 18;
const ENOTDIR: i32 = 20;
const EISDIR: i32 = 21;
const ENOTEMPTY: i32 = 39;

fn errno(n: i32) -> sys::Error {
    sys::Error::from_raw_os_error(n)
}

/// Reports a usage error (with GNU's hint line); returns 1.
fn usage(name: &str, msg: impl AsRef<str>) -> i32 {
    err(name, msg);
    usage_hint(name);
    1
}

/// Writes `line` and a newline to standard output (verbose reports).
fn say(line: &str) {
    let _ = sys::write_all(1, format!("{line}\n").as_bytes());
}

/// Handles `--help` and `--version` (options `h` and `V`).
fn help_or_version(name: &str, opts: &[(u8, Option<Vec<u8>>)], usage: &str) -> Option<i32> {
    if opts.iter().any(|o| o.0 == b'h') {
        return Some(super::help(name, usage));
    }
    if opts.iter().any(|o| o.0 == b'V') {
        return Some(super::version(name));
    }
    None
}

/// The process's umask (read without changing it).
fn umask() -> u32 {
    // SAFETY: umask takes a mode and returns the previous one.
    let old = unsafe { oscall::raw::linux::syscall!(UMASK, 0o022usize) }.unwrap_or(0o022);
    // SAFETY: as above; restores the mask.
    let _ = unsafe { oscall::raw::linux::syscall!(UMASK, old) };
    old as u32 & 0o777
}

/// `path` without its trailing slashes (`/` kept).
fn trim_slashes(path: &[u8]) -> &[u8] {
    let mut p = path;
    while p.len() > 1 && p.ends_with(b"/") {
        p = &p[..p.len() - 1];
    }
    p
}

fn need_operands(name: &str, ops: &[Vec<u8>], n: usize) -> bool {
    if ops.len() < n {
        usage(name, "missing operand");
        return false;
    }
    true
}

// ---- mkdir, rmdir -----------------------------------------------------------------

/// `mkdir [-p] [-v] [-m MODE] DIR...`
pub fn mkdir(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("mode", b'm', Yes),
        ("parents", b'p', No),
        ("verbose", b'v', No),
        ("context", b'Z', Optional),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, ops)) = getopt("mkdir", argv, "m:pvZ", LONG, false) else {
        return 1;
    };
    if let Some(r) = help_or_version("mkdir", &opts, "[OPTION]... DIRECTORY...") {
        return r;
    }
    let parents = opts.iter().any(|o| o.0 == b'p');
    let verbose = opts.iter().any(|o| o.0 == b'v');
    let mut mode = None;
    for (c, v) in &opts {
        if *c == b'm' {
            let spec = v.clone().unwrap_or_default();
            match apply_mode(&spec, 0o777, true) {
                Some(m) => mode = Some(m),
                None => {
                    err("mkdir", format!("invalid mode {}", quote(&spec)));
                    return 1;
                }
            }
        }
    }
    if ops.is_empty() {
        return usage("mkdir", "missing operand");
    }
    let mut status = 0;
    let cannot = |p: &[u8], e: sys::Error| {
        err(
            "mkdir",
            format!("cannot create directory {}: {}", quote(p), sys::strerror(e)),
        );
    };
    'dirs: for d in ops {
        if parents {
            // The missing ancestors, u+wx whatever the umask.
            let anc_mode = (0o777 & !umask()) | 0o300;
            let trimmed = trim_slashes(&d);
            let mut cur = Vec::new();
            let comps: Vec<&[u8]> = trimmed.split(|&b| b == b'/').collect();
            for (i, comp) in comps.iter().enumerate() {
                if i > 0 {
                    cur.push(b'/');
                }
                cur.extend_from_slice(comp);
                if comp.is_empty() || i + 1 == comps.len() {
                    continue;
                }
                match fs::metadata(&cur[..]) {
                    Ok(m) if m.is_dir() => continue,
                    Ok(_) => {
                        cannot(&cur, errno(ENOTDIR));
                        status = 1;
                        continue 'dirs;
                    }
                    Err(_) => {}
                }
                match fs::create_dir_with_mode(&cur[..], anc_mode) {
                    Ok(()) => {
                        let _ = fs::set_permissions(&cur[..], fs::Permissions::from_mode(anc_mode));
                        if verbose {
                            say(&format!("mkdir: created directory {}", qf(&cur)));
                        }
                    }
                    Err(e) if e.raw_os_error() == EEXIST => {}
                    Err(e) => {
                        cannot(&cur, e);
                        status = 1;
                        continue 'dirs;
                    }
                }
            }
        }
        match fs::create_dir(&d[..]) {
            Ok(()) => {
                if verbose {
                    say(&format!("mkdir: created directory {}", qf(&d)));
                }
                if let Some(m) = mode
                    && let Err(e) = fs::set_permissions(&d[..], fs::Permissions::from_mode(m))
                {
                    fail("mkdir", &d, e);
                    status = 1;
                }
            }
            Err(e)
                if parents
                    && e.raw_os_error() == EEXIST
                    && fs::metadata(&d[..]).is_ok_and(|m| m.is_dir()) => {}
            Err(e) => {
                cannot(&d, e);
                status = 1;
            }
        }
    }
    status
}

/// `rmdir [-p] [-v] [--ignore-fail-on-non-empty] DIR...`
pub fn rmdir(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("ignore-fail-on-non-empty", b'I', No),
        ("parents", b'p', No),
        ("verbose", b'v', No),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, ops)) = getopt("rmdir", argv, "pv", LONG, false) else {
        return 1;
    };
    if let Some(r) = help_or_version("rmdir", &opts, "[OPTION]... DIRECTORY...") {
        return r;
    }
    let has = |c: u8| opts.iter().any(|o| o.0 == c);
    let (parents, verbose, ignore) = (has(b'p'), has(b'v'), has(b'I'));
    if ops.is_empty() {
        return usage("rmdir", "missing operand");
    }
    let not_empty = |e: &sys::Error| matches!(e.raw_os_error(), ENOTEMPTY | EEXIST);
    let mut status = 0;
    for d in ops {
        if verbose {
            say(&format!("rmdir: removing directory, {}", qf(&d)));
        }
        if let Err(e) = fs::remove_dir(&d[..]) {
            if !(ignore && not_empty(&e)) {
                err(
                    "rmdir",
                    format!("failed to remove {}: {}", qf(&d), sys::strerror(e)),
                );
                status = 1;
            }
            continue;
        }
        if !parents {
            continue;
        }
        let mut p = trim_slashes(&d).to_vec();
        while let Some(i) = p.iter().rposition(|&b| b == b'/') {
            p.truncate(i);
            let t = trim_slashes(&p).len();
            p.truncate(t);
            if p.is_empty() || p == b"/" {
                break;
            }
            if verbose {
                say(&format!("rmdir: removing directory, {}", qf(&p)));
            }
            if let Err(e) = fs::remove_dir(&p[..]) {
                if !(ignore && not_empty(&e)) {
                    err(
                        "rmdir",
                        format!(
                            "failed to remove directory {}: {}",
                            qf(&p),
                            sys::strerror(e)
                        ),
                    );
                    status = 1;
                }
                break;
            }
        }
    }
    status
}

// ---- rm ---------------------------------------------------------------------------

struct RmOpts {
    force: bool,
    interactive: bool,
    recursive: bool,
    dir: bool,
    verbose: bool,
}

/// What `rm -i` calls a file of this kind.
fn kind_name(m: &fs::Metadata) -> &'static str {
    let t = m.raw_mode() & 0o170000;
    match t {
        0o040000 => "directory",
        0o120000 => "symbolic link",
        0o010000 => "fifo",
        0o140000 => "socket",
        0o060000 => "block special file",
        0o020000 => "character special file",
        _ if m.len() == 0 => "regular empty file",
        _ => "regular file",
    }
}

/// Removes a non-directory. False when it was kept.
fn rm_file(o: &RmOpts, p: &[u8], m: &fs::Metadata) -> bool {
    if o.interactive && !ask(&format!("rm: remove {} {}? ", kind_name(m), qf(p))) {
        return false;
    }
    match fs::remove_file(p) {
        Ok(()) => {
            if o.verbose {
                say(&format!("removed {}", qf(p)));
            }
            true
        }
        Err(e) => {
            err(
                "rm",
                format!("cannot remove {}: {}", qf(p), sys::strerror(e)),
            );
            false
        }
    }
}

/// Removes a directory and what is in it. Returns (removed, failed).
fn rm_tree(o: &RmOpts, p: &[u8]) -> (bool, bool) {
    let mut names = Vec::new();
    match fs::Dir::open(p) {
        Ok(mut d) => {
            while let Ok(Some(e)) = d.next() {
                if e.name() != b"." && e.name() != b".." {
                    names.push(e.name().to_vec());
                }
            }
        }
        Err(e) => {
            err(
                "rm",
                format!("cannot remove {}: {}", qf(p), sys::strerror(e)),
            );
            return (false, true);
        }
    }
    if o.interactive
        && !names.is_empty()
        && !ask(&format!("rm: descend into directory {}? ", qf(p)))
    {
        return (false, false);
    }
    let mut all = true;
    let mut failed = false;
    for n in names {
        let c = join(p, &n);
        let m = match fs::symlink_metadata(&c[..]) {
            Ok(m) => m,
            Err(e) => {
                err(
                    "rm",
                    format!("cannot remove {}: {}", qf(&c), sys::strerror(e)),
                );
                all = false;
                failed = true;
                continue;
            }
        };
        let (gone, bad) = if m.is_dir() {
            rm_tree(o, &c)
        } else {
            let g = rm_file(o, &c, &m);
            (g, !g && !o.interactive)
        };
        all &= gone;
        failed |= bad;
    }
    if !all {
        return (false, failed);
    }
    if o.interactive && !ask(&format!("rm: remove directory {}? ", qf(p))) {
        return (false, failed);
    }
    match fs::remove_dir(p) {
        Ok(()) => {
            if o.verbose {
                say(&format!("removed directory {}", qf(p)));
            }
            (true, failed)
        }
        Err(e) => {
            err(
                "rm",
                format!("cannot remove {}: {}", qf(p), sys::strerror(e)),
            );
            (false, true)
        }
    }
}

/// `rm [-f] [-i] [-r] [-d] [-v] FILE...`
pub fn rm(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("force", b'f', No),
        ("interactive", b'n', Optional),
        ("recursive", b'r', No),
        ("dir", b'd', No),
        ("verbose", b'v', No),
        ("preserve-root", b'P', Optional),
        ("no-preserve-root", b'N', No),
        ("one-file-system", b'x', No),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, ops)) = getopt("rm", argv, "fiIrRdvx", LONG, false) else {
        return 1;
    };
    if let Some(r) = help_or_version("rm", &opts, "[OPTION]... [FILE]...") {
        return r;
    }
    let mut o = RmOpts {
        force: false,
        interactive: false,
        recursive: false,
        dir: false,
        verbose: false,
    };
    let mut once = false;
    let mut preserve_root = true;
    for (c, v) in &opts {
        match c {
            b'f' => {
                o.force = true;
                o.interactive = false;
                once = false;
            }
            b'i' => {
                o.force = false;
                o.interactive = true;
            }
            b'I' => {
                o.force = false;
                o.interactive = false;
                once = true;
            }
            b'n' => match v.as_deref() {
                None | Some(b"always" | b"yes") => {
                    o.force = false;
                    o.interactive = true;
                }
                Some(b"once") => once = true,
                Some(b"never" | b"no" | b"none") => o.interactive = false,
                Some(x) => {
                    err(
                        "rm",
                        format!("invalid argument {} for '--interactive'", quote(x)),
                    );
                    return 1;
                }
            },
            b'r' | b'R' => o.recursive = true,
            b'd' => o.dir = true,
            b'v' => o.verbose = true,
            b'N' => preserve_root = false,
            b'P' => preserve_root = true,
            _ => {}
        }
    }
    if ops.is_empty() {
        if o.force {
            return 0;
        }
        return usage("rm", "missing operand");
    }
    if once && (o.recursive || ops.len() > 3) {
        let q = if o.recursive {
            format!(
                "rm: remove {} argument{} recursively? ",
                ops.len(),
                if ops.len() == 1 { "" } else { "s" }
            )
        } else {
            format!("rm: remove {} arguments? ", ops.len())
        };
        if !ask(&q) {
            return 0;
        }
    }
    let mut status = 0;
    for p in ops {
        let m = match fs::symlink_metadata(&p[..]) {
            Ok(m) => m,
            Err(e) => {
                if !(o.force && matches!(e.raw_os_error(), ENOENT | ENOTDIR)) {
                    err(
                        "rm",
                        format!("cannot remove {}: {}", qf(&p), sys::strerror(e)),
                    );
                    status = 1;
                }
                continue;
            }
        };
        let last = base(&p);
        if m.is_dir() && o.recursive && (last == b"." || last == b"..") {
            err(
                "rm",
                format!(
                    "refusing to remove '.' or '..' directory: skipping {}",
                    qf(&p)
                ),
            );
            status = 1;
            continue;
        }
        if m.is_dir()
            && o.recursive
            && preserve_root
            && fs::canonicalize_vec(&p[..]).is_ok_and(|c| c == b"/")
        {
            if p == b"/" {
                err("rm", "it is dangerous to operate recursively on '/'");
            } else {
                err(
                    "rm",
                    format!(
                        "it is dangerous to operate recursively on {} (same as '/')",
                        qf(&p)
                    ),
                );
            }
            err("rm", "use --no-preserve-root to override this failsafe");
            status = 1;
            continue;
        }
        if m.is_dir() {
            if o.recursive {
                if rm_tree(&o, &p).1 {
                    status = 1;
                }
            } else if o.dir {
                if o.interactive && !ask(&format!("rm: remove directory {}? ", qf(&p))) {
                    continue;
                }
                match fs::remove_dir(&p[..]) {
                    Ok(()) => {
                        if o.verbose {
                            say(&format!("removed directory {}", qf(&p)));
                        }
                    }
                    Err(e) => {
                        err(
                            "rm",
                            format!("cannot remove {}: {}", qf(&p), sys::strerror(e)),
                        );
                        status = 1;
                    }
                }
            } else {
                err("rm", format!("cannot remove {}: Is a directory", qf(&p)));
                status = 1;
            }
        } else if !rm_file(&o, &p, &m) && !o.interactive {
            status = 1;
        }
    }
    status
}

// ---- cp, mv -----------------------------------------------------------------------

/// The (source, destination) pairs of `SRC... DST`, `-t DIR SRC...` or
/// `-T SRC DST`; `None` after reporting misuse. `follow_dst`: whether a
/// link to a directory as `DST` counts as a directory.
fn pairs(
    name: &str,
    ops: &[Vec<u8>],
    target_dir: Option<&[u8]>,
    no_target_dir: bool,
    follow_dst: bool,
) -> Option<Vec<(Vec<u8>, Vec<u8>)>> {
    let is_dir = |p: &[u8]| {
        if follow_dst {
            fs::metadata(p).is_ok_and(|m| m.is_dir())
        } else {
            fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
        }
    };
    if let Some(dir) = target_dir {
        if no_target_dir {
            usage(
                name,
                "cannot combine --target-directory (-t) and --no-target-directory (-T)",
            );
            return None;
        }
        if ops.is_empty() {
            usage(name, "missing file operand");
            return None;
        }
        match fs::metadata(dir) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => {
                err(
                    name,
                    format!("target directory {}: Not a directory", qf(dir)),
                );
                return None;
            }
            Err(e) => {
                err(
                    name,
                    format!("target directory {}: {}", qf(dir), sys::strerror(e)),
                );
                return None;
            }
        }
        return Some(
            ops.iter()
                .map(|s| (s.clone(), join(dir, base(s))))
                .collect(),
        );
    }
    match ops.len() {
        0 => {
            usage(name, "missing file operand");
            return None;
        }
        1 => {
            usage(
                name,
                format!("missing destination file operand after {}", qf(&ops[0])),
            );
            return None;
        }
        _ => {}
    }
    let (dst, srcs) = ops.split_last()?;
    if no_target_dir {
        if ops.len() > 2 {
            usage(name, format!("extra operand {}", qf(&ops[2])));
            return None;
        }
        return Some(vec![(ops[0].clone(), ops[1].clone())]);
    }
    if srcs.len() == 1 && !is_dir(dst) {
        return Some(vec![(srcs[0].clone(), dst.clone())]);
    }
    match fs::metadata(&dst[..]) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => {
            err(name, format!("target {} is not a directory", qf(dst)));
            return None;
        }
        Err(e) => {
            err(name, format!("target {}: {}", qf(dst), sys::strerror(e)));
            return None;
        }
    }
    Some(
        srcs.iter()
            .map(|s| (s.clone(), join(dst, base(s))))
            .collect(),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Clobber {
    Yes,
    Ask,
    No,
}

/// Device, inode, source and destination of a copy into itself.
type Guard = (u64, u64, Vec<u8>, Vec<u8>);

struct CpOpts {
    recursive: bool,
    /// Follow links: always (`-L`), on the command line (`-H`), never.
    deref: u8,
    mode: bool,
    times: bool,
    owner: bool,
    clobber: Clobber,
    force: bool,
    verbose: bool,
    update: bool,
    hard: bool,
    soft: bool,
    name: &'static str,
    /// The directory being created inside its own source (device, inode,
    /// source and destination as given), not to be copied into itself.
    guard: std::cell::RefCell<Option<Guard>>,
}

/// Whether `inner` is `outer` or below it (both made absolute).
fn inside(outer: &[u8], inner: &[u8]) -> bool {
    let Ok(o) = canonical(outer, Need::Nothing, true) else {
        return false;
    };
    let Ok(i) = canonical(inner, Need::Nothing, true) else {
        return false;
    };
    i == o || (i.starts_with(&o) && (o == b"/" || i.get(o.len()) == Some(&b'/')))
}

/// Copies the bytes of `src` to `dst`, created with `mode` (umask
/// applied) when missing.
fn copy_bytes(name: &str, src: &[u8], dst: &[u8], mode: u32, force: bool) -> bool {
    let input = match sys::open(src, sys::OpenMode::Read) {
        Ok(fd) => fd,
        Err(e) => {
            err(
                name,
                format!("cannot open {} for reading: {}", qf(src), sys::strerror(e)),
            );
            return false;
        }
    };
    let opts = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode & 0o777);
    let mut out = fs::open(dst, &opts);
    if out.is_err() && force {
        let _ = fs::remove_file(dst);
        out = fs::open(dst, &opts);
    }
    let out = match out {
        Ok(h) => sys::into_raw(h),
        Err(e) => {
            sys::close(input);
            let e = if dst.ends_with(b"/") && e.raw_os_error() == EISDIR {
                errno(ENOTDIR)
            } else {
                e
            };
            err(
                name,
                format!(
                    "cannot create regular file {}: {}",
                    qf(dst),
                    sys::strerror(e)
                ),
            );
            return false;
        }
    };
    let mut buf = vec![0u8; 64 * 1024];
    let mut ok = true;
    loop {
        match sys::read(input, &mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if let Err(e) = sys::write_all(out, &buf[..n]) {
                    err(
                        name,
                        format!("error writing {}: {}", qf(dst), sys::strerror(e)),
                    );
                    ok = false;
                    break;
                }
            }
            Err(e) => {
                err(
                    name,
                    format!("error reading {}: {}", qf(src), sys::strerror(e)),
                );
                ok = false;
                break;
            }
        }
    }
    sys::close(input);
    sys::close(out);
    ok
}

/// Gives `dst` the mode, times and owner of `m` as `o` asks.
fn preserve(o: &CpOpts, dst: &[u8], m: &fs::Metadata, link: bool) {
    if o.owner {
        let _ = fs::unix::lchown(dst, Some(m.uid()), Some(m.gid()));
    }
    if link {
        if o.times {
            let t = fs::FileTimes::new()
                .accessed(m.accessed())
                .modified(m.modified());
            let _ = fs::unix::set_symlink_times(dst, t);
        }
        return;
    }
    if o.mode {
        let _ = fs::set_permissions(dst, fs::Permissions::from_mode(m.raw_mode() & 0o7777));
    }
    if o.times {
        let t = fs::FileTimes::new()
            .accessed(m.accessed())
            .modified(m.modified());
        let _ = fs::set_times(dst, t);
    }
}

/// Copies `src` to `dst`. False on failure.
fn copy_one(o: &CpOpts, src: &[u8], dst: &[u8], top: bool) -> bool {
    let name = o.name;
    let follow = o.deref == b'L' || (top && o.deref == b'H');
    let sm = if follow {
        fs::metadata(src)
    } else {
        fs::symlink_metadata(src)
    };
    let sm = match sm {
        Ok(m) => m,
        Err(e) => {
            err(
                name,
                format!("cannot stat {}: {}", qf(src), sys::strerror(e)),
            );
            return false;
        }
    };
    let dm = match fs::symlink_metadata(dst) {
        Ok(m) => Some(m),
        Err(e) if e.raw_os_error() == ENOENT => None,
        Err(e) => {
            err(
                name,
                format!("cannot stat {}: {}", qf(dst), sys::strerror(e)),
            );
            return false;
        }
    };
    // A link to a directory counts as the directory.
    let dm_follow = dm.as_ref().and_then(|m| {
        if m.is_symlink() {
            fs::metadata(dst).ok()
        } else {
            Some(*m)
        }
    });
    if sm.is_dir() {
        if !o.recursive {
            err(
                name,
                format!("-r not specified; omitting directory {}", qf(src)),
            );
            return false;
        }
        let looping = top && inside(src, dst);
        if let Some((dev, ino, s0, d0)) = &*o.guard.borrow()
            && (sm.device(), sm.inode()) == (*dev, *ino)
        {
            err(
                name,
                format!(
                    "cannot copy a directory, {}, into itself, {}",
                    qf(s0),
                    qf(d0)
                ),
            );
            return false;
        }
        let created = match &dm_follow {
            Some(m) if m.is_dir() => false,
            Some(_) => {
                err(
                    name,
                    format!(
                        "cannot overwrite non-directory {} with directory {}",
                        qf(dst),
                        qf(src)
                    ),
                );
                return false;
            }
            None => {
                if let Err(e) = fs::create_dir_with_mode(dst, (sm.raw_mode() & 0o777) | 0o700) {
                    err(
                        name,
                        format!("cannot create directory {}: {}", qf(dst), sys::strerror(e)),
                    );
                    return false;
                }
                true
            }
        };
        if looping && let Ok(m) = fs::metadata(dst) {
            *o.guard.borrow_mut() = Some((m.device(), m.inode(), src.to_vec(), dst.to_vec()));
        }
        if o.verbose {
            say(&format!("{} -> {}", qf(src), qf(dst)));
        }
        let mut names = Vec::new();
        match fs::Dir::open(src) {
            Ok(mut d) => {
                while let Ok(Some(e)) = d.next() {
                    if e.name() != b"." && e.name() != b".." {
                        names.push((e.inode(), e.name().to_vec()));
                    }
                }
                // GNU reads directories in inode order.
                names.sort();
            }
            Err(e) => {
                err(
                    name,
                    format!("cannot access {}: {}", qf(src), sys::strerror(e)),
                );
                return false;
            }
        }
        let mut ok = true;
        for (_, n) in names {
            ok &= copy_one(o, &join(src, &n), &join(dst, &n), false);
        }
        if top {
            *o.guard.borrow_mut() = None;
        }
        if o.mode || o.times || o.owner {
            preserve(o, dst, &sm, false);
        } else if created {
            let m = sm.raw_mode() & 0o7777 & !umask();
            let _ = fs::set_permissions(dst, fs::Permissions::from_mode(m));
        }
        return ok;
    }
    if let Some(dmf) = &dm_follow {
        if (dmf.device(), dmf.inode()) == (sm.device(), sm.inode()) && !(o.soft || sm.is_symlink())
        {
            err(
                name,
                format!("{} and {} are the same file", qf(src), qf(dst)),
            );
            return false;
        }
        if dmf.is_dir() {
            err(
                name,
                format!("cannot overwrite directory {} with non-directory", qf(dst)),
            );
            return false;
        }
        match o.clobber {
            Clobber::No => return true,
            Clobber::Ask => {
                if !ask(&format!("{name}: overwrite {}? ", qf(dst))) {
                    return true;
                }
            }
            Clobber::Yes => {}
        }
        if o.update && dmf.modified() >= sm.modified() {
            return true;
        }
    }
    let replace = |what: &str, r: Result<(), sys::Error>| -> bool {
        let mut r = r;
        if matches!(&r, Err(e) if e.raw_os_error() == EEXIST) {
            let _ = fs::remove_file(dst);
            r = Err(errno(EEXIST));
        }
        match r {
            Ok(()) => true,
            Err(e) => {
                err(
                    name,
                    format!("cannot create {what} {}: {}", qf(dst), sys::strerror(e)),
                );
                false
            }
        }
    };
    let ok = if o.hard || o.soft {
        if dm.is_some() {
            let _ = fs::remove_file(dst);
        }
        let r = if o.soft {
            fs::symlink(src, dst)
        } else {
            fs::hard_link(src, dst)
        };
        match r {
            Ok(()) => true,
            Err(e) => {
                let what = if o.soft { "symbolic link" } else { "hard link" };
                err(
                    name,
                    format!("cannot create {what} {}: {}", qf(dst), sys::strerror(e)),
                );
                false
            }
        }
    } else if sm.is_symlink() {
        let t = match fs::read_link_vec(src) {
            Ok(t) => t,
            Err(e) => {
                err(
                    name,
                    format!(
                        "cannot read symbolic link {}: {}",
                        qf(src),
                        sys::strerror(e)
                    ),
                );
                return false;
            }
        };
        if dm.is_some() {
            let _ = fs::remove_file(dst);
        }
        let ok = replace("symbolic link", fs::symlink(&t[..], dst));
        if ok {
            preserve(o, dst, &sm, true);
        }
        ok
    } else if sm.raw_mode() & 0o170000 == 0o010000 && o.recursive {
        if dm.is_some() {
            let _ = fs::remove_file(dst);
        }
        replace("fifo", fs::unix::mkfifo(dst, sm.raw_mode() & 0o777))
    } else {
        copy_bytes(name, src, dst, sm.raw_mode(), o.force)
    };
    if ok && !sm.is_symlink() && !o.hard && !o.soft {
        preserve(o, dst, &sm, false);
    }
    if ok && o.verbose {
        say(&format!("{} -> {}", qf(src), qf(dst)));
    }
    ok
}

/// `cp [-RrapdLPHfinuvlsTx] [-t DIR] SRC... DST`
pub fn cp(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("archive", b'a', No),
        ("dereference", b'L', No),
        ("no-dereference", b'P', No),
        ("force", b'f', No),
        ("interactive", b'i', No),
        ("link", b'l', No),
        ("no-clobber", b'n', No),
        ("preserve", b'1', Optional),
        ("no-preserve", b'2', Yes),
        ("recursive", b'R', No),
        ("symbolic-link", b's', No),
        ("target-directory", b't', Yes),
        ("no-target-directory", b'T', No),
        ("update", b'u', Optional),
        ("verbose", b'v', No),
        ("one-file-system", b'x', No),
        ("remove-destination", b'f', No),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, ops)) = getopt("cp", argv, "adfHilLnpPrRsSt:TuvxZ", LONG, false) else {
        return 1;
    };
    if let Some(r) = help_or_version("cp", &opts, "[OPTION]... SOURCE... DEST") {
        return r;
    }
    let mut o = CpOpts {
        recursive: false,
        deref: 0,
        mode: false,
        times: false,
        owner: false,
        clobber: Clobber::Yes,
        force: false,
        verbose: false,
        update: false,
        hard: false,
        soft: false,
        name: "cp",
        guard: std::cell::RefCell::new(None),
    };
    let mut target = None;
    let mut no_target = false;
    let is_root = oscall::process::linux::effective_user_id() == 0;
    for (c, v) in &opts {
        match c {
            b'a' => {
                o.recursive = true;
                o.deref = b'P';
                o.mode = true;
                o.times = true;
                o.owner = is_root;
            }
            b'd' | b'P' => o.deref = b'P',
            b'L' | b'H' => o.deref = *c,
            b'f' => o.force = true,
            b'i' => o.clobber = Clobber::Ask,
            b'n' => o.clobber = Clobber::No,
            b'l' => o.hard = true,
            b's' => o.soft = true,
            b'p' => {
                o.mode = true;
                o.times = true;
                o.owner = is_root;
            }
            b'1' | b'2' => {
                let on = *c == b'1';
                let list = v
                    .clone()
                    .unwrap_or_else(|| b"mode,ownership,timestamps".to_vec());
                for item in list.split(|&b| b == b',') {
                    match item {
                        b"mode" => o.mode = on,
                        b"timestamps" => o.times = on,
                        b"ownership" => o.owner = on && is_root,
                        b"all" => {
                            o.mode = on;
                            o.times = on;
                            o.owner = on && is_root;
                        }
                        _ => {}
                    }
                }
            }
            b'r' | b'R' => o.recursive = true,
            b't' => target = v.clone(),
            b'T' => no_target = true,
            b'u' => o.update = true,
            b'v' => o.verbose = true,
            _ => {}
        }
    }
    if o.deref == 0 {
        o.deref = if o.recursive { b'P' } else { b'L' };
    }
    let Some(list) = pairs("cp", &ops, target.as_deref(), no_target, true) else {
        return 1;
    };
    let mut status = 0;
    for (s, d) in list {
        if !copy_one(&o, &s, &d, true) {
            status = 1;
        }
    }
    status
}

/// Removes `path`, whatever it is.
fn remove_any(path: &[u8]) -> Result<(), (Vec<u8>, sys::Error)> {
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
            remove_any(&join(path, &n))?;
        }
        fs::remove_dir(path).map_err(|e| (path.to_vec(), e))
    } else {
        fs::remove_file(path).map_err(|e| (path.to_vec(), e))
    }
}

/// `mv [-finvuT] [-t DIR] SRC... DST`
pub fn mv(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("force", b'f', No),
        ("interactive", b'i', No),
        ("no-clobber", b'n', No),
        ("target-directory", b't', Yes),
        ("no-target-directory", b'T', No),
        ("update", b'u', Optional),
        ("verbose", b'v', No),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, ops)) = getopt("mv", argv, "fint:TuvZ", LONG, false) else {
        return 1;
    };
    if let Some(r) = help_or_version("mv", &opts, "[OPTION]... SOURCE... DEST") {
        return r;
    }
    let mut clobber = Clobber::Yes;
    let mut target = None;
    let (mut no_target, mut verbose, mut update) = (false, false, false);
    for (c, v) in &opts {
        match c {
            b'f' => clobber = Clobber::Yes,
            b'i' => clobber = Clobber::Ask,
            b'n' => clobber = Clobber::No,
            b't' => target = v.clone(),
            b'T' => no_target = true,
            b'v' => verbose = true,
            b'u' => update = true,
            _ => {}
        }
    }
    let Some(list) = pairs("mv", &ops, target.as_deref(), no_target, true) else {
        return 1;
    };
    let mut status = 0;
    for (s, d) in list {
        let sm = match fs::symlink_metadata(&s[..]) {
            Ok(m) => m,
            Err(e) => {
                err(
                    "mv",
                    format!("cannot stat {}: {}", qf(&s), sys::strerror(e)),
                );
                status = 1;
                continue;
            }
        };
        if let Ok(dm) = fs::symlink_metadata(&d[..]) {
            if (dm.device(), dm.inode()) == (sm.device(), sm.inode()) {
                err("mv", format!("{} and {} are the same file", qf(&s), qf(&d)));
                status = 1;
                continue;
            }
            match clobber {
                Clobber::No => continue,
                Clobber::Ask => {
                    if !ask(&format!("mv: overwrite {}? ", qf(&d))) {
                        continue;
                    }
                }
                Clobber::Yes => {}
            }
            if update && dm.modified() >= sm.modified() {
                continue;
            }
            if sm.is_dir() && !dm.is_dir() {
                err(
                    "mv",
                    format!(
                        "cannot overwrite non-directory {} with directory {}",
                        qf(&d),
                        qf(&s)
                    ),
                );
                status = 1;
                continue;
            }
            if !sm.is_dir() && dm.is_dir() {
                err(
                    "mv",
                    format!("cannot overwrite directory {} with non-directory", qf(&d)),
                );
                status = 1;
                continue;
            }
        }
        if sm.is_dir() && inside(&s, &d) {
            err(
                "mv",
                format!(
                    "cannot move {} to a subdirectory of itself, {}",
                    qf(&s),
                    qf(&d)
                ),
            );
            status = 1;
            continue;
        }
        match fs::rename(&s[..], &d[..]) {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == EXDEV => {
                let o = CpOpts {
                    recursive: true,
                    deref: b'P',
                    mode: true,
                    times: true,
                    owner: oscall::process::linux::effective_user_id() == 0,
                    clobber: Clobber::Yes,
                    force: true,
                    verbose: false,
                    update: false,
                    hard: false,
                    soft: false,
                    name: "mv",
                    guard: std::cell::RefCell::new(None),
                };
                if sm.is_dir() && fs::symlink_metadata(&d[..]).is_ok() {
                    let _ = remove_any(&d);
                }
                if !copy_one(&o, &s, &d, true) {
                    status = 1;
                    continue;
                }
                if let Err((p, e)) = remove_any(&s) {
                    err(
                        "mv",
                        format!("cannot remove {}: {}", qf(&p), sys::strerror(e)),
                    );
                    status = 1;
                    continue;
                }
            }
            Err(e) if matches!(e.raw_os_error(), ENOTEMPTY | EEXIST) => {
                err(
                    "mv",
                    format!("cannot overwrite {}: {}", qf(&d), sys::strerror(e)),
                );
                status = 1;
                continue;
            }
            Err(e) => {
                err(
                    "mv",
                    format!("cannot move {} to {}: {}", qf(&s), qf(&d), sys::strerror(e)),
                );
                status = 1;
                continue;
            }
        }
        if verbose {
            say(&format!("renamed {} -> {}", qf(&s), qf(&d)));
        }
    }
    status
}

// ---- ln ---------------------------------------------------------------------------

/// The path from directory `from` to `to`, both absolute and canonical.
fn relative(from: &[u8], to: &[u8]) -> Vec<u8> {
    let f: Vec<&[u8]> = from
        .split(|&b| b == b'/')
        .filter(|c| !c.is_empty())
        .collect();
    let t: Vec<&[u8]> = to.split(|&b| b == b'/').filter(|c| !c.is_empty()).collect();
    let common = f.iter().zip(&t).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<&[u8]> = vec![b".."; f.len() - common];
    parts.extend_from_slice(&t[common..]);
    if parts.is_empty() {
        return b".".to_vec();
    }
    parts.join(&b'/')
}

/// `ln [-sfnvrTLP] [-t DIR] TARGET... [LINK]`
pub fn ln(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("backup", b'B', Optional),
        ("force", b'f', No),
        ("interactive", b'i', No),
        ("logical", b'L', No),
        ("no-dereference", b'n', No),
        ("no-target-directory", b'T', No),
        ("physical", b'P', No),
        ("relative", b'r', No),
        ("symbolic", b's', No),
        ("suffix", b'S', Yes),
        ("target-directory", b't', Yes),
        ("verbose", b'v', No),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, ops)) = getopt("ln", argv, "bdfFinLPrsS:t:Tv", LONG, false) else {
        return 1;
    };
    if let Some(r) = help_or_version("ln", &opts, "[OPTION]... TARGET... DIRECTORY") {
        return r;
    }
    let has = |c: u8| opts.iter().any(|o| o.0 == c);
    let symbolic = has(b's');
    let (mut force, mut interactive) = (false, false);
    let mut suffix = super::getenv(b"SIMPLE_BACKUP_SUFFIX").unwrap_or_else(|| b"~".to_vec());
    let mut target = None;
    for (c, v) in &opts {
        match c {
            b'f' => {
                force = true;
                interactive = false;
            }
            b'i' => {
                interactive = true;
                force = false;
            }
            b'S' => suffix = v.clone().unwrap_or_default(),
            b't' => target = v.clone(),
            _ => {}
        }
    }
    let backup = has(b'b') || has(b'B') || has(b'S');
    let (verbose, relative_links, no_deref, logical) = (has(b'v'), has(b'r'), has(b'n'), has(b'L'));
    let list = if ops.len() == 1 && target.is_none() && !has(b'T') {
        vec![(ops[0].clone(), base(&ops[0]).to_vec())]
    } else {
        let Some(l) = pairs("ln", &ops, target.as_deref(), has(b'T'), !no_deref) else {
            return 1;
        };
        l
    };
    let mut status = 0;
    for (s, d) in list {
        if !symbolic {
            let sm = if logical {
                fs::metadata(&s[..])
            } else {
                fs::symlink_metadata(&s[..])
            };
            match sm {
                Ok(m) if m.is_dir() => {
                    err(
                        "ln",
                        format!(
                            "{}: hard link not allowed for directory",
                            String::from_utf8_lossy(&s)
                        ),
                    );
                    status = 1;
                    continue;
                }
                Ok(_) => {}
                Err(e) => {
                    err(
                        "ln",
                        format!("failed to access {}: {}", qf(&s), sys::strerror(e)),
                    );
                    status = 1;
                    continue;
                }
            }
        }
        let link_target = if symbolic && relative_links {
            let dir = match d.iter().rposition(|&b| b == b'/') {
                Some(0) => b"/".to_vec(),
                Some(i) => d[..i].to_vec(),
                None => b".".to_vec(),
            };
            match (
                canonical(&dir, Need::Nothing, true),
                canonical(&s, Need::Nothing, true),
            ) {
                (Ok(f), Ok(t)) => relative(&f, &t),
                _ => s.clone(),
            }
        } else {
            s.clone()
        };
        if let Ok(dm) = fs::symlink_metadata(&d[..]) {
            if interactive && !ask(&format!("ln: replace {}? ", qf(&d))) {
                continue;
            }
            if dm.is_dir() && (force || backup) {
                err("ln", format!("{}: cannot overwrite directory", qf(&d)));
                status = 1;
                continue;
            }
            if backup {
                let mut b = d.clone();
                b.extend_from_slice(&suffix);
                let _ = fs::rename(&d[..], &b[..]);
            } else if force || interactive {
                if !symbolic
                    && fs::symlink_metadata(&s[..])
                        .is_ok_and(|m| (m.device(), m.inode()) == (dm.device(), dm.inode()))
                {
                    err("ln", format!("{} and {} are the same file", qf(&s), qf(&d)));
                    status = 1;
                    continue;
                }
                let _ = fs::remove_file(&d[..]);
            }
        }
        let r = if symbolic {
            fs::symlink(&link_target[..], &d[..])
        } else if logical {
            match fs::canonicalize_vec(&s[..]) {
                Ok(t) => fs::hard_link(&t[..], &d[..]),
                Err(e) => Err(e),
            }
        } else {
            fs::hard_link(&s[..], &d[..])
        };
        match r {
            Ok(()) => {
                if verbose {
                    let arrow = if symbolic { "->" } else { "=>" };
                    say(&format!("{} {arrow} {}", qf(&d), qf(&link_target)));
                }
            }
            Err(e) => {
                let msg = if symbolic {
                    format!(
                        "failed to create symbolic link {}: {}",
                        qf(&d),
                        sys::strerror(e)
                    )
                } else {
                    format!(
                        "failed to create hard link {} => {}: {}",
                        qf(&d),
                        qf(&s),
                        sys::strerror(e)
                    )
                };
                err("ln", msg);
                status = 1;
            }
        }
    }
    status
}

// ---- touch ------------------------------------------------------------------------

/// A `touch -t` stamp, `[[CC]YY]MMDDhhmm[.ss]`, in local time.
fn touch_stamp(s: &[u8], tz: Option<&[u8]>) -> Option<i64> {
    let text = std::str::from_utf8(s).ok()?;
    let (main, secs) = match text.split_once('.') {
        Some((m, ss)) if ss.len() == 2 && ss.bytes().all(|b| b.is_ascii_digit()) => {
            (m, ss.parse::<i64>().ok()?)
        }
        Some(_) => return None,
        None => (text, 0),
    };
    if !main.bytes().all(|b| b.is_ascii_digit()) || secs > 60 {
        return None;
    }
    let n = |r: std::ops::Range<usize>| main[r].parse::<i64>().ok();
    let (year, rest) = match main.len() {
        8 => (crate::tz::localtime(crate::tz::now(), tz).year, 0),
        10 => {
            let yy = n(0..2)?;
            (if yy < 69 { 2000 + yy } else { 1900 + yy }, 2)
        }
        12 => (n(0..4)?, 4),
        _ => return None,
    };
    let (mo, d, h, mi) = (
        n(rest..rest + 2)?,
        n(rest + 2..rest + 4)?,
        n(rest + 4..rest + 6)?,
        n(rest + 6..rest + 8)?,
    );
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 {
        return None;
    }
    let local =
        crate::tz::days_from_civil(year, mo as u32, d as u32) * 86400 + h * 3600 + mi * 60 + secs;
    Some(super::sysinfo::local_to_utc(local, tz))
}

/// `touch [-acmh] [-d DATE | -t STAMP | -r FILE] FILE...`
pub fn touch(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("no-create", b'c', No),
        ("date", b'd', Yes),
        ("reference", b'r', Yes),
        ("time", b'T', Yes),
        ("no-dereference", b'h', No),
        ("help", b'H', No),
        ("version", b'V', No),
    ];
    let Some((opts, ops)) = getopt("touch", argv, "acd:fhmr:t:", LONG, false) else {
        return 1;
    };
    if opts.iter().any(|o| o.0 == b'H') {
        return super::help("touch", "[OPTION]... FILE...");
    }
    if opts.iter().any(|o| o.0 == b'V') {
        return super::version("touch");
    }
    let tz = super::getenv(b"TZ");
    let (mut atime, mut mtime) = (false, false);
    let mut when: Option<(oscall::time::Timestamp, oscall::time::Timestamp)> = None;
    let mut date: Option<Vec<u8>> = None;
    let (mut no_create, mut no_deref) = (false, false);
    for (c, v) in &opts {
        let v = v.clone().unwrap_or_default();
        match c {
            b'a' => atime = true,
            b'm' => mtime = true,
            b'c' => no_create = true,
            b'h' => no_deref = true,
            b'T' => match v.as_slice() {
                b"atime" | b"access" | b"use" => atime = true,
                b"mtime" | b"modify" => mtime = true,
                _ => {
                    err(
                        "touch",
                        format!("invalid argument {} for '--time'", quote(&v)),
                    );
                    return 1;
                }
            },
            b'r' => match fs::metadata(&v[..]) {
                Ok(m) => when = Some((m.accessed(), m.modified())),
                Err(e) => {
                    err(
                        "touch",
                        format!(
                            "failed to get attributes of {}: {}",
                            qf(&v),
                            sys::strerror(e)
                        ),
                    );
                    return 1;
                }
            },
            b'd' => date = Some(v),
            b't' => match touch_stamp(&v, tz.as_deref()) {
                Some(t) => {
                    let ts = oscall::time::Timestamp { secs: t, nanos: 0 };
                    when = Some((ts, ts));
                }
                None => {
                    err("touch", format!("invalid date format {}", quote(&v)));
                    return 1;
                }
            },
            _ => {}
        }
    }
    if let Some(d) = date {
        let base = when.map(|w| w.1.secs);
        match super::sysinfo::parse_datetime(&d, tz.as_deref(), base) {
            Some((s, ns)) => {
                let ts = oscall::time::Timestamp { secs: s, nanos: ns };
                when = Some((ts, ts));
            }
            None => {
                err("touch", format!("invalid date format {}", quote(&d)));
                return 1;
            }
        }
    }
    if !atime && !mtime {
        atime = true;
        mtime = true;
    }
    if ops.is_empty() {
        return usage("touch", "missing file operand");
    }
    let mut status = 0;
    for p in ops {
        let exists = if no_deref {
            fs::symlink_metadata(&p[..]).is_ok()
        } else {
            fs::metadata(&p[..]).is_ok()
        };
        if !exists {
            if no_create {
                continue;
            }
            if !no_deref {
                let o = fs::OpenOptions::new().write(true).create(true).mode(0o666);
                if let Err(e) = fs::open(&p[..], &o) {
                    err(
                        "touch",
                        format!("cannot touch {}: {}", qf(&p), sys::strerror(e)),
                    );
                    status = 1;
                    continue;
                }
                if when.is_none() {
                    continue;
                }
            }
        }
        let mut t = fs::FileTimes::new();
        match when {
            Some((a, m)) => {
                if atime {
                    t = t.accessed(a);
                }
                if mtime {
                    t = t.modified(m);
                }
            }
            None => {
                use fs::unix::FileTimesExt;
                if atime {
                    t = t.accessed_now();
                }
                if mtime {
                    t = t.modified_now();
                }
            }
        }
        let r = if no_deref {
            fs::unix::set_symlink_times(&p[..], t)
        } else {
            fs::set_times(&p[..], t)
        };
        if let Err(e) = r {
            if !exists {
                err(
                    "touch",
                    format!("cannot touch {}: {}", qf(&p), sys::strerror(e)),
                );
            } else {
                err(
                    "touch",
                    format!("setting times of {}: {}", qf(&p), sys::strerror(e)),
                );
            }
            status = 1;
        }
    }
    status
}

// ---- chmod ------------------------------------------------------------------------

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

struct ChmodOpts {
    recursive: bool,
    verbose: bool,
    changes: bool,
    quiet: bool,
}

/// `0644 (rw-r--r--)`, as chmod's reports show a mode.
fn mode_desc(mode: u32) -> String {
    let s = super::ls::mode_string_raw(mode, '-');
    format!("{:04o} ({})", mode & 0o7777, &s[1..])
}

fn chmod_one(o: &ChmodOpts, path: &[u8], spec: &ModeSpec, top: bool) -> i32 {
    let m = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) => {
            if !o.quiet {
                let what = if top {
                    "cannot access"
                } else {
                    "cannot operate on dangling symlink"
                };
                err(
                    "chmod",
                    format!("{what} {}: {}", qf(path), sys::strerror(e)),
                );
            }
            return 1;
        }
    };
    let old = m.raw_mode() & 0o7777;
    let new = match spec {
        ModeSpec::Fixed(v) => *v,
        ModeSpec::Text(t) => match apply_mode(t, old, m.is_dir()) {
            Some(v) => v,
            None => {
                err("chmod", format!("invalid mode: {}", quote(t)));
                return 1;
            }
        },
    };
    let mut status = 0;
    match fs::set_permissions(path, fs::Permissions::from_mode(new)) {
        Ok(()) => {
            if o.verbose || (o.changes && old != new) {
                if old == new {
                    say(&format!(
                        "mode of {} retained as {}",
                        qf(path),
                        mode_desc(new)
                    ));
                } else {
                    say(&format!(
                        "mode of {} changed from {} to {}",
                        qf(path),
                        mode_desc(old),
                        mode_desc(new)
                    ));
                }
            }
        }
        Err(e) => {
            if !o.quiet {
                err(
                    "chmod",
                    format!("changing permissions of {}: {}", qf(path), sys::strerror(e)),
                );
            }
            status = 1;
        }
    }
    if o.recursive && m.is_dir() {
        let mut names = Vec::new();
        match fs::Dir::open(path) {
            Ok(mut d) => {
                while let Ok(Some(e)) = d.next() {
                    let n = e.name();
                    if n != b"." && n != b".." {
                        names.push(n.to_vec());
                    }
                }
            }
            Err(e) => {
                if !o.quiet {
                    err(
                        "chmod",
                        format!("cannot read directory {}: {}", qf(path), sys::strerror(e)),
                    );
                }
                return 1;
            }
        }
        for n in names {
            let p = join(path, &n);
            if fs::symlink_metadata(&p[..]).is_ok_and(|m| m.is_symlink()) {
                continue;
            }
            status |= chmod_one(o, &p, spec, false);
        }
    }
    status
}

enum ModeSpec {
    Fixed(u32),
    Text(Vec<u8>),
}

/// `chmod [-Rcfv] MODE[,MODE]... FILE...`, `chmod --reference=RFILE FILE...`
pub fn chmod(argv: &[Vec<u8>]) -> i32 {
    let mut o = ChmodOpts {
        recursive: false,
        verbose: false,
        changes: false,
        quiet: false,
    };
    let mut reference: Option<Vec<u8>> = None;
    let mut rest = Vec::new();
    let mut i = 1;
    let mut only_ops = false;
    while let Some(a) = argv.get(i) {
        i += 1;
        if only_ops || a.len() < 2 || a[0] != b'-' {
            rest.push(a.clone());
            continue;
        }
        if a.starts_with(b"--") {
            let (k, v) = match a.iter().position(|&b| b == b'=') {
                Some(e) => (&a[2..e], Some(a[e + 1..].to_vec())),
                None => (&a[2..], None),
            };
            match k {
                b"" => only_ops = true,
                b"recursive" => o.recursive = true,
                b"verbose" => o.verbose = true,
                b"changes" => o.changes = true,
                b"silent" | b"quiet" => o.quiet = true,
                b"preserve-root" | b"no-preserve-root" | b"dereference" | b"no-dereference" => {}
                b"reference" => match v.or_else(|| {
                    i += 1;
                    argv.get(i - 1).cloned()
                }) {
                    Some(r) => reference = Some(r),
                    None => {
                        return usage("chmod", "option '--reference' requires an argument");
                    }
                },
                b"help" => return super::help("chmod", "[OPTION]... MODE[,MODE]... FILE..."),
                b"version" => return super::version("chmod"),
                _ => {
                    return usage(
                        "chmod",
                        format!("unrecognized option '{}'", String::from_utf8_lossy(a)),
                    );
                }
            }
            continue;
        }
        // `-w`, `-x,g+r`... are modes, not options.
        if a[1..].iter().all(|c| b"rwxXstugoa,+-=01234567".contains(c)) {
            rest.push(a.clone());
            continue;
        }
        for &c in &a[1..] {
            match c {
                b'R' => o.recursive = true,
                b'v' => o.verbose = true,
                b'c' => o.changes = true,
                b'f' => o.quiet = true,
                b'H' | b'L' | b'P' => {}
                _ => return usage("chmod", format!("invalid option -- '{}'", c as char)),
            }
        }
    }
    let spec = if let Some(r) = &reference {
        match fs::metadata(&r[..]) {
            Ok(m) => ModeSpec::Fixed(m.raw_mode() & 0o7777),
            Err(e) => {
                err(
                    "chmod",
                    format!(
                        "failed to get attributes of {}: {}",
                        qf(r),
                        sys::strerror(e)
                    ),
                );
                return 1;
            }
        }
    } else {
        if rest.is_empty() {
            return usage("chmod", "missing operand");
        }
        let s = rest.remove(0);
        if rest.is_empty() {
            return usage("chmod", format!("missing operand after {}", quote(&s)));
        }
        if apply_mode(&s, 0, false).is_none() {
            return usage("chmod", format!("invalid mode: {}", quote(&s)));
        }
        ModeSpec::Text(s)
    };
    if rest.is_empty() {
        return usage("chmod", "missing operand");
    }
    let mut status = 0;
    for p in rest {
        status |= chmod_one(&o, &p, &spec, true);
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
