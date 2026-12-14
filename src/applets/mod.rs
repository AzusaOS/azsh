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

mod datetime;
mod disk;
mod expr;
mod find;
mod fs;
pub(crate) use fs::write_replacement;
mod grep;
mod ls;
mod misc;
mod od;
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
    ("cmp", misc::cmp),
    ("comm", misc::comm),
    ("cp", fs::cp),
    ("cut", textproc::cut),
    ("date", sysinfo::date),
    ("df", disk::df),
    ("dirname", text::dirname),
    ("du", disk::du),
    ("echo", sysinfo::echo),
    ("env", sysinfo::env),
    ("expr", expr::expr),
    ("false", sysinfo::false_),
    ("find", find::find),
    ("grep", grep::grep),
    ("head", text::head),
    ("hostname", misc::hostname),
    ("id", sysinfo::id),
    ("install", fs::install),
    ("kill", sysinfo::kill),
    ("ln", fs::ln),
    ("logname", misc::logname),
    ("ls", ls::ls),
    ("mkdir", fs::mkdir),
    ("mkfifo", misc::mkfifo),
    ("mktemp", fs::mktemp),
    ("mv", fs::mv),
    ("nproc", misc::nproc),
    ("od", od::od),
    ("paste", misc::paste),
    ("printenv", misc::printenv),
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
    ("sync", misc::sync),
    ("tac", misc::tac),
    ("tail", textproc::tail),
    ("tee", textproc::tee),
    ("test", sysinfo::test),
    ("touch", fs::touch),
    ("tr", textproc::tr),
    ("true", sysinfo::true_),
    ("tty", misc::tty),
    ("uname", sysinfo::uname),
    ("uniq", textproc::uniq),
    ("wc", text::wc),
    ("which", sysinfo::which),
    ("whoami", misc::whoami),
    ("xargs", find::xargs),
    ("yes", textproc::yes),
];

/// The environment applets see while the shell runs one (`None`: the
/// process's own).
static ENV: Mutex<Option<AppletEnv>> = Mutex::new(None);

struct AppletEnv {
    entries: Vec<Vec<u8>>,
    system: Vec<Vec<u8>>,
}

/// Runs `applet` with `env` (`NAME=value` entries, a trailing NUL
/// allowed) as its environment: what `env` prints, `TZ` for `date` and
/// `ls -l`, `PATH` for `which` and the commands `env`/`xargs`/`find`
/// start.
pub fn run_with_env(applet: Applet, argv: &[Vec<u8>], env: Vec<Vec<u8>>) -> i32 {
    run_with_system(applet, argv, env, &[])
}

pub(crate) fn run_with_system(
    applet: Applet,
    argv: &[Vec<u8>],
    env: Vec<Vec<u8>>,
    system: &[Vec<u8>],
) -> i32 {
    let env = env
        .into_iter()
        .map(|mut e| {
            if e.last() == Some(&0) {
                e.pop();
            }
            e
        })
        .collect();
    let old = lock_env().replace(AppletEnv {
        entries: env,
        system: system.to_vec(),
    });
    let r = applet(argv);
    *lock_env() = old;
    r
}

fn lock_env() -> std::sync::MutexGuard<'static, Option<AppletEnv>> {
    ENV.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The environment of the running applet, `NAME=value` entries.
