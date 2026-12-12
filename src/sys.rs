//! The shell's view of the operating system: a thin layer over
//! [`oscall`], plus the few raw system calls a shell needs that oscall
//! has no portable wrapper for (`dup3` onto a chosen descriptor,
//! `execve`, `wait4`, `fcntl(F_DUPFD_CLOEXEC)`).
//!
//! Descriptors are plain `i32`s here: a shell moves descriptors 0, 1 and 2
//! (and any `N>` the user names) around by number, which is exactly what
//! an owned handle type is designed to prevent.

use oscall::raw::linux::{errno, syscall};
use oscall::{AsHandle, BorrowedHandle, OwnedHandle};

pub use oscall::Error;

/// Result of a system call.
pub type Result<T> = core::result::Result<T, Error>;

/// Lowest descriptor used to stash a descriptor that a redirection
/// replaces, as bash does: user redirections rarely go that high.
pub const SAVE_FD_BASE: i32 = 10;

/// Borrows a raw descriptor for an oscall call.
///
/// # Safety
///
/// `fd` must stay open for the duration of the borrow.
fn borrow(fd: i32) -> BorrowedHandle<'static> {
    // SAFETY: descriptors are process-global; a closed one only makes the
    // call fail with EBADF.
    unsafe { BorrowedHandle::borrow_raw(fd) }
}

