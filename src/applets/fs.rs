//! Applets that change files: mkdir, rmdir, rm, cp, mv, ln, touch, chmod,
//! and readlink, realpath, stat, mktemp.

use super::HasArg::{No, Optional, Yes};
use super::{LongOpt, ask, base, err, fail, getopt, join, qf, quote, usage_hint};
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
#[must_use]
fn say(name: &str, mut line: String) -> i32 {
    line.push('\n');
    i32::from(!super::write_output(name, line.as_bytes()))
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
                            status |=
                                say("mkdir", format!("mkdir: created directory {}", qf(&cur)));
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
                    status |= say("mkdir", format!("mkdir: created directory {}", qf(&d)));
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
            status |= say("rmdir", format!("rmdir: removing directory, {}", qf(&d)));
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
                status |= say("rmdir", format!("rmdir: removing directory, {}", qf(&p)));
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
    one_file_system: bool,
}

fn root_warning(name: &str, path: &[u8]) {
    if path == b"/" {
        err(name, "it is dangerous to operate recursively on '/'");
    } else {
        err(
            name,
            format!(
                "it is dangerous to operate recursively on {} (same as '/')",
                qf(path)
            ),
        );
    }
    err(name, "use --no-preserve-root to override this failsafe");
}

fn protected_root(name: &str, protect: bool) -> Result<Option<fs::Metadata>, i32> {
    if !protect {
        return Ok(None);
    }
    fs::metadata(&b"/"[..]).map(Some).map_err(|e| {
        fail(name, b"/", e);
        1
    })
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

/// Removes a non-directory. Returns (removed, failed) so a reporting
/// error does not prevent removal of the now-empty parent.
fn rm_file(o: &RmOpts, p: &[u8], m: &fs::Metadata) -> (bool, bool) {
    if o.interactive && !ask(&format!("rm: remove {} {}? ", kind_name(m), qf(p))) {
        return (false, false);
    }
    match fs::remove_file(p) {
        Ok(()) => (
            true,
            o.verbose && say("rm", format!("removed {}", qf(p))) != 0,
        ),
        Err(e) => {
            err(
                "rm",
                format!("cannot remove {}: {}", qf(p), sys::strerror(e)),
            );
            (false, true)
        }
    }
}

/// Removes a directory and what is in it. Returns (removed, failed).
fn rm_tree(o: &RmOpts, p: &[u8], device: u64) -> (bool, bool) {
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
        let (gone, bad) = if o.one_file_system && m.device() != device {
            err(
                "rm",
                format!("skipping {}, since it's on a different device", qf(&c)),
            );
            (false, true)
        } else if m.is_dir() {
            rm_tree(o, &c, device)
        } else {
            rm_file(o, &c, &m)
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
                failed |= say("rm", format!("removed directory {}", qf(p))) != 0;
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
        one_file_system: false,
    };
    let mut once = false;
    let mut preserve_root = true;
    let mut preserve_mounts = false;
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
            b'x' => o.one_file_system = true,
            b'N' => {
                preserve_root = false;
                preserve_mounts = false;
            }
            b'P' => {
                preserve_root = true;
                preserve_mounts = match v.as_deref() {
                    None => false,
                    Some(b"all") => true,
                    Some(arg) => {
                        err(
                            "rm",
                            format!("unrecognized --preserve-root argument: {}", qf(arg)),
                        );
                        return 1;
                    }
                }
            }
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
    let Ok(root) = protected_root("rm", preserve_root && o.recursive) else {
        return 1;
    };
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
        if root.as_ref().is_some_and(|r| same_inode(&m, r)) {
            root_warning("rm", &p);
            status = 1;
            continue;
        }
        if m.is_dir() {
            if o.recursive {
                if preserve_mounts
                    && !fs::metadata(parent_dir(trim_slashes(&p)))
                        .is_ok_and(|parent| parent.device() == m.device())
                {
                    err(
                        "rm",
                        format!(
                            "skipping {}, since it's on a different device from its parent",
                            qf(&p)
                        ),
                    );
                    status = 1;
                    continue;
                }
                if rm_tree(&o, &p, m.device()).1 {
                    status = 1;
                }
            } else if o.dir {
                if o.interactive && !ask(&format!("rm: remove directory {}? ", qf(&p))) {
                    continue;
                }
                match fs::remove_dir(&p[..]) {
                    Ok(()) => {
                        if o.verbose {
                            status |= say("rm", format!("removed directory {}", qf(&p)));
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
        } else if rm_file(&o, &p, &m).1 {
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

fn same_inode(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    (a.device(), a.inode()) == (b.device(), b.inode())
}

fn parent_dir(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|&b| b == b'/') {
        Some(i) => &path[..i.max(1)],
        None => b".",
    }
}

/// A new file beside its eventual destination. `sed -i` and `install`
/// only publish it after writing and closing the file successfully.
pub(super) struct PendingFile(pub(super) Vec<u8>);

impl PendingFile {
    pub(super) fn create(dst: &[u8], backup: Option<&[u8]>) -> Result<(Self, i32), sys::Error> {
        let opts = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600);
        let dir = parent_dir(dst);
        for n in 0..128 {
            let path = join(dir, format!(".azsh-{}-{n}", sys::getpid()).as_bytes());
            if base(&path) == base(dst) || backup.is_some_and(|b| same_entry(&path, b)) {
                continue;
            }
            match fs::open(&path[..], &opts) {
                Ok(h) => return Ok((Self(path), sys::into_raw(h))),
                Err(e) if e.raw_os_error() == EEXIST => continue,
                Err(e) => return Err(e),
            }
        }
        Err(errno(EEXIST))
    }

    pub(super) fn replace(mut self, name: &str, dst: &[u8], backup: Option<&[u8]>) -> bool {
        if let Some(b) = backup
            && let Err(e) = fs::rename(dst, b)
        {
            err(
                name,
                format!(
                    "cannot backup {} as {}: {}",
                    qf(dst),
                    qf(b),
                    sys::strerror(e)
                ),
            );
            return false;
        }
        if let Err(e) = fs::rename(&self.0[..], dst) {
            err(
                name,
                format!(
                    "cannot rename {} to {}: {}",
                    qf(&self.0),
                    qf(dst),
                    sys::strerror(e)
                ),
            );
            if let Some(b) = backup
                && let Err(e) = fs::rename(b, dst)
            {
                err(
                    name,
                    format!(
                        "cannot restore {} from {}: {}",
                        qf(dst),
                        qf(b),
                        sys::strerror(e)
                    ),
                );
            }
            return false;
        }
        self.0.clear();
        true
    }
}

impl Drop for PendingFile {
    fn drop(&mut self) {
        if !self.0.is_empty() {
            let _ = fs::remove_file(&self.0[..]);
        }
    }
}

/// Write a private file beside the destination and publish it only
/// after a successful close. As with `sed -i`, other hard links keep
/// the old contents and permissions.
pub(crate) fn write_replacement(dst: &[u8], data: &[u8]) -> sys::Result<()> {
    let (mut pending, fd) = PendingFile::create(dst, None)?;
    sys::write_all(fd, data).and(sys::close_checked(fd))?;
    fs::rename(&pending.0[..], dst)?;
    pending.0.clear();
    Ok(())
}

/// Distinguish two hard links from two spellings of the same directory
/// entry. Unlinking the latter would remove the source as well.
fn same_entry(a: &[u8], b: &[u8]) -> bool {
    base(a) == base(b)
        && matches!((fs::metadata(parent_dir(a)), fs::metadata(parent_dir(b))),
            (Ok(ap), Ok(bp)) if same_inode(&ap, &bp))
}

/// Replacing a separate hard link is fine, but the source can also be
/// a symlink whose target would disappear when the destination is removed.
fn removes_source(src: &[u8], dst: &[u8], sm: &fs::Metadata, dm: &fs::Metadata) -> bool {
    same_entry(src, dst)
        || (same_inode(sm, dm) && fs::canonicalize_vec(src).is_ok_and(|p| same_entry(&p, dst)))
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
    guard: Option<Guard>,
    ancestors: Vec<(u64, u64)>,
    one_file_system: bool,
    remove_destination: bool,
    preserve_links: bool,
    /// Destination of the first copy of each source inode.
    links: std::collections::HashMap<(u64, u64), Vec<u8>>,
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
    transfer(name, src, dst, input, out)
}

/// Copy and close both descriptors, attributing errors to the caller's
/// original paths even when writing to a temporary file.
fn transfer(name: &str, src: &[u8], dst: &[u8], input: i32, out: i32) -> bool {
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
    if let Err(e) = sys::close_checked(out) {
        err(
            name,
            format!("error closing {}: {}", qf(dst), sys::strerror(e)),
        );
        return false;
    }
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
fn copy_one(o: &mut CpOpts, src: &[u8], dst: &[u8]) -> bool {
    let top = o.ancestors.is_empty();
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
    let id = (sm.device(), sm.inode());
    if sm.is_dir() {
        if !o.recursive {
            err(
                name,
                format!("-r not specified; omitting directory {}", qf(src)),
            );
            return false;
        }
        if dm_follow.as_ref().is_some_and(|m| same_inode(&sm, m)) {
            err(
                name,
                format!("{} and {} are the same file", qf(src), qf(dst)),
            );
            return false;
        }
        if o.ancestors.contains(&id) {
            err(
                name,
                format!("cannot copy cyclic symbolic link {}", qf(src)),
            );
            return false;
        }
        let looping = top && inside(src, dst);
        if let Some((dev, ino, s0, d0)) = &o.guard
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
            o.guard = Some((m.device(), m.inode(), src.to_vec(), dst.to_vec()));
        }
        let mut ok = !o.verbose || say(name, format!("{} -> {}", qf(src), qf(dst))) == 0;
        // -x still creates the mount point, without copying its contents.
        if !o.one_file_system || o.ancestors.last().is_none_or(|p| p.0 == sm.device()) {
            let mut names = Vec::new();
            match fs::Dir::open(src) {
                Ok(mut d) => {
                    loop {
                        let e = match d.next() {
                            Ok(Some(e)) => e,
                            Ok(None) => break,
                            Err(e) => {
                                err(
                                    name,
                                    format!("reading directory {}: {}", qf(src), sys::strerror(e)),
                                );
                                return false;
                            }
                        };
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
            o.ancestors.push(id);
            for (_, n) in names {
                ok &= copy_one(o, &join(src, &n), &join(dst, &n));
            }
            o.ancestors.pop();
        }
        if top {
            o.guard = None;
        }
        if o.mode || o.times || o.owner {
            preserve(o, dst, &sm, false);
        } else if created {
            let m = sm.raw_mode() & 0o7777 & !umask();
            let _ = fs::set_permissions(dst, fs::Permissions::from_mode(m));
        }
        return ok;
    }
    if let Some(d) = &dm {
        if o.hard && same_inode(&sm, d) {
            return true;
        }
        if removes_source(src, dst, &sm, d)
            || (!o.remove_destination && dm_follow.as_ref().is_some_and(|m| same_inode(&sm, m)))
            || (sm.is_symlink() && fs::metadata(src).is_ok_and(|m| same_inode(&m, d)))
        {
            err(
                name,
                format!("{} and {} are the same file", qf(src), qf(dst)),
            );
            return false;
        }
        if dm_follow.as_ref().is_some_and(|m| m.is_dir()) {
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
        if o.update && dm_follow.as_ref().unwrap_or(d).modified() >= sm.modified() {
            return true;
        }
    }
    let fifo = sm.raw_mode() & 0o170000 == 0o010000 && o.recursive;
    let remember =
        o.preserve_links && !o.hard && !o.soft && (sm.links() > 1 || follow || name == "mv");
    let previous = o.links.get(&id);
    if let Some(first) = previous
        && same_entry(first, dst)
    {
        return true;
    }
    let mut report_status = 0;
    if let Some(d) = &dm {
        let unlink = o.remove_destination
            || previous.is_some()
            || if o.soft || o.hard {
                o.force || o.clobber == Clobber::Ask
            } else {
                sm.is_symlink() || fifo || (o.preserve_links && d.links() > 1)
            };
        if unlink {
            if let Err(e) = fs::remove_file(dst) {
                err(
                    name,
                    format!("cannot remove {}: {}", qf(dst), sys::strerror(e)),
                );
                return false;
            }
            if o.verbose {
                report_status = say(name, format!("removed {}", qf(dst)));
            }
        } else if d.is_symlink() && dm_follow.is_none() && !o.hard && !o.soft {
            err(
                name,
                format!("not writing through dangling symlink {}", qf(dst)),
            );
            return false;
        }
    }
    let create = |what: &str, r: Result<(), sys::Error>| -> bool {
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
    let ok = if let Some(first) = previous {
        create("hard link", fs::hard_link(&first[..], dst))
    } else if o.hard || o.soft {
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
                    format!(
                        "cannot create {what} {} to {}: {}",
                        qf(dst),
                        qf(src),
                        sys::strerror(e)
                    ),
                );
                false
            }
        }
    } else if sm.is_symlink() {
        match fs::read_link_vec(src) {
            Ok(t) => create("symbolic link", fs::symlink(&t[..], dst)),
            Err(e) => {
                err(
                    name,
                    format!(
                        "cannot read symbolic link {}: {}",
                        qf(src),
                        sys::strerror(e)
                    ),
                );
                false
            }
        }
    } else if fifo {
        create("fifo", fs::unix::mkfifo(dst, sm.raw_mode() & 0o777))
    } else {
        copy_bytes(name, src, dst, sm.raw_mode(), o.force)
    };
    if ok && !o.hard && !o.soft && previous.is_none() {
        preserve(o, dst, &sm, sm.is_symlink());
        if remember {
            o.links.insert(id, dst.to_vec());
        }
    }
    if ok && o.verbose && report_status == 0 {
        report_status = say(name, format!("{} -> {}", qf(src), qf(dst)));
    }
    ok && report_status == 0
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
        ("remove-destination", b'3', No),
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
        guard: None,
        ancestors: Vec::new(),
        one_file_system: false,
        remove_destination: false,
        preserve_links: false,
        links: std::collections::HashMap::new(),
    };
    let mut target = None;
    let mut no_target = false;
    let is_root = oscall::process::linux::effective_user_id() == 0;
    for (c, v) in &opts {
        match c {
            b'a' => {
                o.recursive = true;
                o.preserve_links = true;
                o.deref = b'P';
                o.mode = true;
                o.times = true;
                o.owner = is_root;
            }
            b'd' => {
                o.preserve_links = true;
                o.deref = b'P';
            }
            b'P' => o.deref = b'P',
            b'x' => o.one_file_system = true,
            b'3' => o.remove_destination = true,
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
                        b"links" => o.preserve_links = on,
                        b"all" => {
                            o.preserve_links = on;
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
        if !copy_one(&mut o, &s, &d) {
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
    let mut o = CpOpts {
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
        guard: None,
        ancestors: Vec::new(),
        one_file_system: false,
        remove_destination: false,
        preserve_links: true,
        links: std::collections::HashMap::new(),
    };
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
                // Match rename's replacement semantics. A nonempty target
                // directory must stop the move, and a file may have other
                // links whose contents must survive the replacement.
                let removed = if sm.is_dir() {
                    fs::remove_dir(&d[..])
                } else {
                    fs::remove_file(&d[..])
                };
                if let Err(e) = removed
                    && e.raw_os_error() != ENOENT
                {
                    err(
                        "mv",
                        format!(
                            "inter-device move failed: {} to {}; unable to remove target: {}",
                            qf(&s),
                            qf(&d),
                            sys::strerror(e)
                        ),
                    );
                    status = 1;
                    continue;
                }
                if !copy_one(&mut o, &s, &d) {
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
            status |= say("mv", format!("renamed {} -> {}", qf(&s), qf(&d)));
        }
    }
    status
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BackupKind {
    Disabled,
    Simple,
    Existing,
    Numbered,
}

struct Backups {
    kind: BackupKind,
    suffix: Vec<u8>,
}

impl Backups {
    fn parse(name: &str, opts: &[(u8, Option<Vec<u8>>)]) -> Option<Self> {
        let mut enabled = false;
        let mut control = None;
        let mut suffix = None;
        for (c, arg) in opts {
            match c {
                b'b' | b'B' => {
                    enabled = true;
                    if arg.is_some() {
                        control = arg.clone();
                    }
                }
                b'S' => {
                    enabled = true;
                    suffix = arg.clone();
                }
                _ => {}
            }
        }
        let suffix = suffix
            .or_else(|| super::getenv(b"SIMPLE_BACKUP_SUFFIX"))
            .filter(|s| !s.is_empty() && !s.contains(&b'/'))
            .unwrap_or_else(|| b"~".to_vec());
        let control = control
            .or_else(|| super::getenv(b"VERSION_CONTROL"))
            .unwrap_or_default();
        let kind = if !enabled {
            BackupKind::Disabled
        } else if control.is_empty() {
            BackupKind::Existing
        } else {
            let mut choices = [
                ("none", BackupKind::Disabled),
                ("off", BackupKind::Disabled),
                ("simple", BackupKind::Simple),
                ("never", BackupKind::Simple),
                ("existing", BackupKind::Existing),
                ("nil", BackupKind::Existing),
                ("numbered", BackupKind::Numbered),
                ("t", BackupKind::Numbered),
            ]
            .into_iter()
            .filter(|(key, _)| key.as_bytes().starts_with(&control));
            match (choices.next(), choices.next()) {
                (Some((_, kind)), None) => kind,
                _ => {
                    usage(
                        name,
                        format!("invalid argument {} for 'backup type'", qf(&control)),
                    );
                    return None;
                }
            }
        };
        Some(Self { kind, suffix })
    }

    fn path(&self, dst: &[u8]) -> Result<Option<Vec<u8>>, sys::Error> {
        if self.kind == BackupKind::Disabled {
            return Ok(None);
        }
        let mut path = dst.to_vec();
        if self.kind != BackupKind::Simple {
            let mut prefix = base(dst).to_vec();
            prefix.extend_from_slice(b".~");
            let mut dir = fs::Dir::open(parent_dir(dst))?;
            let mut last = 0u64;
            while let Some(entry) = dir.next()? {
                if let Some(digits) = entry
                    .name()
                    .strip_prefix(&prefix[..])
                    .and_then(|s| s.strip_suffix(b"~"))
                    && !digits.starts_with(b"0")
                    && digits.iter().all(u8::is_ascii_digit)
                    && let Some(n) = super::number::<u64>(digits)
                {
                    last = last.max(n);
                }
            }
            if last != 0 || self.kind == BackupKind::Numbered {
                let next = last.checked_add(1).ok_or_else(|| errno(EEXIST))?;
                path.extend_from_slice(format!(".~{next}~").as_bytes());
                return Ok(Some(path));
            }
        }
        path.extend_from_slice(&self.suffix);
        Ok(Some(path))
    }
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
    let Some(backups) = Backups::parse("ln", &opts) else {
        return 1;
    };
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
            b't' => target = v.clone(),
            _ => {}
        }
    }
    let backup = backups.kind != BackupKind::Disabled;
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
            if (force || interactive || backup) && !(symbolic && backup) && same_entry(&s, &d) {
                err("ln", format!("{} and {} are the same file", qf(&s), qf(&d)));
                status = 1;
                continue;
            }
            if backup {
                let b = match backups.path(&d) {
                    Ok(Some(b)) => b,
                    Ok(None) => unreachable!(),
                    Err(e) => {
                        fail("ln", &d, e);
                        status = 1;
                        continue;
                    }
                };
                if same_entry(&s, &b) {
                    err(
                        "ln",
                        format!("backing up {} might destroy source {}", qf(&d), qf(&s)),
                    );
                    status = 1;
                    continue;
                }
                if let Err(e) = fs::rename(&d[..], &b[..]) {
                    err(
                        "ln",
                        format!("cannot backup {}: {}", qf(&d), sys::strerror(e)),
                    );
                    status = 1;
                    continue;
                }
            } else if force || interactive {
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
                    status |= say("ln", format!("{} {arrow} {}", qf(&d), qf(&link_target)));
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
    root: Option<fs::Metadata>,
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
    if o.root.as_ref().is_some_and(|r| same_inode(&m, r)) {
        root_warning("chmod", path);
        return 1;
    }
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
                    status |= say(
                        "chmod",
                        format!("mode of {} retained as {}", qf(path), mode_desc(new)),
                    );
                } else {
                    status |= say(
                        "chmod",
                        format!(
                            "mode of {} changed from {} to {}",
                            qf(path),
                            mode_desc(old),
                            mode_desc(new)
                        ),
                    );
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
        root: None,
    };
    let mut preserve_root = false;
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
                b"preserve-root" => preserve_root = true,
                b"no-preserve-root" => preserve_root = false,
                b"dereference" | b"no-dereference" => {}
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
    let Ok(root) = protected_root("chmod", preserve_root && o.recursive) else {
        return 1;
    };
    o.root = root;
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

/// `readlink [-f|-e|-m] [-n] [-q|-s|-v] [-z] FILE...`
pub fn readlink(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("canonicalize", b'f', No),
        ("canonicalize-existing", b'e', No),
        ("canonicalize-missing", b'm', No),
        ("no-newline", b'n', No),
        ("quiet", b'q', No),
        ("silent", b's', No),
        ("verbose", b'v', No),
        ("zero", b'z', No),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, ops)) = getopt("readlink", argv, "efmnqsvz", LONG, false) else {
        return 1;
    };
    if let Some(r) = help_or_version("readlink", &opts, "[OPTION]... FILE...") {
        return r;
    }
    let mut need = None;
    let (mut no_newline, mut verbose, mut zero) = (false, false, false);
    for (c, _) in &opts {
        match c {
            b'e' => need = Some(Need::All),
            b'f' => need = Some(Need::Parent),
            b'm' => need = Some(Need::Nothing),
            b'n' => no_newline = true,
            b'q' | b's' => verbose = false,
            b'v' => verbose = true,
            b'z' => zero = true,
            _ => {}
        }
    }
    if ops.is_empty() {
        return usage("readlink", "missing operand");
    }
    if no_newline && ops.len() > 1 {
        err("readlink", "ignoring --no-newline with multiple arguments");
        no_newline = false;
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
                if !no_newline {
                    out.push(if zero { 0 } else { b'\n' });
                }
            }
            Err(e) => {
                status = 1;
                if verbose {
                    if !super::write_output("readlink", &out) {
                        return 1;
                    }
                    out.clear();
                    fail("readlink", p, e);
                }
            }
        }
    }
    if !super::write_output("readlink", &out) {
        return 1;
    }
    status
}

/// `realpath [-e|-m] [-L|-P|-s] [-q] [-z] [--relative-to=DIR]
/// [--relative-base=DIR] FILE...`
pub fn realpath(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("canonicalize-existing", b'e', No),
        ("canonicalize-missing", b'm', No),
        ("logical", b'L', No),
        ("physical", b'P', No),
        ("quiet", b'q', No),
        ("relative-to", 0x80, Yes),
        ("relative-base", 0x81, Yes),
        ("strip", b's', No),
        ("no-symlinks", b's', No),
        ("zero", b'z', No),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, ops)) = getopt("realpath", argv, "eLmPqsz", LONG, false) else {
        return 1;
    };
    if let Some(r) = help_or_version("realpath", &opts, "[OPTION]... FILE...") {
        return r;
    }
    let mut need = Need::Parent;
    let (mut follow, mut quiet, mut zero, mut logical) = (true, false, false, false);
    let mut rel_to: Option<Vec<u8>> = None;
    let mut rel_base: Option<Vec<u8>> = None;
    for (c, v) in &opts {
        match c {
            b'e' => need = Need::All,
            b'm' => need = Need::Nothing,
            b's' => follow = false,
            b'L' => logical = true,
            b'P' => {
                logical = false;
                follow = true;
            }
            b'q' => quiet = true,
            b'z' => zero = true,
            0x80 => rel_to = v.clone(),
            0x81 => rel_base = v.clone(),
            _ => {}
        }
    }
    if ops.is_empty() {
        return usage("realpath", "missing operand");
    }
    let resolve = |p: &[u8]| -> Result<Vec<u8>, sys::Error> {
        if logical {
            // `..` before links: resolve the path as written first.
            let abs = if p.starts_with(b"/") {
                p.to_vec()
            } else {
                join(&sys::getcwd()?, p)
            };
            let lexical = canonical(&abs, Need::Nothing, false)?;
            canonical(&lexical, need, follow)
        } else {
            canonical(p, need, follow)
        }
    };
    let to = match &rel_to {
        Some(d) => match resolve(d) {
            Ok(t) => Some(t),
            Err(e) => {
                fail("realpath", d, e);
                return 1;
            }
        },
        None => None,
    };
    let base_dir = match &rel_base {
        Some(d) => match resolve(d) {
            Ok(t) => Some(t),
            Err(e) => {
                fail("realpath", d, e);
                return 1;
            }
        },
        None => None,
    };
    let under = |p: &[u8], d: &[u8]| {
        p == d || d == b"/" || (p.starts_with(d) && p.get(d.len()) == Some(&b'/'))
    };
    let mut status = 0;
    let mut out = Vec::new();
    for p in &ops {
        match resolve(p) {
            Ok(t) => {
                let shown = match (&to, &base_dir) {
                    (Some(to), Some(b)) if under(&t, b) && under(to, b) => relative(to, &t),
                    (Some(to), None) => relative(to, &t),
                    (None, Some(b)) if under(&t, b) => relative(b, &t),
                    _ => t,
                };
                out.extend_from_slice(&shown);
                out.push(if zero { 0 } else { b'\n' });
            }
            Err(e) => {
                status = 1;
                if !quiet {
                    if !super::write_output("realpath", &out) {
                        return 1;
                    }
                    out.clear();
                    fail("realpath", p, e);
                }
            }
        }
    }
    if !super::write_output("realpath", &out) {
        return 1;
    }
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

/// A user or group name, `UNKNOWN` when there is none.
fn id_name_of(id: u32, file: &str) -> Vec<u8> {
    std::fs::read(file)
        .ok()
        .and_then(|d| {
            d.split(|&b| b == b'\n').find_map(|l| {
                let f: Vec<&[u8]> = l.split(|&b| b == b':').collect();
                (f.len() > 2 && f[2] == id.to_string().as_bytes()).then(|| f[0].to_vec())
            })
        })
        .unwrap_or_else(|| b"UNKNOWN".to_vec())
}

/// A file name as `%N` shows it: in `$QUOTING_STYLE` (shell-escape-always
/// by default).
fn stat_quote(name: &[u8]) -> Vec<u8> {
    match super::getenv(b"QUOTING_STYLE").as_deref() {
        Some(b"literal") => name.to_vec(),
        Some(b"c") | Some(b"escape") => {
            let mut v = b"\"".to_vec();
            for &c in name {
                if c == b'"' || c == b'\\' {
                    v.push(b'\\');
                }
                v.push(c);
            }
            v.push(b'"');
            v
        }
        _ => qf(name).into_bytes(),
    }
}

/// The mount (point, type) holding `path`, from `/proc/self/mounts`.
fn mount_of(path: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let full = canonical(path, Need::Nothing, true).ok()?;
    let data = std::fs::read("/proc/self/mounts").ok()?;
    let mut best: Option<(Vec<u8>, Vec<u8>)> = None;
    for l in data.split(|&b| b == b'\n') {
        let f: Vec<&[u8]> = l.split(|&b| b == b' ').collect();
        if f.len() < 3 {
            continue;
        }
        // `\040` and friends in mount points.
        let mut point = Vec::new();
        let mut k = 0;
        while k < f[1].len() {
            if f[1][k] == b'\\'
                && k + 3 < f[1].len()
                && let Ok(v) = u8::from_str_radix(&String::from_utf8_lossy(&f[1][k + 1..k + 4]), 8)
            {
                point.push(v);
                k += 4;
                continue;
            }
            point.push(f[1][k]);
            k += 1;
        }
        let inside = full == point
            || point == b"/"
            || (full.starts_with(&point) && full.get(point.len()) == Some(&b'/'));
        if inside && best.as_ref().is_none_or(|b| point.len() >= b.0.len()) {
            best = Some((point, f[2].to_vec()));
        }
    }
    best
}

/// `statfs` of `path` for df: blocks, free, available, files, free
/// files, fragment size.
pub(super) fn statfs_info(path: &[u8]) -> Result<(u64, u64, u64, u64, u64, u64), sys::Error> {
    let f = statfs(path)?;
    Ok((
        f.blocks,
        f.bfree,
        f.bavail,
        f.files,
        f.ffree,
        f.frsize.max(1),
    ))
}

/// `path` made absolute, links resolved.
pub(super) fn canonical_path(path: &[u8]) -> Option<Vec<u8>> {
    canonical(path, Need::Nothing, true).ok()
}

/// The type of the filesystem holding `path` (`find -fstype`, `%F`).
pub(super) fn mount_type(path: &[u8]) -> Option<Vec<u8>> {
    mount_of(path).map(|m| m.1)
}

/// [`pad_field`] for `find -printf`.
pub(super) fn pad_text(
    text: &[u8],
    flags: &[u8],
    width: Option<usize>,
    prec: Option<usize>,
    numeric: bool,
) -> Vec<u8> {
    pad_field(text, flags, width, prec, numeric)
}

/// Pads `text` as printf would with `flags`, `width` and `prec`
/// (`numeric`: precision is a minimum of digits, `0` pads with zeros).
fn pad_field(
    text: &[u8],
    flags: &[u8],
    width: Option<usize>,
    prec: Option<usize>,
    numeric: bool,
) -> Vec<u8> {
    let mut t = text.to_vec();
    if let Some(p) = prec {
        if numeric {
            let neg = t.first() == Some(&b'-');
            let digits = t.len() - usize::from(neg);
            if digits < p {
                let mut v = if neg { b"-".to_vec() } else { Vec::new() };
                v.extend(std::iter::repeat_n(b'0', p - digits));
                v.extend_from_slice(&t[usize::from(neg)..]);
                t = v;
            }
        } else {
            t.truncate(p);
        }
    }
    let Some(w) = width else {
        return t;
    };
    let len = String::from_utf8_lossy(&t).chars().count();
    if len >= w {
        return t;
    }
    let fill = w - len;
    if flags.contains(&b'-') {
        t.extend(std::iter::repeat_n(b' ', fill));
        t
    } else if numeric && flags.contains(&b'0') && prec.is_none() {
        let sign = usize::from(matches!(t.first(), Some(b'-' | b'+' | b' ')));
        let mut v = t[..sign].to_vec();
        v.extend(std::iter::repeat_n(b'0', fill));
        v.extend_from_slice(&t[sign..]);
        v
    } else {
        let mut v = vec![b' '; fill];
        v.extend_from_slice(&t);
        v
    }
}

/// What a filesystem `statfs` reports (`stat -f`).
struct FsInfo {
    kind: u64,
    bsize: u64,
    blocks: u64,
    bfree: u64,
    bavail: u64,
    files: u64,
    ffree: u64,
    fsid: u64,
    namelen: u64,
    frsize: u64,
}

#[cfg(target_pointer_width = "64")]
fn statfs(path: &[u8]) -> Result<FsInfo, sys::Error> {
    let mut p = path.to_vec();
    p.push(0);
    let mut buf = [0u64; 15];
    // SAFETY: statfs writes a `struct statfs` (120 bytes on 64-bit
    // Linux) into `buf`, which is that big; `p` is NUL-terminated.
    unsafe { oscall::raw::linux::syscall!(STATFS, p.as_ptr(), buf.as_mut_ptr()) }?;
    Ok(FsInfo {
        kind: buf[0],
        bsize: buf[1],
        blocks: buf[2],
        bfree: buf[3],
        bavail: buf[4],
        files: buf[5],
        ffree: buf[6],
        fsid: (buf[7] & 0xffff_ffff) << 32 | buf[7] >> 32,
        namelen: buf[8],
        frsize: buf[9],
    })
}

#[cfg(not(target_pointer_width = "64"))]
fn statfs(path: &[u8]) -> Result<FsInfo, sys::Error> {
    let s = fs::space(path)?;
    use oscall::fs::unix::SpaceExt as _;
    Ok(FsInfo {
        kind: 0,
        bsize: 4096,
        blocks: s.total() / 4096,
        bfree: s.free() / 4096,
        bavail: s.available() / 4096,
        files: s.files(),
        ffree: s.files_free(),
        fsid: 0,
        namelen: 255,
        frsize: 4096,
    })
}

/// The name `stat -f` gives a filesystem type.
fn fs_type_name(kind: u64, path: &[u8]) -> String {
    let name = match kind {
        0x9123_683e => "btrfs",
        0xef53 => "ext2/ext3",
        0x0102_1994 => "tmpfs",
        0x9fa0 => "proc",
        0x6265_6572 => "sysfs",
        0x5846_5342 => "xfs",
        0x6969 => "nfs",
        0x794c_7630 => "overlayfs",
        0x1cd1 => "devpts",
        0x4d44 => "msdos",
        0x2fc1_2fc1 => "zfs",
        0x6367_7270 => "cgroup2fs",
        0x0027_e0eb => "cgroupfs",
        0xf2f5_2010 => "f2fs",
        0x6573_5546 => "fuseblk",
        0x6573_5543 => "fusectl",
        0x8584_58f6 => "ramfs",
        0x7371_7368 => "squashfs",
        0x9660 => "isofs",
        0xcafe_4a11 => "bpf_fs",
        0x6462_6720 => "debugfs",
        0x7363_6673 => "securityfs",
        0x9584_58f6 => "hugetlbfs",
        0x1980_0202 => "mqueue",
        0x0187 => "autofs",
        0x2011_bab0 => "exfat",
        0x5346_544e => "ntfs",
        0x6e73_6673 => "nsfs",
        0x7472_6163 => "tracefs",
        0xf97c_ff8c => "selinux",
        0 => {
            return mount_of(path).map_or_else(
                || "UNKNOWN".into(),
                |m| String::from_utf8_lossy(&m.1).into_owned(),
            );
        }
        _ => return format!("UNKNOWN (0x{kind:x})"),
    };
    name.into()
}

/// Expands a `stat` format for a file (`fs`: None) or a filesystem.
fn stat_expand(
    fmt: &[u8],
    path: &[u8],
    m: Option<&std::fs::Metadata>,
    fsinfo: Option<&FsInfo>,
    escapes: bool,
) -> Vec<u8> {
    use std::os::unix::fs::MetadataExt;
    let mut out = Vec::new();
    let mut i = 0;
    while i < fmt.len() {
        let c = fmt[i];
        i += 1;
        if escapes && c == b'\\' && i < fmt.len() {
            let e = fmt[i];
            i += 1;
            match e {
                b'n' => out.push(b'\n'),
                b't' => out.push(b'\t'),
                b'\\' => out.push(b'\\'),
                b'"' => out.push(b'"'),
                b'a' => out.push(7),
                b'b' => out.push(8),
                b'e' => out.push(27),
                b'f' => out.push(12),
                b'r' => out.push(b'\r'),
                b'v' => out.push(11),
                b'0'..=b'7' => {
                    let mut v = u32::from(e - b'0');
                    let mut k = 0;
                    while k < 2 && i < fmt.len() && (b'0'..=b'7').contains(&fmt[i]) {
                        v = v * 8 + u32::from(fmt[i] - b'0');
                        i += 1;
                        k += 1;
                    }
                    out.push(v as u8);
                }
                b'x' => {
                    let mut v = 0u32;
                    let mut k = 0;
                    while k < 2 && i < fmt.len() && fmt[i].is_ascii_hexdigit() {
                        v = v * 16 + (fmt[i] as char).to_digit(16).unwrap_or(0);
                        i += 1;
                        k += 1;
                    }
                    if k == 0 {
                        out.extend_from_slice(b"\\x");
                    } else {
                        out.push(v as u8);
                    }
                }
                other => {
                    out.push(b'\\');
                    out.push(other);
                }
            }
            continue;
        }
        if c != b'%' {
            out.push(c);
            continue;
        }
        let start = i - 1;
        let mut flags = Vec::new();
        while i < fmt.len() && b"-+ #0'I".contains(&fmt[i]) {
            flags.push(fmt[i]);
            i += 1;
        }
        let mut width = None;
        while i < fmt.len() && fmt[i].is_ascii_digit() {
            width = Some(width.unwrap_or(0) * 10 + usize::from(fmt[i] - b'0'));
            i += 1;
        }
        let mut prec = None;
        if i < fmt.len() && fmt[i] == b'.' {
            i += 1;
            let mut p = 0;
            while i < fmt.len() && fmt[i].is_ascii_digit() {
                p = p * 10 + usize::from(fmt[i] - b'0');
                i += 1;
            }
            prec = Some(p);
        }
        let Some(&d) = fmt.get(i) else {
            out.extend_from_slice(&fmt[start..]);
            break;
        };
        i += 1;
        // %Hd %Ld %Hr %Lr: the major and minor parts of a device.
        let mut d = d;
        let mut part = 0u8;
        if (d == b'H' || d == b'L') && matches!(fmt.get(i), Some(b'd' | b'r')) {
            part = d;
            d = fmt[i];
            i += 1;
        }
        let num = |v: String| (v.into_bytes(), true);
        let txt = |v: Vec<u8>| (v, false);
        let (val, numeric): (Vec<u8>, bool) = match (m, fsinfo) {
            (_, _) if d == b'%' => {
                out.push(b'%');
                continue;
            }
            (Some(m), None) => {
                let mode = m.mode();
                let time = |secs: i64, nanos: i64| -> (Vec<u8>, bool) {
                    match prec {
                        Some(p) if p > 0 => {
                            let frac = format!("{nanos:09}");
                            let frac = if p <= 9 {
                                frac[..p].to_string()
                            } else {
                                format!("{frac}{}", "0".repeat(p - 9))
                            };
                            (format!("{secs}.{frac}").into_bytes(), false)
                        }
                        _ => (secs.to_string().into_bytes(), true),
                    }
                };
                let dev = |v: u64| match part {
                    b'H' => fs::unix::device_major(v).to_string(),
                    b'L' => fs::unix::device_minor(v).to_string(),
                    _ => v.to_string(),
                };
                match d {
                    b'n' => txt(path.to_vec()),
                    b'N' => {
                        let mut v = stat_quote(path);
                        if m.file_type().is_symlink()
                            && let Ok(t) = fs::read_link_vec(path)
                        {
                            v.extend_from_slice(b" -> ");
                            v.extend_from_slice(&stat_quote(&t));
                        }
                        txt(v)
                    }
                    b's' => num(m.len().to_string()),
                    b'a' => {
                        let v = format!("{:o}", mode & 0o7777);
                        if flags.contains(&b'#') {
                            num(format!("0{v}"))
                        } else {
                            num(v)
                        }
                    }
                    b'A' => txt(super::ls::mode_string_raw(mode, type_char(m)).into_bytes()),
                    b'f' => txt(format!("{mode:x}").into_bytes()),
                    b'F' => txt(type_name(m).as_bytes().to_vec()),
                    b'h' => num(m.nlink().to_string()),
                    b'i' => num(m.ino().to_string()),
                    b'u' => num(m.uid().to_string()),
                    b'g' => num(m.gid().to_string()),
                    b'U' => txt(id_name_of(m.uid(), "/etc/passwd")),
                    b'G' => txt(id_name_of(m.gid(), "/etc/group")),
                    b'b' => num(m.blocks().to_string()),
                    b'B' => num("512".into()),
                    b'o' => num(m.blksize().to_string()),
                    b'd' => num(dev(m.dev())),
                    b'D' => txt(format!("{:x}", m.dev()).into_bytes()),
                    b'r' => num(dev(m.rdev())),
                    b'R' => txt(format!("{:x}", m.rdev()).into_bytes()),
                    b't' => txt(format!("{:x}", fs::unix::device_major(m.rdev())).into_bytes()),
                    b'T' => txt(format!("{:x}", fs::unix::device_minor(m.rdev())).into_bytes()),
                    b'm' => txt(mount_of(path).map_or_else(|| b"?".to_vec(), |x| x.0)),
                    b'x' => txt(stat_time(m.atime(), m.atime_nsec()).into_bytes()),
                    b'y' => txt(stat_time(m.mtime(), m.mtime_nsec()).into_bytes()),
                    b'z' => txt(stat_time(m.ctime(), m.ctime_nsec()).into_bytes()),
                    b'w' => match m.created() {
                        Ok(t) => {
                            let d = t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
                            txt(stat_time(d.as_secs() as i64, i64::from(d.subsec_nanos()))
                                .into_bytes())
                        }
                        Err(_) => txt(b"-".to_vec()),
                    },
                    b'W' => match m.created() {
                        Ok(t) => {
                            let d = t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
                            time(d.as_secs() as i64, i64::from(d.subsec_nanos()))
                        }
                        Err(_) => num("0".into()),
                    },
                    b'X' => time(m.atime(), m.atime_nsec()),
                    b'Y' => time(m.mtime(), m.mtime_nsec()),
                    b'Z' => time(m.ctime(), m.ctime_nsec()),
                    b'C' => {
                        err(
                            "stat",
                            format!(
                                "failed to get security context of {}: Operation not supported",
                                qf(path)
                            ),
                        );
                        txt(b"?".to_vec())
                    }
                    _ => {
                        out.push(b'?');
                        out.push(d);
                        continue;
                    }
                }
            }
            (_, Some(f)) => match d {
                b'n' => txt(path.to_vec()),
                b'i' => txt(format!("{:x}", f.fsid).into_bytes()),
                b'l' => num(f.namelen.to_string()),
                b't' => txt(format!("{:x}", f.kind).into_bytes()),
                b'T' => txt(fs_type_name(f.kind, path).into_bytes()),
                b's' => num(f.bsize.to_string()),
                b'S' => num(f.frsize.to_string()),
                b'b' => num(f.blocks.to_string()),
                b'f' => num(f.bfree.to_string()),
                b'a' => num(f.bavail.to_string()),
                b'c' => num(f.files.to_string()),
                b'd' => num(f.ffree.to_string()),
                _ => {
                    out.push(b'?');
                    out.push(d);
                    continue;
                }
            },
            (None, None) => continue,
        };
        out.extend_from_slice(&pad_field(
            &val,
            &flags,
            width,
            prec.filter(|_| !matches!(d, b'X' | b'Y' | b'Z' | b'W')),
            numeric,
        ));
    }
    out
}

/// `stat [-L] [-f] [-t] [-c FORMAT | --printf FORMAT] FILE...`
pub fn stat(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("dereference", b'L', No),
        ("file-system", b'f', No),
        ("format", b'c', Yes),
        ("printf", 0x80, Yes),
        ("terse", b't', No),
        ("cached", 0x81, Yes),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, files)) = getopt("stat", argv, "Lfc:t", LONG, false) else {
        return 1;
    };
    if let Some(r) = help_or_version("stat", &opts, "[OPTION]... FILE...") {
        return r;
    }
    let (mut deref, mut filesystem, mut terse) = (false, false, false);
    let mut fmt: Option<(Vec<u8>, bool)> = None;
    for (c, v) in &opts {
        let v = v.clone().unwrap_or_default();
        match c {
            b'L' => deref = true,
            b'f' => filesystem = true,
            b't' => terse = true,
            b'c' => {
                let mut f = v;
                f.push(b'\n');
                fmt = Some((f, false));
            }
            0x80 => fmt = Some((v, true)),
            _ => {}
        }
    }
    if files.is_empty() {
        return usage("stat", "missing operand");
    }
    let mut status = 0;
    let mut out = Vec::new();
    for p in &files {
        if filesystem {
            let f = match statfs(p) {
                Ok(f) => f,
                Err(e) => {
                    if !super::write_output("stat", &out) {
                        return 1;
                    }
                    out.clear();
                    err(
                        "stat",
                        format!(
                            "cannot read file system information for {}: {}",
                            qf(p),
                            sys::strerror(e)
                        ),
                    );
                    status = 1;
                    continue;
                }
            };
            let (f_fmt, esc) = match &fmt {
                Some((f, e)) => (f.clone(), *e),
                None if terse => (b"%n %i %l %t %s %S %b %f %a %c %d\n".to_vec(), false),
                None => (
                    b"  File: \"%n\"\n    ID: %-8i Namelen: %-7l Type: %T\nBlock size: %-10s Fundamental block size: %S\nBlocks: Total: %-10b Free: %-10f Available: %a\nInodes: Total: %-10c Free: %d\n".to_vec(),
                    false,
                ),
            };
            out.extend_from_slice(&stat_expand(&f_fmt, p, None, Some(&f), esc));
            continue;
        }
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
                if !super::write_output("stat", &out) {
                    return 1;
                }
                out.clear();
                err(
                    "stat",
                    format!("cannot statx {}: {}", qf(p), sys::strerror(e)),
                );
                status = 1;
                continue;
            }
        };
        let (f, esc) = match &fmt {
            Some((f, e)) => (f.clone(), *e),
            None if terse => (
                b"%n %s %b %f %u %g %D %i %h %t %T %X %Y %Z %W %o\n".to_vec(),
                false,
            ),
            None => {
                use std::os::unix::fs::FileTypeExt;
                let ft = m.file_type();
                let dev_line = if ft.is_char_device() || ft.is_block_device() {
                    "Device: %Hd,%Ld\tInode: %-11i Links: %-5h Device type: %Hr,%Lr\n"
                } else {
                    "Device: %Hd,%Ld\tInode: %-11i Links: %h\n"
                };
                let f = format!(
                    "  File: %N\n  Size: %-10s\tBlocks: %-10b IO Block: %-6o %F\n{dev_line}Access: (%04a/%10.10A)  Uid: (%5u/%8U)   Gid: (%5g/%8G)\nAccess: %x\nModify: %y\nChange: %z\n Birth: %w\n"
                );
                (f.into_bytes(), false)
            }
        };
        out.extend_from_slice(&stat_expand(&f, p, Some(&m), None, esc));
    }
    if !super::write_output("stat", &out) {
        return 1;
    }
    status
}