fn environ() -> Vec<Vec<u8>> {
    if let Some(e) = lock_env().as_ref() {
        return e.entries.clone();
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

/// Only an absent PATH gets a default. An explicit PATH can include
/// apkg entries, or intentionally omit them (including --system-path).
fn default_search() -> &'static [u8] {
    if crate::apkg::system_available() {
        b"@/bin:@/sbin:/bin:/usr/bin"
    } else {
        b"/bin:/usr/bin"
    }
}

fn which_in(name: &[u8], path: Option<&[u8]>) -> Option<Vec<u8>> {
    if name.contains(&b'/') {
        return oscall::fs::metadata(name).is_ok().then(|| name.to_vec());
    }
    crate::path::Resolver::new(getenv(b"HOME"))
        .search(name, path.unwrap_or_else(|| default_search()))
}

/// For a command found nowhere: `sh` (and `bash`) are azsh itself.
fn self_as_shell(name: &[u8]) -> Option<Vec<u8>> {
    if name != b"sh" && name != b"bash" {
        return None;
    }
    let exe = oscall::fs::read_link_vec("/proc/self/exe").ok()?;
    sys::is_executable(&exe).then_some(exe)
}

/// Runs a command with `env` and waits for it: a program from `$PATH`,
/// else an applet. Returns its status (127: not found, 126: not
/// executable).
fn spawn(who: &str, argv: &[Vec<u8>], env: &[Vec<u8>]) -> i32 {
    match start(who, argv, env, "") {
        Started::Child(pid) => wait_child(pid).code(),
        Started::Done(st) => st.code(),
    }
}

/// What [`start`] did.
enum Started {
    /// A process runs the command.
    Child(u32),
    /// It is over: an applet ran, or the command could not be run
    /// (exit 127 or 126).
    Done(sys::WaitStatus),
}

/// Starts a command with `env` without waiting for it: a program from
/// the `PATH` of `env`, else an applet (run at once). A failure is
/// reported as `who: WHAT‘name’: error`.
fn start(who: &str, argv: &[Vec<u8>], env: &[Vec<u8>], what: &str) -> Started {
    let path = env.iter().find_map(|e| e.strip_prefix(b"PATH="));
    let found = which_in(&argv[0], path);
    let system = lock_env()
        .as_ref()
        .map(|e| e.system.clone())
        .unwrap_or_default();
    if found.is_none()
        && let Some(applet) = find(&argv[0])
    {
        return Started::Done(sys::WaitStatus::Exited(run_with_system(
            applet,
            argv,
            env.to_vec(),
            &system,
        )));
    }
    let Some(path) = found.or_else(|| self_as_shell(&argv[0])) else {
        err(
            who,
            format!(
                "{what}{}: {}",
                quote(&argv[0]),
                sys::strerror(sys::Error::from_raw_os_error(2))
            ),
        );
        return Started::Done(sys::WaitStatus::Exited(127));
    };
    let nul = |v: &[Vec<u8>]| -> Vec<Vec<u8>> {
        v.iter()
            .map(|e| {
                let mut e = e.clone();
                e.push(0);
                e
            })
            .collect()
    };
    let mut envz = nul(env);
    crate::path::expand_env(&mut envz, &system);
    let argvz = nul(argv);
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
            let mut e = sys::execve(&path, &argvz, &envz);
            if e.raw_os_error() == 8 {
                // ENOEXEC: a script without `#!`, run by sh as execvp does.
                let mut sh_argv = vec![b"sh\0".to_vec()];
                let mut p = path.clone();
                p.push(0);
                sh_argv.push(p);
                sh_argv.extend(argvz[1..].iter().cloned());
                if let Some(sh) =
                    which_in(b"sh", Some(b"/bin:/usr/bin")).or_else(|| self_as_shell(b"sh"))
                {
                    e = sys::execve(&sh, &sh_argv, &envz);
                }
            }
            err(
                who,
                format!("{what}{}: {}", quote(&argv[0]), sys::strerror(e)),
            );
            sys::exit(if e.raw_os_error() == 2 { 127 } else { 126 })
        }
        Ok(Some(pid)) => Started::Child(pid),
        Err(e) => {
            err(who, sys::strerror(e));
            Started::Done(sys::WaitStatus::Exited(126))
        }
    }
}

/// An applet may run synchronously inside start, so capturing it in a
/// pipe and only reading afterwards would deadlock on long output.
fn capture(argv: &[Vec<u8>], env: &[Vec<u8>]) -> Vec<u8> {
    let Ok(fd) = sys::capture_file() else {
        return Vec::new();
    };
    let saved = if sys::is_open(1) {
        let Ok(copy) = sys::dup_above(1, sys::SAVE_FD_BASE) else {
            sys::close(fd);
            return Vec::new();
        };
        Some(copy)
    } else {
        None
    };
    let started = sys::dup2(fd, 1).ok().map(|_| start("sed", argv, env, ""));
    if let Some(s) = saved {
        let _ = sys::dup2(s, 1);
        sys::close(s);
    } else {
        sys::close(1);
    }
    if let Some(Started::Child(pid)) = started {
        wait_child(pid);
    }
    let mut out = Vec::new();
    if sys::rewind(fd).is_ok() {
        let _ = sys::read_to_end(fd, &mut out);
    }
    sys::close(fd);
    out
}

