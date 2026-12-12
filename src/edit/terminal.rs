//! The terminal: raw mode through the `termios` ioctls, and its size.
//!
//! oscall has no termios wrapper, so this uses the kernel's own
//! `struct termios` (the asm-generic layout, the same on every target
//! azsh builds for) with `TCGETS`/`TCSETSW`.

use crate::sys;

const TCGETS: u32 = 0x5401;
const TCSETSW: u32 = 0x5403;
const NCCS: usize = 19;

// c_iflag
const BRKINT: u32 = 0o2;
const INPCK: u32 = 0o20;
const ISTRIP: u32 = 0o40;
const ICRNL: u32 = 0o400;
#[cfg(test)]
const IXON: u32 = 0o2000;
// c_lflag
const ISIG: u32 = 0o1;
const ICANON: u32 = 0o2;
const ECHO: u32 = 0o10;
const IEXTEN: u32 = 0o100000;
// c_cc
const VTIME: usize = 5;
const VMIN: usize = 6;

/// The kernel's `struct termios`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Termios {
    iflag: u32,
    oflag: u32,
    cflag: u32,
    lflag: u32,
    line: u8,
    cc: [u8; NCCS],
}

/// Reads the settings of terminal `fd`.
pub fn get(fd: i32) -> sys::Result<Termios> {
    let mut t = Termios::default();
    // SAFETY: TCGETS writes one `struct termios`, which `t` is.
    unsafe {
        oscall::io::unix::ioctl(sys::Fd(fd), TCGETS as _, (&raw mut t).cast())?;
    }
    Ok(t)
}

/// Applies `t` to terminal `fd`, after pending output is written.
pub fn set(fd: i32, t: &Termios) -> sys::Result<()> {
    let mut copy = *t;
    // SAFETY: TCSETSW reads one `struct termios`.
    unsafe {
        oscall::io::unix::ioctl(sys::Fd(fd), TCSETSW as _, (&raw mut copy).cast())?;
    }
    Ok(())
}

/// `t` in raw mode: no echo, no line buffering, no signals from keys,
/// one byte per read. Output processing is kept (`\n` still moves to the
/// start of the next line).
pub fn raw(t: &Termios) -> Termios {
    let mut r = *t;
    // Flow control (`IXON`: C-s, C-q) stays as the terminal has it, as
    // readline leaves it.
    r.iflag &= !(BRKINT | ICRNL | INPCK | ISTRIP);
    r.lflag &= !(ECHO | ICANON | IEXTEN | ISIG);
    r.cc[VMIN] = 1;
    r.cc[VTIME] = 0;
    r
}

/// Raw mode on `fd` while this lives; the old settings come back when it
/// is dropped.
pub struct RawMode {
    fd: i32,
    saved: Termios,
}

impl RawMode {
    /// Puts `fd` in raw mode. Fails if it is not a terminal.
    pub fn enter(fd: i32) -> sys::Result<RawMode> {
        let saved = get(fd)?;
        set(fd, &raw(&saved))?;
        Ok(RawMode { fd, saved })
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = set(self.fd, &self.saved);
    }
}

/// Columns of the terminal: asked again at each line (azsh has no
/// `SIGWINCH` handler), from descriptor 2, then 0, then `$COLUMNS`, then
/// 80.
pub fn columns(env_columns: Option<&[u8]>) -> usize {
    for fd in [2, 0, 1] {
        if let Ok(s) = oscall::io::terminal_size(sys::Fd(fd)) {
            let c = s.columns() as usize;
            if c > 0 {
                return c;
            }
        }
    }
    env_columns
        .and_then(|c| std::str::from_utf8(c).ok()?.parse().ok())
        .filter(|&c: &usize| c > 0)
        .unwrap_or(80)
}

/// Rows of the terminal, for paging long completion lists.
pub fn rows() -> usize {
    for fd in [2, 0, 1] {
        if let Ok(s) = oscall::io::terminal_size(sys::Fd(fd)) {
            let r = s.rows() as usize;
            if r > 0 {
                return r;
            }
        }
    }
    24
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn termios_is_kernel_sized() {
        assert_eq!(core::mem::size_of::<Termios>(), 36);
    }

    #[test]
    fn raw_clears_canon_and_echo() {
        let t = Termios {
            iflag: ICRNL | IXON,
            lflag: ICANON | ECHO | ISIG | IEXTEN,
            ..Termios::default()
        };
        let r = raw(&t);
        assert_eq!(r.lflag, 0);
        assert_eq!(r.iflag, IXON);
        assert_eq!(r.cc[VMIN], 1);
    }
}
