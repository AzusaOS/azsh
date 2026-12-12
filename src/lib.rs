//! # azsh
//!
//! A bash-compatible shell written entirely in Rust, with one dependency
//! ([`oscall`]) and no libc: built with
//! [fullrust](https://github.com/KarpelesLab/fullrust) it is a single
//! static binary that needs nothing but the Linux kernel.
//!
//! What sets it apart from other shells:
//!
//! - **Commands come from apkg.** On start, the host's binary directories
//!   (`/bin`, `/usr/bin`, `/usr/local/sbin`...) are taken out of `PATH`
//!   and replaced with `@/bin:@/sbin`. A command found through an `@/`
//!   entry is resolved by asking the apkg daemon which package provides
//!   it, through its ioctl protocol on `/pkg/main` (see [`apkg`] and
//!   [`path`]).
//! - **Fallback applets.** When a command is found nowhere, a small
//!   built-in implementation runs instead, busybox style (see
//!   [`applets`]): a host with no coreutils still has `ls`, `cat`, `cp`...
//!
//! The crate is a library with a thin binary on top: [`main`] is the
//! whole program, and [`Shell`] can be embedded.
//!
//! Linux only (including fullrust).

#[cfg(not(any(target_os = "linux", target_os = "fullrust")))]
compile_error!("azsh supports Linux only (including the fullrust targets)");

pub mod apkg;
pub mod applets;
pub mod arith;
pub mod ast;
mod brace;
pub mod builtins;
mod builtins_interactive;
pub mod builtins_jobs;
pub mod builtins_misc;
mod builtins_vars;
pub mod edit;
mod expand;
pub mod glob;
pub mod jobs;
pub mod params;
pub mod parser;
pub mod path;
pub mod print;
pub mod printf;
mod procsub;
mod redir;
pub mod regex;
pub mod shell;
pub mod shopt;
pub mod sys;
pub mod test;
pub mod trap;
pub mod tz;
pub mod vars;

pub use shell::{Flow, Shell};

/// The version of azsh.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const USAGE: &str = "\
usage: azsh [options] [script [args...]]
       azsh [options] -c command [name [args...]]
       azsh --applet name [args...]