/// Waits for child `pid` to end.
fn wait_child(pid: u32) -> sys::WaitStatus {
    loop {
        match sys::wait(pid as i32, false) {
            Ok(Some((_, st)))
                if !matches!(st, sys::WaitStatus::Stopped(_) | sys::WaitStatus::Continued) =>
            {
                return st;
            }
            Ok(_) => {}
            Err(_) => return sys::WaitStatus::Exited(1),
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

/// Writes the applet's output and reports any failure to standard error.
#[must_use]
fn write_output(name: &str, bytes: &[u8]) -> bool {
    if let Err(e) = sys::write_all(1, bytes) {
        err(name, format!("write error: {}", sys::strerror(e)));
        return false;
    }
    true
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
        } else if a.starts_with(b"--") {
            err(
                name,
                format!("unrecognized option '{}'", String::from_utf8_lossy(a)),
            );
            usage_hint(name);
            return None;
        } else {
            for &c in &a[1..] {
                if !allowed.contains(&c) {
                    err(name, format!("invalid option -- '{}'", c as char));
                    usage_hint(name);
                    return None;
                }
                flags.push(c);
            }
        }
    }
    Some((flags, ops))
}

/// Whether a long option takes a value.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HasArg {
    No,
    Yes,
    Optional,
}

/// A long option: its name, the option it stands for (a letter, or any
/// other byte for one without a short form), and whether it takes a value.
type LongOpt = (&'static str, u8, HasArg);

/// Options (each with its value) and operands, as [`getopt`] returns them.
type Opts = (Vec<(u8, Option<Vec<u8>>)>, Vec<Vec<u8>>);

/// Parses `argv[1..]` as GNU `getopt_long` does. `short` is a getopt
/// spec (`c:` takes a value, `c::` an attached optional one); `long`
/// lists long options (a unique prefix selects one). Options may follow
/// operands unless `stop` is set (stop at the first operand). Errors are
/// reported in GNU's words, `Try '...' --help` line included.
fn getopt(name: &str, argv: &[Vec<u8>], short: &str, long: &[LongOpt], stop: bool) -> Option<Opts> {
    let spec = short.as_bytes();
    let short_arg = |c: u8| -> Option<HasArg> {
        let i = spec.iter().position(|&b| b == c && b != b':')?;
        Some(match (spec.get(i + 1), spec.get(i + 2)) {
            (Some(b':'), Some(b':')) => HasArg::Optional,
            (Some(b':'), _) => HasArg::Yes,
            _ => HasArg::No,
        })
    };
    let fail = |msg: String| {
        err(name, msg);
        usage_hint(name);
        None
    };
    let mut opts = Vec::new();
    let mut ops = Vec::new();
    let mut i = 1;
    while i < argv.len() {
        let a = &argv[i];
        i += 1;
        if a == b"--" {
            ops.extend(argv[i..].iter().cloned());
            break;
        }
        if let Some(body) = a.strip_prefix(b"--") {
            let (key, val) = match body.iter().position(|&b| b == b'=') {
                Some(e) => (&body[..e], Some(body[e + 1..].to_vec())),
                None => (body, None),
            };
            let shown = String::from_utf8_lossy(key).into_owned();
            let exact = long.iter().find(|l| l.0.as_bytes() == key);
            let found = match exact {
                Some(l) => *l,
                None => {
                    let cands: Vec<&LongOpt> = long
                        .iter()
                        .filter(|l| l.0.as_bytes().starts_with(key))
                        .collect();
                    match cands.as_slice() {
                        [] => return fail(format!("unrecognized option '--{shown}'")),
                        [l] => **l,
                        _ if cands.iter().all(|l| l.1 == cands[0].1 && l.2 == cands[0].2) => {
                            *cands[0]
                        }
                        _ => {
                            let names: Vec<String> =
                                cands.iter().map(|l| format!("'--{}'", l.0)).collect();
                            return fail(format!(
                                "option '--{shown}' is ambiguous; possibilities: {}",
                                names.join(" ")
                            ));
                        }
                    }
                }
            };
            let v = match (found.2, val) {
                (HasArg::No, Some(_)) => {
                    return fail(format!("option '--{}' doesn't allow an argument", found.0));
                }
                (HasArg::Yes, None) => match argv.get(i) {
                    Some(v) => {
                        i += 1;
                        Some(v.clone())
                    }
                    None => return fail(format!("option '--{}' requires an argument", found.0)),
                },
                (_, v) => v,
            };
            opts.push((found.1, v));
            continue;
        }
        if a.len() < 2 || a[0] != b'-' {
            if stop {
                ops.push(a.clone());
                ops.extend(argv[i..].iter().cloned());
                break;
            }
            ops.push(a.clone());
            continue;
        }
        let mut j = 1;
        while j < a.len() {
            let c = a[j];
            j += 1;
            match short_arg(c) {
                None => return fail(format!("invalid option -- '{}'", c as char)),
                Some(HasArg::No) => opts.push((c, None)),
                Some(HasArg::Optional) => {
                    opts.push((c, (j < a.len()).then(|| a[j..].to_vec())));
                    break;
                }
                Some(HasArg::Yes) => {
                    let v = if j < a.len() {
                        a[j..].to_vec()
                    } else if let Some(v) = argv.get(i) {
                        i += 1;
                        v.clone()
                    } else {
                        return fail(format!("option requires an argument -- '{}'", c as char));
                    };
                    opts.push((c, Some(v)));
                    break;
                }
            }
        }
    }
    Some((opts, ops))
}

/// Whether messages are in a UTF-8 locale (`LC_ALL`, `LC_CTYPE`, `LANG`).
fn utf8_locale() -> bool {
    let l = [&b"LC_ALL"[..], b"LC_CTYPE", b"LANG"]
        .iter()
        .find_map(|n| getenv(n).filter(|v| !v.is_empty()))
        .unwrap_or_default()
        .to_ascii_lowercase();
    l.windows(5).any(|w| w == b"utf-8") || l.windows(4).any(|w| w == b"utf8")
}

/// `s` quoted as GNU's `quote()` does: `‘s’` in a UTF-8 locale, else
/// `'s'`.
fn quote(s: &[u8]) -> String {
    let s = String::from_utf8_lossy(s);
    if utf8_locale() {
        format!("\u{2018}{s}\u{2019}")
    } else {
        format!("'{s}'")
    }
}

/// `s` quoted as GNU's `quoteaf()` (shell-escape-always style) does for
/// file names: `'a b'`, `"a'b"`, `'a'$'\n''b'`.
fn qf(s: &[u8]) -> String {
    let text = String::from_utf8_lossy(s);
    let utf8 = utf8_locale() && std::str::from_utf8(s).is_ok();
    let printable = |c: char| {
        if c.is_ascii() {
            (' '..='~').contains(&c)
        } else {
            utf8 && !c.is_control()
        }
    };
    let simple = text.chars().all(|c| printable(c) && c != '\u{fffd}');
    if simple && !text.contains('\'') {
        return format!("'{text}'");
    }
    if simple && !text.contains(['"', '$', '`', '\\', '!']) {
        return format!("\"{text}\"");
    }
    let mut out = String::from("'");
    let mut quoted = true;
    let mut escaped = false;
    let mut chars: Vec<(char, Option<u8>)> = Vec::new();
    if utf8 {
        chars.extend(text.chars().map(|c| (c, None)));
    } else {
        chars.extend(s.iter().map(|&b| (b as char, (!b.is_ascii()).then_some(b))));
    }
    for (c, raw) in chars {
        let plain = raw.is_none() && printable(c);
        if plain {
            if escaped {
                out.push('\'');
                escaped = false;
            }
            if !quoted {
                out.push('\'');
                quoted = true;
            }
            if c == '\'' {
                out.push_str("'\\''");
            } else {
                out.push(c);
            }
            continue;
        }
        if quoted {
            out.push('\'');
            quoted = false;
        }
        if !escaped {
            out.push_str("$'");
            escaped = true;
        }
        match (c, raw) {
            ('\n', None) => out.push_str("\\n"),
            ('\t', None) => out.push_str("\\t"),
            ('\r', None) => out.push_str("\\r"),
            ('\x07', None) => out.push_str("\\a"),
            ('\x08', None) => out.push_str("\\b"),
            ('\x0c', None) => out.push_str("\\f"),
            ('\x0b', None) => out.push_str("\\v"),
            (_, Some(b)) => out.push_str(&format!("\\{b:03o}")),
            (c, None) => {
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("\\{b:03o}"));
                }
            }
        }
    }
    if escaped || quoted {
        out.push('\'');
    }
    out
}