// ---- mktemp -----------------------------------------------------------------------

/// `mktemp [-d] [-u] [-q] [-p DIR | -t] [--suffix=SUFF] [TEMPLATE]`
pub fn mktemp(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("directory", b'd', No),
        ("dry-run", b'u', No),
        ("quiet", b'q', No),
        ("suffix", 0x80, Yes),
        ("tmpdir", b'p', Optional),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, ops)) = getopt("mktemp", argv, "dp:qtuV", LONG, false) else {
        return 1;
    };
    if let Some(r) = help_or_version("mktemp", &opts, "[OPTION]... [TEMPLATE]") {
        return r;
    }
    let (mut dir_mode, mut dry, mut quiet, mut use_tmpdir, mut t_flag) =
        (false, false, false, false, false);
    let mut tmpdir: Option<Vec<u8>> = None;
    let mut suffix: Option<Vec<u8>> = None;
    for (c, v) in &opts {
        match c {
            b'd' => dir_mode = true,
            b'u' => dry = true,
            b'q' => quiet = true,
            b't' => {
                use_tmpdir = true;
                t_flag = true;
            }
            b'p' => {
                use_tmpdir = true;
                tmpdir = v.clone();
            }
            0x80 => suffix = v.clone(),
            _ => {}
        }
    }
    if ops.len() > 1 {
        return usage("mktemp", "too many templates");
    }
    let explicit = !ops.is_empty();
    let mut template = ops
        .first()
        .cloned()
        .unwrap_or_else(|| b"tmp.XXXXXXXXXX".to_vec());
    let complain = |msg: String| {
        if !quiet {
            err("mktemp", msg);
        }
        1
    };
    // What follows the last X's is a suffix.
    let mut suffix = suffix.unwrap_or_default();
    if suffix.is_empty() && !template.ends_with(b"X") {
        if let Some(last_x) = template.iter().rposition(|&b| b == b'X') {
            suffix = template[last_x + 1..].to_vec();
            template.truncate(last_x + 1);
        }
    } else if !suffix.is_empty() && !template.ends_with(b"X") {
        let mut full = template.clone();
        full.extend_from_slice(&suffix);
        return complain(format!(
            "with --suffix, template {} must end in X",
            quote(&full)
        ));
    }
    if suffix.contains(&b'/') {
        return complain(format!(
            "invalid suffix {}, contains directory separator",
            quote(&suffix)
        ));
    }
    let xs = template.iter().rev().take_while(|&&b| b == b'X').count();
    if xs < 3 {
        return complain(format!("too few X's in template {}", quote(&template)));
    }
    if t_flag && explicit && template.contains(&b'/') {
        return complain(format!(
            "invalid template, {}, contains directory separator",
            quote(&template)
        ));
    }
    let base_dir = if use_tmpdir || !explicit {
        let d = if t_flag {
            super::getenv(b"TMPDIR")
                .filter(|d| !d.is_empty())
                .or(tmpdir.filter(|d| !d.is_empty()))
        } else {
            tmpdir
                .filter(|d| !d.is_empty())
                .or_else(|| super::getenv(b"TMPDIR").filter(|d| !d.is_empty()))
        };
        if explicit && template.starts_with(b"/") && !t_flag {
            return complain(format!(
                "invalid template, {}; with --tmpdir, it may not be absolute",
                quote(&template)
            ));
        }
        Some(d.unwrap_or_else(|| b"/tmp".to_vec()))
    } else {
        None
    };
    let shown = {
        let mut t = match &base_dir {
            Some(d) => join(d, &template),
            None => template.clone(),
        };
        t.extend_from_slice(&suffix);
        t
    };
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    for _ in 0..100 {
        let mut name = template.clone();
        let n = name.len();
        let mut r = [0u8; 64];
        let _ = oscall::rand::fill(&mut r);
        for (k, b) in name[n - xs..].iter_mut().enumerate() {
            *b = CHARS[usize::from(r[k % 64]) % CHARS.len()];
        }
        name.extend_from_slice(&suffix);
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
                Err(e) if e.raw_os_error() == EEXIST => continue,
                Err(e) => {
                    return complain(format!(
                        "failed to create directory via template {}: {}",
                        quote(&shown),
                        sys::strerror(e)
                    ));
                }
            }
        } else {
            let o = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600);
            match fs::open(&path[..], &o) {
                Ok(h) => drop(h),
                Err(e) if e.raw_os_error() == EEXIST => continue,
                Err(e) => {
                    return complain(format!(
                        "failed to create file via template {}: {}",
                        quote(&shown),
                        sys::strerror(e)
                    ));
                }
            }
        }
        let mut out = path;
        out.push(b'\n');
        if !super::write_output("mktemp", &out) {
            // An unreported temporary path is useless to the caller.
            out.pop();
            if !dry {
                if dir_mode {
                    let _ = fs::remove_dir(&out[..]);
                } else {
                    let _ = fs::remove_file(&out[..]);
                }
            }
            return 1;
        }
        return 0;
    }
    1
}

