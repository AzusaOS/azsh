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

/// The error (`errno`) of the last failed write to standard output, for
/// the "write error" message of the builtin that wrote.
static STDOUT_ERROR: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// The error of the last failed write to standard output since the last
/// call, if any.
pub fn take_stdout_error() -> Option<i32> {
    match STDOUT_ERROR.swap(0, std::sync::atomic::Ordering::Relaxed) {
        0 => None,
        e => Some(e),
    }
}

/// Writes all of `buf` to `fd`, retrying on short writes and `EINTR`.
pub fn write_all(fd: i32, mut buf: &[u8]) -> Result<()> {
    while !buf.is_empty() {
        let e = match oscall::io::write(borrow(fd), buf) {
            Ok(0) => Error::from_raw_os_error(errno::EIO),
            Ok(n) => {
                buf = &buf[n..];
                continue;
            }
            Err(e) if e.raw_os_error() == errno::EINTR => continue,
            Err(e) => e,
        };
        if fd == 1 {
            STDOUT_ERROR.store(e.raw_os_error(), std::sync::atomic::Ordering::Relaxed);
        }
        return Err(e);
    }
    Ok(())
}

/// A new anonymous file (close-on-exec), read back with [`rewind`].
pub fn memfd() -> Result<i32> {
    const MFD_CLOEXEC: usize = 1;
    // SAFETY: the name is a valid C string; the call makes a descriptor.
    unsafe { syscall!(MEMFD_CREATE, c"azsh".as_ptr(), MFD_CLOEXEC) }.map(|r| r as i32)
}