/// Asks `question` on standard error and reads a line from standard
/// input: whether it starts with `y` or `Y`.
fn ask(question: &str) -> bool {
    let _ = sys::write_all(2, question.as_bytes());
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    while let Ok(1) = sys::read(0, &mut b) {
        if b[0] == b'\n' {
            break;
        }
        line.push(b[0]);
    }
    matches!(line.first(), Some(b'y' | b'Y'))
}

/// GNU's second line after a usage error.
fn usage_hint(name: &str) {
    let line = format!("Try '{name} --help' for more information.\n");
    let _ = sys::write_all(2, line.as_bytes());
}

/// The applet reference is also the source of the installed help text.
fn reference(name: &str) -> Option<(&'static str, &'static str)> {
    let table = include_str!("../../docs/applets.md");
    table.lines().find_map(|row| {
        row.strip_prefix("| `")?
            .strip_prefix(name)?
            .strip_prefix("` | ")?
            .strip_suffix(" |")?
            .split_once(" | ")
    })
}

fn help_text(name: &str, usage: &str) -> String {
    let mut text = format!("Usage: {name} {usage}\n");
    if let Some((options, details)) = reference(name) {
        for paragraph in [details, options] {
            text.push('\n');
            let mut width = 0;
            let paragraph = paragraph.replace('`', "");
            for word in paragraph.split_ascii_whitespace() {
                if width + 1 + word.len() > 78 {
                    text.push('\n');
                    width = 0;
                } else if width != 0 {
                    text.push(' ');
                    width += 1;
                }
                text.push_str(word);
                width += word.len();
            }
            text.push('\n');
        }
    }
    text.push_str("\nSee docs/applets.md in the azsh source tree for the full applet reference.\n");
    text
}