options:
  -c            run the command string given as the first operand
  -s            read commands from standard input
  -i            interactive
  -e -u -x -f -C -n, -o name
                as for `set'
  -l, --login   a login shell: read /etc/profile and ~/.azsh_profile or ~/.profile
  --noprofile   read no profile files
  --norc        do not read ~/.azshrc
  --rcfile FILE read FILE instead of ~/.azshrc
  --posix       interactive shells read $ENV instead of ~/.azshrc
  --system-path keep the host's /bin, /usr/bin... in PATH (no @/bin rewrite)
  --applet NAME run a built-in fallback utility
  --applets     list the built-in fallback utilities
  --version     print the version
";

fn print(fd: i32, s: &str) {
    let _ = sys::write_all(fd, s.as_bytes());
}

/// Runs azsh with `args` (the process's arguments, `$0` first). Returns
/// the exit status.
pub fn main(args: Vec<Vec<u8>>) -> i32 {
    let arg0 = args.first().cloned().unwrap_or_else(|| b"azsh".to_vec());

    // Called as `ls` through a link: be `ls`.
    let invoked = applets_base(&arg0);
    if let Some(applet) = applets::find(invoked) {
        return applet(&args);
    }

    // Rust's runtime ignores SIGPIPE; a shell and what it runs want the
    // default, so that `yes | head` ends.
    sys::default_signal(sys::sig::SIGPIPE);

    let mut command: Option<Vec<u8>> = None;
    let mut use_c = false;
    let mut stdin_mode = false;
    let mut force_interactive = false;
    let mut keep_path = false;
    let mut set_opts: Vec<(Vec<u8>, bool)> = Vec::new();
    let mut startup = edit::Startup {
        login: arg0.starts_with(b"-"),
        // Started as `sh`: POSIX startup files.
        posix: applets_base(&arg0) == b"sh",
        ..edit::Startup::default()
    };
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        match a.as_slice() {
            b"--" => {
                i += 1;
                break;
            }
            b"--version" => {
                print(1, &format!("azsh {VERSION}\n"));
                return 0;
            }
            b"--help" => {
                print(1, USAGE);
                return 0;
            }
            b"--system-path" => keep_path = true,
            b"--login" => startup.login = true,
            b"--norc" => startup.no_rc = true,
            b"--noprofile" => startup.no_profile = true,
            b"--posix" => startup.posix = true,
            b"--rcfile" | b"--init-file" => {
                i += 1;
                match args.get(i) {
                    Some(f) => startup.rc_file = Some(f.clone()),
                    None => {
                        print(2, "azsh: --rcfile: option requires an argument\n");
                        return 2;
                    }
                }
            }
            b"--applets" => {
                let mut list = String::new();
                for n in applets::names() {
                    list.push_str(n);
                    list.push('\n');
                }
                print(1, &list);
                return 0;
            }
            b"--applet" => {
                let Some(name) = args.get(i + 1) else {
                    print(2, "azsh: --applet: name required\n");
                    return 2;
                };
                return match applets::find(name) {
                    Some(applet) => applet(&args[i + 1..]),
                    None => {
                        print(
                            2,
                            &format!("azsh: {}: no such applet\n", String::from_utf8_lossy(name)),
                        );
                        127
                    }
                };
            }
            b"-o" | b"+o" => {
                i += 1;
                match args.get(i) {
                    Some(n) => set_opts.push((n.clone(), a[0] == b'-')),
                    None => {
                        print(2, "azsh: -o: option name required\n");
                        return 2;
                    }
                }
            }
            _ if a.len() > 1 && (a[0] == b'-' || a[0] == b'+') && !a.starts_with(b"--") => {
                let on = a[0] == b'-';
                for &c in &a[1..] {
                    match c {
                        b'c' if on => use_c = true,
                        b's' if on => stdin_mode = true,
                        b'i' if on => force_interactive = true,
                        b'l' if on => startup.login = true,
                        b'l' => {}
                        b'e' | b'u' | b'x' | b'f' | b'C' | b'n' | b'v' | b'a' | b'b' | b'h'
                        | b'k' | b'm' | b'p' | b't' | b'B' | b'E' | b'H' | b'P' | b'T' => {
                            set_opts.push((vec![c], on))
                        }
                        _ => {
                            print(2, &format!("azsh: -{}: invalid option\n{USAGE}", c as char));
                            return 2;
                        }
                    }
                }
            }
            _ if a.starts_with(b"--") => {
                print(
                    2,
                    &format!(
                        "azsh: {}: invalid option\n{USAGE}",
                        String::from_utf8_lossy(a)
                    ),
                );
                return 2;
            }
            _ => break,
        }
        i += 1;
    }
    let mut rest: Vec<Vec<u8>> = args[i.min(args.len())..].to_vec();

    let mut sh = Shell::new(arg0, keep_path);
    // Catch Ctrl-C: a script decides between two commands whether it ends.
    sh.sync_signals();
    let monitor_off = set_opts
        .iter()
        .any(|(n, on)| !on && (n == b"m" || n == b"monitor"));
    for (name, on) in set_opts {
        let flag = if on { b'-' } else { b'+' };
        let argv: Vec<Vec<u8>> = if name.len() == 1 {
            vec![b"set".to_vec(), vec![flag, name[0]]]
        } else {
            vec![b"set".to_vec(), vec![flag, b'o'], name]
        };
        if let Some(set) = builtins::special(b"set")
            && set(&mut sh, &argv) != Ok(0)
        {
            return 2;
        }
    }

    // Interactive: `-i`, or commands read from a terminal.
    let reads_stdin = !use_c && (stdin_mode || rest.is_empty());
    startup.interactive = force_interactive || (reads_stdin && sys::isatty(0) && sys::isatty(2));
    sh.opts.interactive = startup.interactive;
    sh.shopt.expand_aliases = sh.opts.interactive;
    sh.shopt.login_shell = startup.login;
    if sh.opts.interactive {
        // Job control is on by default in an interactive shell (`+m` on
        // the command line turns it off). Set up before the startup files,
        // so that they can change it.
        if !monitor_off {
            sh.set_monitor(true);
        }
        sh.sync_signals();
    }
    if startup.interactive || startup.login {
        if startup.interactive {
            edit::start(&mut sh);
        }
        if let Some(n) = edit::run_startup(&mut sh, &startup) {
            edit::on_exit(&mut sh, &startup);
            return sh.finish(n);
        }
    }

    if use_c {
        if rest.is_empty() {
            print(2, "azsh: -c: option requires an argument\n");
            return 2;
        }
        command = Some(rest.remove(0));
        sh.misc.command_string = true;
        if !rest.is_empty() {
            sh.arg0 = rest.remove(0);
        }
        sh.positional = rest;
    } else if !stdin_mode && !rest.is_empty() {
        let script = rest.remove(0);
        sh.positional = rest;
        let src = match std::fs::read(
            <std::ffi::OsStr as shell::FromBytesCompat>::from_bytes_compat(&script),
        ) {
            Ok(s) => s,
            Err(e) => {
                print(
                    2,
                    &format!("azsh: {}: {e}\n", String::from_utf8_lossy(&script)),
                );
                return if e.kind() == std::io::ErrorKind::NotFound {
                    127
                } else {
                    126
                };
            }
        };
        sh.specials.source = script.clone();
        sh.arg0 = script;
        let status = match sh.run_source(&src) {
            Ok(s) => s,
            Err(Flow::Exit(n) | Flow::Return(n) | Flow::Error(n)) => n,
            Err(_) => sh.status,
        };
        return sh.finish(status);
    } else {
        sh.positional = rest;
    }

    if let Some(cmd) = command {
        let status = match sh.run_source(&cmd) {
            Ok(s) => s,
            Err(Flow::Exit(n) | Flow::Return(n) | Flow::Error(n)) => n,
            Err(_) => sh.status,
        };
        return sh.finish(status);
    }

    let status = sh.run_interactive(0);
    edit::on_exit(&mut sh, &startup);
    status
}

fn applets_base(arg0: &[u8]) -> &[u8] {
    let b = arg0.rsplit(|&c| c == b'/').next().unwrap_or(arg0);
    // A login shell is started as `-azsh`.
    b.strip_prefix(b"-").unwrap_or(b)
}
