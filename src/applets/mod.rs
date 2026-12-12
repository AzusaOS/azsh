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
//! The shell runs them in its own process, with the environment a command
//! would get set by [`run_with_env`].

mod find;
mod fs;
mod grep;
mod ls;
mod sed;
mod sysinfo;
mod text;
mod textproc;

use crate::sys;
use std::sync::Mutex;

/// An applet: `argv` (name included) to exit status.
pub type Applet = fn(&[Vec<u8>]) -> i32;

const LIST: &[(&str, Applet)] = &[
    ("[", sysinfo::test_bracket),
    ("basename", text::basename),
    ("cat", text::cat),
    ("chmod", fs::chmod),
    ("clear", sysinfo::clear),
    ("cp", fs::cp),
    ("cut", textproc::cut),
    ("date", sysinfo::date),
    ("dirname", text::dirname),
    ("echo", sysinfo::echo),
    ("env", sysinfo::env),
    ("false", sysinfo::false_),
    ("find", find::find),
    ("grep", grep::grep),
    ("head", text::head),
    ("id", sysinfo::id),
    ("kill", sysinfo::kill),
    ("ln", fs::ln),
    ("ls", ls::ls),
    ("mkdir", fs::mkdir),
    ("mktemp", fs::mktemp),
    ("mv", fs::mv),
    ("printf", sysinfo::printf),
    ("pwd", sysinfo::pwd),
    ("readlink", fs::readlink),
    ("realpath", fs::realpath),
    ("rm", fs::rm),
    ("rmdir", fs::rmdir),
    ("sed", sed::sed),
    ("seq", textproc::seq),
    ("sleep", text::sleep),
    ("sort", textproc::sort),
    ("stat", fs::stat),
    ("tail", textproc::tail),
    ("tee", textproc::tee),
    ("test", sysinfo::test),
    ("touch", fs::touch),
    ("tr", textproc::tr),
    ("true", sysinfo::true_),
    ("uname", sysinfo::uname),
    ("uniq", textproc::uniq),
    ("wc", text::wc),
    ("which", sysinfo::which),
    ("xargs", find::xargs),
    ("yes", textproc::yes),
];

/// The environment applets see while the shell runs one (`None`: the
/// process's own).
static ENV: Mutex<Option<Vec<Vec<u8>>>> = Mutex::new(None);

/// Runs `applet` with `env` (`NAME=value` entries, a trailing NUL
/// allowed) as its environment: what `env` prints, `TZ` for `date` and
/// `ls -l`, `PATH` for `which` and the commands `env`/`xargs`/`find`
/// start.
pub fn run_with_env(applet: Applet, argv: &[Vec<u8>], env: Vec<Vec<u8>>) -> i32 {
    let env = env
        .into_iter()
        .map(|mut e| {
            if e.last() == Some(&0) {
                e.pop();
            }
            e
        })
        .collect();
    let old = lock_env().replace(env);
    let r = applet(argv);
    *lock_env() = old;
    r
}

fn lock_env() -> std::sync::MutexGuard<'static, Option<Vec<Vec<u8>>>> {
    ENV.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The environment of the running applet, `NAME=value` entries.
fn environ() -> Vec<Vec<u8>> {
    if let Some(e) = lock_env().as_ref() {
        return e.clone();
    }
    use std::os::unix::ffi::OsStrExt;
    std::env::vars_os()
        .map(|(k, v)| {
            let mut e = k.as_bytes().to_vec();
            e.push(b'=');
            e.extend_from_slice(v.as_bytes());
            e
        })
        .collect()
}

/// The value of environment variable `name`.
fn getenv(name: &[u8]) -> Option<Vec<u8>> {
    environ().into_iter().find_map(|e| {
        let rest = e.strip_prefix(name)?;
        rest.strip_prefix(b"=").map(<[u8]>::to_vec)
    })
}

/// Where command `name` is: itself when it has a `/`, else found in
/// `$PATH` (`@/` entries through apkg).
fn which_path(name: &[u8]) -> Option<Vec<u8>> {
    if name.contains(&b'/') {
        return sys::is_executable(name).then(|| name.to_vec());
    }
    let path = getenv(b"PATH").unwrap_or_else(|| crate::path::DEFAULT_PATH.to_vec());
    crate::path::Resolver::new(getenv(b"HOME")).search(name, &path)
}

/// Runs a command with `env` and waits for it: a program from `$PATH`,
/// else an applet. Returns its status (127: not found, 126: not
/// executable).
fn spawn(who: &str, argv: &[Vec<u8>], env: &[Vec<u8>]) -> i32 {
    let Some(path) = which_path(&argv[0]) else {
        if let Some(applet) = find(&argv[0]) {
            return run_with_env(applet, argv, env.to_vec());
        }
        err(
            who,
            format!(
                "'{}': {}",
                String::from_utf8_lossy(&argv[0]),
                sys::strerror(sys::Error::from_raw_os_error(2))
            ),
        );
        return 127;
    };
    let envz: Vec<Vec<u8>> = env
        .iter()
        .map(|e| {
            let mut e = e.clone();
            e.push(0);
            e
        })
        .collect();
    match sys::fork() {
        Ok(None) => {
            for s in [
                2,
                3,
                15,
                sys::sig::SIGTSTP,
                sys::sig::SIGTTIN,
                sys::sig::SIGTTOU,
            ] {
                sys::default_signal(s);
            }
            let e = sys::execve(&path, argv, &envz);
            err(
                who,
                format!(
                    "'{}': {}",
                    String::from_utf8_lossy(&argv[0]),
                    sys::strerror(e)
                ),
            );
            sys::exit(if e.raw_os_error() == 2 { 127 } else { 126 })
        }
        Ok(Some(pid)) => loop {
            match sys::wait(pid as i32, false) {
                Ok(Some((_, st))) => return st.code(),
                Ok(None) => {}
                Err(_) => return 1,
            }
        },
        Err(e) => {
            err(who, sys::strerror(e));
            126
        }
    }
}

/// The whole of `path` (`-`: standard input). Reports a failure.
fn read_input(name: &str, path: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    if path == b"-" {
        return match sys::read_to_end(0, &mut out) {
            Ok(()) => Some(out),
            Err(e) => {
                fail(name, path, e);
                None
            }
        };
    }
    match sys::open(path, sys::OpenMode::Read) {
        Ok(fd) => {
            let r = sys::read_to_end(fd, &mut out);
            sys::close(fd);
            match r {
                Ok(()) => Some(out),
                Err(e) => {
                    fail(name, path, e);
                    None
                }
            }
        }
        Err(e) => {
            fail(name, path, e);
            None
        }
    }
}

/// The lines of `data`, without their newlines (a last line without one
/// counts).
fn split_lines(data: &[u8]) -> Vec<&[u8]> {
    let mut v: Vec<&[u8]> = data.split(|&b| b == b'\n').collect();
    if data.is_empty() || data.ends_with(b"\n") {
        v.pop();
    }
    v
}

/// A whole number operand.
fn number<T: std::str::FromStr>(s: &[u8]) -> Option<T> {
    std::str::from_utf8(s).ok()?.trim().parse().ok()
}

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