/// Writes all of `buf` to `fd`, retrying on short writes and `EINTR`.
pub fn write_all(fd: i32, mut buf: &[u8]) -> Result<()> {
    while !buf.is_empty() {
        match oscall::io::write(borrow(fd), buf) {
            Ok(0) => return Err(Error::from_raw_os_error(errno::EIO)),
            Ok(n) => buf = &buf[n..],
            Err(e) if e.raw_os_error() == errno::EINTR => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Reads from `fd`, retrying on `EINTR`.
pub fn read(fd: i32, buf: &mut [u8]) -> Result<usize> {
    loop {
        match oscall::io::read(borrow(fd), buf) {
            Err(e) if e.raw_os_error() == errno::EINTR => {}
            r => return r,
        }
    }
}

/// Reads everything from `fd` until end of file.
pub fn read_to_end(fd: i32, out: &mut Vec<u8>) -> Result<()> {
    let mut buf = [0u8; 8192];
    loop {
        let n = read(fd, &mut buf)?;
        if n == 0 {
            return Ok(());
        }
        out.extend_from_slice(&buf[..n]);
    }
}

/// Whether `fd` is a terminal.
pub fn isatty(fd: i32) -> bool {
    oscall::io::is_terminal(borrow(fd))
}

/// Makes `new` a copy of `old` (`dup2`), inheritable across `execve`.
pub fn dup2(old: i32, new: i32) -> Result<()> {
    if old == new {
        // dup3 refuses equal descriptors; dup2 would only check `old`, and
        // make sure it is inheritable.
        return set_cloexec(old, false);
    }
    // SAFETY: dup3 only touches the descriptor table.
    unsafe { syscall!(DUP3, old, new, 0) }.map(drop)
}

/// Duplicates `fd` onto the lowest free descriptor at or above `min`,
/// close-on-exec.
pub fn dup_above(fd: i32, min: i32) -> Result<i32> {
    const F_DUPFD_CLOEXEC: usize = 1030;
    // SAFETY: fcntl(F_DUPFD_CLOEXEC) only touches the descriptor table.
    unsafe { syscall!(FCNTL, fd, F_DUPFD_CLOEXEC, min) }.map(|r| r as i32)
}

/// Sets or clears close-on-exec on `fd`.
pub fn set_cloexec(fd: i32, on: bool) -> Result<()> {
    oscall::io::set_inheritable(borrow(fd), !on)
}

/// Whether `fd` is open.
pub fn is_open(fd: i32) -> bool {
    const F_GETFD: usize = 1;
    // SAFETY: F_GETFD reads a flag.
    unsafe { syscall!(FCNTL, fd, F_GETFD) }.is_ok()
}

/// Closes `fd`, ignoring errors (as a shell does for `N>&-`).
pub fn close(fd: i32) {
    // SAFETY: closing a descriptor this shell manages by number.
    let _ = unsafe { syscall!(CLOSE, fd) };
}

/// Takes the raw descriptor out of an oscall handle.
pub fn into_raw(handle: OwnedHandle) -> i32 {
    handle.into_raw()
}

/// A pipe: `(read end, write end)`, both close-on-exec.
pub fn pipe() -> Result<(i32, i32)> {
    let (r, w) = oscall::io::pipe()?;
    Ok((r.into_raw(), w.into_raw()))
}

/// How a redirection opens its file.
#[derive(Clone, Copy, Debug)]
pub enum OpenMode {
    /// `<`
    Read,
    /// `>`, `>|`
    Truncate,
    /// `>>`
    Append,
    /// `<>`
    ReadWrite,
}

/// Opens `path` for a redirection, close-on-exec.
pub fn open(path: &[u8], mode: OpenMode) -> Result<i32> {
    use oscall::fs::OpenOptions;
    let opts = match mode {
        OpenMode::Read => OpenOptions::new().read(true),
        OpenMode::Truncate => OpenOptions::new().write(true).create(true).truncate(true),
        OpenMode::Append => OpenOptions::new().append(true).create(true),
        OpenMode::ReadWrite => OpenOptions::new().read(true).write(true).create(true),
    }
    .mode(0o666);
    oscall::fs::open(path, &opts).map(into_raw)
}

/// Opens a directory or file read-only and returns the owned handle.
pub fn open_handle(path: &[u8], directory: bool) -> Result<OwnedHandle> {
    let opts = oscall::fs::OpenOptions::new()
        .read(true)
        .directory(directory);
    oscall::fs::open(path, &opts)
}

/// The process id of the shell.
pub fn getpid() -> u32 {
    oscall::process::id()
}

/// Forks the shell.
///
/// Returns `Some(pid)` in the parent and `None` in the child.
///
/// azsh is single-threaded, which is what makes running Rust code in the
/// child sound on fullrust (see `oscall::process::unix::fork`). On a
/// glibc target the same holds in practice for a single-threaded process,
/// and is only relied on for development builds.
pub fn fork() -> Result<Option<u32>> {
    // SAFETY: azsh never starts a thread.
    match unsafe { oscall::process::unix::fork() }? {
        oscall::process::unix::Fork::Parent(child) => {
            let pid = child.id();
            // The shell reaps its children itself with wait4. Dropping the
            // `Child` only closes its pidfd: it neither waits nor kills.
            drop(child);
            Ok(Some(pid))
        }
        oscall::process::unix::Fork::Child => Ok(None),
    }
}

/// Replaces the process with `path`. Only returns on failure.
///
/// `argv` and `envp` are NUL-terminated strings.
pub fn execve(path: &[u8], argv: &[Vec<u8>], envp: &[Vec<u8>]) -> Error {
    let mut cpath = path.to_vec();
    cpath.push(0);
    let argp: Vec<*const u8> = argv
        .iter()
        .map(|a| a.as_ptr())
        .chain(core::iter::once(core::ptr::null()))
        .collect();
    let envpp: Vec<*const u8> = envp
        .iter()
        .map(|a| a.as_ptr())
        .chain(core::iter::once(core::ptr::null()))
        .collect();
    // SAFETY: every pointer is to a NUL-terminated string kept alive by
    // the caller, and both arrays end with a null pointer.
    match unsafe { syscall!(EXECVE, cpath.as_ptr(), argp.as_ptr(), envpp.as_ptr()) } {
        Ok(_) => Error::from_raw_os_error(errno::EIO),
        Err(e) => e,
    }
}

/// How a waited-for child ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitStatus {
    /// Exited with this code.
    Exited(i32),
    /// Killed by this signal.
    Signaled(i32),
}

impl WaitStatus {
    /// The shell's `$?` for it: the code, or 128 plus the signal.
    pub fn code(self) -> i32 {
        match self {
            WaitStatus::Exited(c) => c,
            WaitStatus::Signaled(s) => 128 + s,
        }
    }
}

/// Waits for `pid` (or any child with -1). With `nohang`, returns
/// `Ok(None)` when no child has ended.
pub fn wait(pid: i32, nohang: bool) -> Result<Option<(u32, WaitStatus)>> {
    const WNOHANG: usize = 1;
    let mut status: i32 = 0;
    let flags = if nohang { WNOHANG } else { 0 };
    loop {
        // SAFETY: wait4 writes one int to `status`; no rusage.
        let r = unsafe { syscall!(WAIT4, pid, &raw mut status, flags, 0usize) };
        match r {
            Ok(0) => return Ok(None),
            Ok(p) => {
                let ws = if status & 0x7f == 0 {
                    WaitStatus::Exited((status >> 8) & 0xff)
                } else {
                    WaitStatus::Signaled(status & 0x7f)
                };
                return Ok(Some((p as u32, ws)));
            }
            Err(e) if e.raw_os_error() == errno::EINTR => {}
            Err(e) => return Err(e),
        }
    }
}

/// Ends the process now, without unwinding or running destructors.
pub fn exit(code: i32) -> ! {
    oscall::process::exit(code)
}

/// Signal numbers the shell handles.
pub mod sig {
    pub use oscall::process::unix::{SIGINT, SIGPIPE, SIGQUIT};
}

/// Ignores `signal` (`SIG_IGN`).
pub fn ignore_signal(signal: i32) {
    let _ = oscall::process::unix::ignore_signal(signal);
}

/// Restores the default action of `signal` (`SIG_DFL`).
pub fn default_signal(signal: i32) {
    let _ = oscall::process::unix::default_signal(signal);
}

/// The current working directory.
pub fn getcwd() -> Result<Vec<u8>> {
    oscall::fs::current_dir_vec()
}

/// Changes the working directory.
pub fn chdir(path: &[u8]) -> Result<()> {
    oscall::fs::set_current_dir(path)
}

/// Whether `path` names an executable regular file.
pub fn is_executable(path: &[u8]) -> bool {
    use oscall::fs::unix::{Access, AccessFlags, access};
    match oscall::fs::metadata(path) {
        Ok(m) if m.is_file() => access(path, Access::EXECUTE, AccessFlags::EFFECTIVE_IDS).is_ok(),
        _ => false,
    }
}

/// Sends `signal` to process `pid`.
pub fn kill(pid: i32, signal: i32) -> Result<()> {
    // SAFETY: kill only sends a signal.
    unsafe { syscall!(KILL, pid, signal) }.map(drop)
}

/// The text of an error, as `strerror` would put it for the usual cases.
pub fn strerror(e: Error) -> String {
    let msg = match e.raw_os_error() {
        errno::EPERM => "Operation not permitted",
        errno::ENOENT => "No such file or directory",
        errno::EINTR => "Interrupted system call",
        errno::EIO => "Input/output error",
        errno::E2BIG => "Argument list too long",
        errno::ENOEXEC => "Exec format error",
        errno::EBADF => "Bad file descriptor",
        errno::ECHILD => "No child processes",
        errno::EAGAIN => "Resource temporarily unavailable",
        errno::ENOMEM => "Cannot allocate memory",
        errno::EACCES => "Permission denied",
        errno::EEXIST => "File exists",
        errno::EXDEV => "Invalid cross-device link",
        errno::ENOTDIR => "Not a directory",
        errno::EISDIR => "Is a directory",
        errno::EINVAL => "Invalid argument",
        errno::EMFILE => "Too many open files",
        errno::ENOTTY => "Inappropriate ioctl for device",
        errno::ETXTBSY => "Text file busy",
        errno::ENOSPC => "No space left on device",
        errno::EROFS => "Read-only file system",
        errno::EPIPE => "Broken pipe",
        errno::ENAMETOOLONG => "File name too long",
        errno::ENOTEMPTY => "Directory not empty",
        errno::ELOOP => "Too many levels of symbolic links",
        errno::ENXIO => "No such device or address",
        _ => {
            return e
                .errno_name()
                .map_or_else(|| format!("error {}", e.raw_os_error()), String::from);
        }
    };
    msg.to_string()
}

/// Lets a raw descriptor be passed where oscall wants a handle.
#[derive(Clone, Copy, Debug)]
pub struct Fd(pub i32);

impl AsHandle for Fd {
    fn as_handle(&self) -> BorrowedHandle<'_> {
        borrow(self.0)
    }
}