// ---- install ----------------------------------------------------------------------

/// A user or group (`group`) by name or number, from `/etc/passwd` or
/// `/etc/group`.
fn id_by_name(name: &[u8], group: bool) -> Option<u32> {
    let file = if group { "/etc/group" } else { "/etc/passwd" };
    let found = std::fs::read(file).ok().and_then(|d| {
        d.split(|&b| b == b'\n').find_map(|l| {
            let f: Vec<&[u8]> = l.split(|&b| b == b':').collect();
            (f.len() > 2 && f[0] == name)
                .then(|| super::number::<u32>(f[2]))
                .flatten()
        })
    });
    found.or_else(|| super::number::<u32>(name))
}

/// Creates `dir` and its missing parents, mode 0755 (`install -d`,
/// `-D`); `verbose` reports each.
fn install_dirs(dir: &[u8], verbose: bool, status: &mut i32) -> Result<(), (Vec<u8>, sys::Error)> {
    let trimmed = trim_slashes(dir);
    let mut cur = Vec::new();
    for (i, comp) in trimmed.split(|&b| b == b'/').enumerate() {
        if i > 0 {
            cur.push(b'/');
        }
        cur.extend_from_slice(comp);
        if comp.is_empty() || fs::metadata(&cur[..]).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        match fs::create_dir_with_mode(&cur[..], 0o755) {
            Ok(()) => {
                let _ = fs::set_permissions(&cur[..], fs::Permissions::from_mode(0o755));
                if verbose {
                    *status |= say(
                        "install",
                        format!("install: creating directory {}", qf(&cur)),
                    );
                }
            }
            Err(e)
                if e.raw_os_error() == EEXIST
                    && fs::metadata(&cur[..]).is_ok_and(|m| m.is_dir()) => {}
            Err(e) => return Err((cur, e)),
        }
    }
    Ok(())
}