fn help(name: &str, usage: &str) -> i32 {
    let text = help_text(name, usage);
    i32::from(!write_output(name, text.as_bytes()))
}

/// `--version` output.
fn version(name: &str) -> i32 {
    let line = format!("{name} (azsh) {}\n", env!("CARGO_PKG_VERSION"));
    i32::from(!write_output(name, line.as_bytes()))
}

/// The name of user or group `id` in `/etc/passwd` or `/etc/group`.
fn sysinfo_id_name(file: &str, id: u32) -> Option<Vec<u8>> {
    let data = std::fs::read(file).ok()?;
    let want = id.to_string();
    data.split(|&b| b == b'\n').find_map(|l| {
        let mut f = l.split(|&b| b == b':');
        let name = f.next()?;
        f.next()?;
        (f.next()? == want.as_bytes()).then(|| name.to_vec())
    })
}

/// Borrows descriptor `fd` (open for as long as the borrow is used).
fn fd_handle(fd: i32) -> oscall::BorrowedHandle<'static> {
    // SAFETY: descriptors are process-global; a closed one only makes a
    // call fail with EBADF.
    unsafe { oscall::BorrowedHandle::borrow_raw(fd) }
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
    fn installed_help() {
        for name in names() {
            assert!(
                reference(name).is_some(),
                "missing applet reference for {name}"
            );
        }
        let text = help_text("cut", "OPTION... [FILE]...");
        assert!(text.starts_with("Usage: cut OPTION... [FILE]...\n"));
        assert!(text.contains("--complement"));
        assert!(text.contains("docs/applets.md"));
        assert!(!text.contains('`'));
        assert!(text.lines().all(|line| line.len() <= 78));
    }

    #[test]
    fn paths() {
        assert_eq!(base(b"/a/b/"), b"b");
        assert_eq!(base(b"/"), b"/");
        assert_eq!(join(b"a/", b"b"), b"a/b");
    }
}