/// Moves the offset of `fd` back to its start.
pub fn rewind(fd: i32) -> Result<()> {
    // SAFETY: lseek only moves the offset of the descriptor.
    unsafe { syscall!(LSEEK, fd, 0usize, 0usize) }.map(drop)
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

/// Whether `fd` is open for writing (`fdopen(fd, "w")` would work).
pub fn is_writable(fd: i32) -> bool {
    const F_GETFL: usize = 3;
    const O_ACCMODE: usize = 3;
    // SAFETY: F_GETFL reads the file status flags.
    unsafe { syscall!(FCNTL, fd, F_GETFL) }.is_ok_and(|fl| fl & O_ACCMODE != 0)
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

/// How a waited-for child ended, or changed state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitStatus {
    /// Exited with this code.
    Exited(i32),
    /// Killed by this signal.
    Signaled(i32),
    /// Killed by this signal, leaving a core dump.
    Dumped(i32),
    /// Stopped by this signal (only with [`WAIT_UNTRACED`]).
    Stopped(i32),
    /// Continued after a stop (only with [`WAIT_CONTINUED`]).
    Continued,
}

impl WaitStatus {
    /// The shell's `$?` for it: the code, or 128 plus the signal.
    pub fn code(self) -> i32 {
        match self {
            WaitStatus::Exited(c) => c,
            WaitStatus::Signaled(s) | WaitStatus::Dumped(s) | WaitStatus::Stopped(s) => 128 + s,
            WaitStatus::Continued => 0,
        }
    }

    /// Decodes a raw `wait4` status.
    pub fn from_raw(status: i32) -> WaitStatus {
        if status & 0x7f == 0 {
            WaitStatus::Exited((status >> 8) & 0xff)
        } else if status == 0xffff {
            WaitStatus::Continued
        } else if status & 0xff == 0x7f {
            WaitStatus::Stopped((status >> 8) & 0xff)
        } else if status & 0x80 != 0 {
            WaitStatus::Dumped(status & 0x7f)
        } else {
            WaitStatus::Signaled(status & 0x7f)
        }
    }

    /// The signal that killed the process, if one did.
    pub fn signal(self) -> Option<i32> {
        match self {
            WaitStatus::Signaled(s) | WaitStatus::Dumped(s) => Some(s),
            _ => None,
        }
    }
}

/// `WNOHANG`: [`wait_flags`] returns at once when nothing changed.
pub const WAIT_NOHANG: i32 = 1;
/// `WUNTRACED`: [`wait_flags`] also reports stopped children.
pub const WAIT_UNTRACED: i32 = 2;
/// `WCONTINUED`: [`wait_flags`] also reports continued children.
pub const WAIT_CONTINUED: i32 = 8;

/// Waits for `pid` (or any child with -1). With `nohang`, returns
/// `Ok(None)` when no child has ended.
pub fn wait(pid: i32, nohang: bool) -> Result<Option<(u32, WaitStatus)>> {
    wait_flags(pid, if nohang { WAIT_NOHANG } else { 0 }, false)
}

/// Children reaped that had ended: the `SIGCHLD` trap runs once for each
/// (see `Shell::run_pending_traps`).
pub static CHILDREN_REAPED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// `wait4(pid, flags)`. With `interruptible`, a signal handler that runs
/// during the wait makes it fail with `EINTR`; otherwise it is retried.
pub fn wait_flags(pid: i32, flags: i32, interruptible: bool) -> Result<Option<(u32, WaitStatus)>> {
    let mut status: i32 = 0;
    loop {
        // SAFETY: wait4 writes one int to `status`; no rusage.
        let r = unsafe { syscall!(WAIT4, pid, &raw mut status, flags, 0usize) };
        match r {
            Ok(0) => return Ok(None),
            Ok(p) => {
                let st = WaitStatus::from_raw(status);
                if !matches!(st, WaitStatus::Stopped(_) | WaitStatus::Continued) {
                    CHILDREN_REAPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                return Ok(Some((p as u32, st)));
            }
            Err(e) if e.raw_os_error() == errno::EINTR && !interruptible => {}
            Err(e) => return Err(e),
        }
    }
}

/// Ends the process now, without unwinding or running destructors.
pub fn exit(code: i32) -> ! {
    oscall::process::exit(code)
}

/// Signal numbers the shell handles. The same on every Linux
/// architecture azsh supports (x86, arm, aarch64, riscv).
pub mod sig {
    pub use oscall::process::unix::{SIGHUP, SIGINT, SIGKILL, SIGPIPE, SIGQUIT, SIGTERM};
    /// Child stopped or ended.
    pub const SIGCHLD: i32 = 17;
    /// Continue.
    pub const SIGCONT: i32 = 18;
    /// Stop (cannot be caught).
    pub const SIGSTOP: i32 = 19;
    /// Stop from the terminal (Ctrl-Z).
    pub const SIGTSTP: i32 = 20;
    /// Background read from the terminal.
    pub const SIGTTIN: i32 = 21;
    /// Background write to the terminal.
    pub const SIGTTOU: i32 = 22;
    /// The highest signal number.
    pub const NSIG: i32 = 64;
}

/// Ignores `signal` (`SIG_IGN`).
pub fn ignore_signal(signal: i32) {
    let _ = oscall::process::unix::ignore_signal(signal);
}

/// Restores the default action of `signal` (`SIG_DFL`).
pub fn default_signal(signal: i32) {
    let _ = oscall::process::unix::default_signal(signal);
}

/// Installs `handler` for `signal`, without `SA_RESTART`: a system call
/// it interrupts fails with `EINTR`.
pub fn catch_signal(signal: i32, handler: extern "C" fn(i32)) -> Result<()> {
    use oscall::process::linux::{HandlerFlags, set_signal_handler};
    // SAFETY: the handlers azsh installs only touch atomics.
    unsafe { set_signal_handler(signal, handler, HandlerFlags::empty()) }
}

/// Whether `signal` is currently ignored (`SIG_IGN`).
pub fn signal_ignored(signal: i32) -> bool {
    // The kernel's `struct sigaction` starts with the handler on every
    // architecture; the rest (flags, restorer, mask) fits in what is left.
    let mut old = [0usize; 8];
    // SAFETY: rt_sigaction with no new action writes the old one, at most
    // 32 bytes, into `old`.
    let r = unsafe { syscall!(RT_SIGACTION, signal, 0usize, old.as_mut_ptr(), 8usize) };
    r.is_ok() && old[0] == 1
}

/// The signal mask as a set of 64 bits (`1 << (n - 1)` for signal `n`),
/// as `rt_sigprocmask` takes it on every supported architecture.
pub type SigSet = u64;

/// The bit of `signal` in a [`SigSet`].
pub fn sig_bit(signal: i32) -> SigSet {
    1 << (signal - 1)
}

/// Blocks every signal (but those that cannot be) and returns the mask
/// that was in effect, for [`set_sigmask`] and [`ppoll`].
pub fn block_all_signals() -> SigSet {
    const SIG_BLOCK: usize = 0;
    let all: SigSet = !0;
    let mut old: SigSet = 0;
    // SAFETY: rt_sigprocmask reads and writes one 8-byte set.
    let _ = unsafe {
        syscall!(
            RT_SIGPROCMASK,
            SIG_BLOCK,
            &raw const all,
            &raw mut old,
            8usize
        )
    };
    old
}

/// Sets the signal mask to `mask`.
pub fn set_sigmask(mask: SigSet) {
    const SIG_SETMASK: usize = 2;
    // SAFETY: rt_sigprocmask reads one 8-byte set.
    let _ = unsafe { syscall!(RT_SIGPROCMASK, SIG_SETMASK, &raw const mask, 0usize, 8usize) };
}

/// A descriptor that becomes readable when a `SIGCHLD` is pending while
/// blocked (`signalfd`), or `None` when the kernel has none. Closed when
/// dropped: made for one wait, it cannot collide with a descriptor a
/// script redirects.
pub struct SigchldFd(i32);

impl SigchldFd {
    /// Makes one.
    pub fn new() -> Option<SigchldFd> {
        const SFD_CLOEXEC: usize = 0o2000000;
        const SFD_NONBLOCK: usize = 0o4000;
        let mask = sig_bit(sig::SIGCHLD);
        // SAFETY: signalfd4 reads one 8-byte set and makes a descriptor.
        unsafe {
            syscall!(
                SIGNALFD4,
                -1isize,
                &raw const mask,
                8usize,
                SFD_CLOEXEC | SFD_NONBLOCK
            )
        }
        .ok()
        .map(|fd| SigchldFd(fd as i32))
    }

    /// The descriptor.
    pub fn fd(&self) -> i32 {
        self.0
    }
}

impl Drop for SigchldFd {
    fn drop(&mut self) {
        close(self.0);
    }
}

/// Empties a [`SigchldFd`] of the signals it reported.
pub fn drain_sigchld_fd(fd: i32) {
    let mut buf = [0u8; 128 * 4];
    // SAFETY: the read writes into `buf`; the descriptor does not block.
    while let Ok(n) = unsafe { syscall!(READ, fd, buf.as_mut_ptr(), buf.len()) } {
        if n == 0 {
            break;
        }
    }
}

/// One descriptor for [`ppoll`].
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PollFd {
    /// The descriptor (negative: ignored).
    pub fd: i32,
    /// What to wait for (`POLLIN` is 1).
    pub events: i16,
    /// What happened.
    pub revents: i16,
}

/// `POLLIN`: readable.
pub const POLLIN: i16 = 1;

/// Waits, with the signal mask `mask` in effect while it waits, until
/// one of `fds` is ready, a signal handler runs (`Err` with `EINTR`), or
/// `timeout_ms` passes (`None`: no limit). The mask is set and restored
/// atomically, which is what makes "check, then sleep" free of races
/// with signals blocked meanwhile.
pub fn ppoll(fds: &mut [PollFd], mask: SigSet, timeout_ms: Option<u32>) -> Result<usize> {
    // `struct timespec` of two longs, as the (not time64) ppoll takes it.
    let ts: Option<[isize; 2]> =
        timeout_ms.map(|ms| [(ms / 1000) as isize, (ms % 1000) as isize * 1_000_000]);
    let tp = ts.as_ref().map_or(core::ptr::null(), |t| t.as_ptr());
    // SAFETY: ppoll reads and writes `fds`, reads one 8-byte mask and,
    // when not null, one timespec.
    unsafe {
        syscall!(
            PPOLL,
            fds.as_mut_ptr(),
            fds.len(),
            tp,
            &raw const mask,
            8usize
        )
    }
}

/// Sends `signal` to the process group `pgid`.
pub fn kill_group(pgid: u32, signal: i32) -> Result<()> {
    kill(-(pgid as i32), signal)
}

/// `setpgid(pid, pgid)`; 0 for either is the caller.
pub fn setpgid(pid: u32, pgid: u32) -> Result<()> {
    // SAFETY: setpgid only changes process groups.
    unsafe { syscall!(SETPGID, pid, pgid) }.map(drop)
}

/// The process group of the caller.
pub fn getpgrp() -> u32 {
    // SAFETY: getpgid(0) reads the caller's group (getpgrp is not on
    // every architecture).
    unsafe { syscall!(GETPGID, 0usize) }.map_or(0, |r| r as u32)
}

// TIOCGPGRP and TIOCSPGRP: the same on x86, arm, aarch64 and riscv.
const TIOCGPGRP: usize = 0x540f;
const TIOCSPGRP: usize = 0x5410;
const TCGETS: usize = 0x5401;
const TCSETSW: usize = 0x5403;

/// The foreground process group of the terminal `fd`.
pub fn tcgetpgrp(fd: i32) -> Result<u32> {
    let mut pgid: i32 = 0;
    // SAFETY: TIOCGPGRP writes one int.
    unsafe { syscall!(IOCTL, fd, TIOCGPGRP, &raw mut pgid) }?;
    Ok(pgid as u32)
}

/// Makes `pgid` the foreground process group of the terminal `fd`.
pub fn tcsetpgrp(fd: i32, pgid: u32) -> Result<()> {
    let pgid = pgid as i32;
    // SAFETY: TIOCSPGRP reads one int.
    unsafe { syscall!(IOCTL, fd, TIOCSPGRP, &raw const pgid) }.map(drop)
}

/// The settings of a terminal, kept as the kernel gives them (`struct
/// termios`, 36 bytes on every supported architecture).
#[derive(Clone, Copy, Debug)]
pub struct Termios([u32; 16]);

/// The settings of the terminal `fd` (`TCGETS`).
pub fn tcgetattr(fd: i32) -> Result<Termios> {
    let mut t = Termios([0; 16]);
    // SAFETY: TCGETS writes a kernel `struct termios`, smaller than 64
    // bytes.
    unsafe { syscall!(IOCTL, fd, TCGETS, t.0.as_mut_ptr()) }?;
    Ok(t)
}

/// Sets the terminal `fd` to `t`, once its output is written (`TCSETSW`).
pub fn tcsetattr(fd: i32, t: &Termios) -> Result<()> {
    // SAFETY: TCSETSW reads a kernel `struct termios`.
    unsafe { syscall!(IOCTL, fd, TCSETSW, t.0.as_ptr()) }.map(drop)
}

/// The two limits of a resource (`prlimit64`); `u64::MAX` is unlimited.
pub fn get_rlimit(resource: u32) -> Result<(u64, u64)> {
    let mut old = [0u64; 2];
    // SAFETY: prlimit64 on this process, no new limits, writes two u64.
    unsafe { syscall!(PRLIMIT64, 0usize, resource, 0usize, old.as_mut_ptr()) }?;
    Ok((old[0], old[1]))
}

/// Sets the two limits of a resource; `u64::MAX` is unlimited.
pub fn set_rlimit(resource: u32, soft: u64, hard: u64) -> Result<()> {
    let new = [soft, hard];
    // SAFETY: prlimit64 on this process reads two u64.
    unsafe { syscall!(PRLIMIT64, 0usize, resource, new.as_ptr(), 0usize) }.map(drop)
}

/// User and system processor time, in microseconds, of the shell
/// (`children` false) or of its waited-for children (`getrusage`).
pub fn cpu_times(children: bool) -> (u64, u64) {
    // struct rusage starts with two struct timeval of two longs each; 18
    // longs in all.
    let mut ru = [0isize; 18];
    let who: isize = if children { -1 } else { 0 };
    // SAFETY: getrusage writes one struct rusage.
    if unsafe { syscall!(GETRUSAGE, who, ru.as_mut_ptr()) }.is_err() {
        return (0, 0);
    }
    let us = |s: isize, u: isize| (s.max(0) as u64) * 1_000_000 + u.max(0) as u64;
    (us(ru[0], ru[1]), us(ru[2], ru[3]))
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
        errno::ESRCH => "No such process",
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