/// Whether files `a` and `b` have the same bytes.
fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    let read =
        |p: &[u8]| std::fs::read(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(p));
    matches!((read(a), read(b)), (Ok(x), Ok(y)) if x == y)
}

/// `install [-bCDdpsv] [-S SUFFIX] [-m MODE] [-o OWNER] [-g GROUP] [-t DIR] [-T]
/// SRC... DST`, or `install -d DIR...`
pub fn install(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("backup", b'b', Optional),
        ("compare", b'C', No),
        ("directory", b'd', No),
        ("group", b'g', Yes),
        ("mode", b'm', Yes),
        ("owner", b'o', Yes),
        ("preserve-timestamps", b'p', No),
        ("strip", b's', No),
        ("strip-program", 0x80, Yes),
        ("suffix", b'S', Yes),
        ("target-directory", b't', Yes),
        ("no-target-directory", b'T', No),
        ("verbose", b'v', No),
        ("preserve-context", 0x81, No),
        ("context", b'Z', Optional),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, ops)) = getopt("install", argv, "bcCdDg:m:o:psS:t:TvZ", LONG, false) else {
        return 1;
    };
    if let Some(r) = help_or_version("install", &opts, "[OPTION]... SOURCE... DEST") {
        return r;
    }
    let has = |c: u8| opts.iter().any(|o| o.0 == c);
    let value = |c: u8| {
        opts.iter()
            .rev()
            .find(|o| o.0 == c)
            .and_then(|o| o.1.clone())
    };
    let Some(backups) = Backups::parse("install", &opts) else {
        return 1;
    };
    let (dirs, verbose, compare, parents) = (has(b'd'), has(b'v'), has(b'C'), has(b'D'));
    let mut mode = 0o755;
    if let Some(spec) = value(b'm') {
        match apply_mode(&spec, 0, dirs) {
            Some(m) => mode = m,
            None => {
                err("install", format!("invalid mode {}", qf(&spec)));
                return 1;
            }
        }
    }
    let owner = match value(b'o') {
        Some(o) => match id_by_name(&o, false) {
            Some(id) => Some(id),
            None => {
                err("install", format!("invalid user {}", qf(&o)));
                return 1;
            }
        },
        None => None,
    };
    let group = match value(b'g') {
        Some(g) => match id_by_name(&g, true) {
            Some(id) => Some(id),
            None => {
                err("install", format!("invalid group {}", qf(&g)));
                return 1;
            }
        },
        None => None,
    };
    // Mode and owner of what was installed.
    let finish = |p: &[u8]| -> bool {
        if (owner.is_some() || group.is_some())
            && let Err(e) = fs::unix::chown(p, owner, group)
        {
            err(
                "install",
                format!("cannot change ownership of {}: {}", qf(p), sys::strerror(e)),
            );
            return false;
        }
        if let Err(e) = fs::set_permissions(p, fs::Permissions::from_mode(mode)) {
            err(
                "install",
                format!(
                    "cannot change permissions of {}: {}",
                    qf(p),
                    sys::strerror(e)
                ),
            );
            return false;
        }
        true
    };
    if dirs {
        if ops.is_empty() {
            return usage("install", "missing file operand");
        }
        let mut status = 0;
        for d in &ops {
            match install_dirs(d, verbose, &mut status) {
                Ok(()) => {
                    if !finish(d) {
                        status = 1;
                    }
                }
                Err((p, e)) => {
                    err(
                        "install",
                        format!("cannot create directory {}: {}", qf(&p), sys::strerror(e)),
                    );
                    status = 1;
                }
            }
        }
        return status;
    }
    let mut status = 0;
    let target = value(b't');
    if parents {
        // -D: the leading directories of the destination.
        let dir = match (&target, ops.last()) {
            (Some(t), _) => Some(t.clone()),
            (None, Some(d)) if ops.len() >= 2 => {
                let t = trim_slashes(d);
                t.iter()
                    .rposition(|&b| b == b'/')
                    .map(|i| t[..i.max(1)].to_vec())
            }
            _ => None,
        };
        if let Some(dir) = dir
            && let Err((p, e)) = install_dirs(&dir, verbose, &mut status)
        {
            err(
                "install",
                format!("cannot create directory {}: {}", qf(&p), sys::strerror(e)),
            );
            return 1;
        }
    }
    let Some(list) = pairs("install", &ops, target.as_deref(), has(b'T'), true) else {
        return 1;
    };
    for (src, dst) in list {
        let m = match fs::metadata(&src[..]) {
            Ok(m) => m,
            Err(e) => {
                err(
                    "install",
                    format!("cannot stat {}: {}", qf(&src), sys::strerror(e)),
                );
                status = 1;
                continue;
            }
        };
        if m.is_dir() {
            err("install", format!("omitting directory {}", qf(&src)));
            status = 1;
            continue;
        }
        if fs::metadata(&dst[..]).is_ok_and(|d| d.is_dir()) {
            err(
                "install",
                format!(
                    "cannot overwrite directory {} with non-directory {}",
                    qf(&dst),
                    qf(&src)
                ),
            );
            status = 1;
            continue;
        }
        let existing = match fs::symlink_metadata(&dst[..]) {
            Ok(d) => Some(d),
            Err(e) if e.raw_os_error() == ENOENT => None,
            Err(e) => {
                fail("install", &dst, e);
                status = 1;
                continue;
            }
        };
        if existing.is_some_and(|d| removes_source(&src, &dst, &m, &d)) {
            err(
                "install",
                format!("{} and {} are the same file", qf(&src), qf(&dst)),
            );
            status = 1;
            continue;
        }
        if compare
            && existing.is_some_and(|d| {
                d.is_file()
                    && d.raw_mode() & 0o7777 == mode
                    && owner.is_none_or(|id| d.uid() == id)
                    && group.is_none_or(|id| d.gid() == id)
            })
            && same_bytes(&src, &dst)
        {
            continue;
        }
        let backup = if existing.is_some() {
            match backups.path(&dst) {
                Ok(b) => b,
                Err(e) => {
                    fail("install", &dst, e);
                    status = 1;
                    continue;
                }
            }
        } else {
            None
        };
        if let Some(b) = &backup
            && fs::symlink_metadata(&b[..]).is_ok_and(|d| removes_source(&src, b, &m, &d))
        {
            err(
                "install",
                format!(
                    "backing up {} might destroy source;  {} not copied",
                    qf(&dst),
                    qf(&src)
                ),
            );
            status = 1;
            continue;
        }

        // Keep the current destination and its backup until all operations
        // on the new file have succeeded.
        let input = match sys::open(&src, sys::OpenMode::Read) {
            Ok(fd) => fd,
            Err(e) => {
                fail("install", &src, e);
                status = 1;
                continue;
            }
        };
        let (pending, output) = match PendingFile::create(&dst, backup.as_deref()) {
            Ok(f) => f,
            Err(e) => {
                sys::close(input);
                fail("install", &dst, e);
                status = 1;
                continue;
            }
        };
        if !transfer("install", &src, &dst, input, output) {
            status = 1;
            continue;
        }
        if has(b's') {
            let strip = value(0x80).unwrap_or_else(|| b"strip".to_vec());
            let env = super::environ();
            if super::spawn("install", &[strip, pending.0.clone()], &env) != 0 {
                err("install", "strip process terminated abnormally");
                status = 1;
                continue;
            }
        }
        if has(b'p') {
            let t = fs::FileTimes::new()
                .accessed(m.accessed())
                .modified(m.modified());
            if let Err(e) = fs::set_times(&pending.0[..], t) {
                fail("install", &dst, e);
                status = 1;
                continue;
            }
        }
        if !finish(&pending.0) || !pending.replace("install", &dst, backup.as_deref()) {
            status = 1;
            continue;
        }
        if verbose {
            if let Some(b) = backup {
                status |= say(
                    "install",
                    format!("{} -> {} (backup: {})", qf(&src), qf(&dst), qf(&b)),
                );
            } else {
                if existing.is_some() {
                    status |= say("install", format!("removed {}", qf(&dst)));
                }
                status |= say("install", format!("{} -> {}", qf(&src), qf(&dst)));
            }
        }
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recursive_operations_stop_at_protected_directories() {
        use std::os::unix::ffi::OsStrExt as _;

        // Stand in for a protected root and a foreign device using one
        // private test directory. No mounts or privileged calls needed.
        let dir = std::env::temp_dir().join(format!("azsh-protected-{}", sys::getpid()));
        std::fs::create_dir(&dir).unwrap();
        let child = dir.join("child");
        let alias = dir.join("alias");
        std::fs::create_dir(&child).unwrap();
        std::fs::write(child.join("kept"), b"kept").unwrap();
        std::os::unix::fs::symlink("child", &alias).unwrap();
        let path = child.as_os_str().as_bytes();
        let protected = fs::metadata(path).unwrap();
        let opts = ChmodOpts {
            recursive: true,
            verbose: false,
            changes: false,
            quiet: false,
            root: Some(protected),
        };
        assert_eq!(
            chmod_one(
                &opts,
                alias.as_os_str().as_bytes(),
                &ModeSpec::Fixed(0o700),
                true
            ),
            1
        );
        assert_eq!(fs::metadata(path).unwrap().raw_mode(), protected.raw_mode());
        std::fs::remove_file(&alias).unwrap();

        let opts = RmOpts {
            force: true,
            interactive: false,
            recursive: true,
            dir: false,
            verbose: false,
            one_file_system: true,
        };
        let result = rm_tree(&opts, dir.as_os_str().as_bytes(), protected.device() ^ 1);
        assert_eq!(result, (false, true));
        assert_eq!(std::fs::read(child.join("kept")).unwrap(), b"kept");
        std::fs::remove_dir_all(dir).unwrap();
    }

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
