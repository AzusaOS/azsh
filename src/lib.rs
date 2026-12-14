//! # azsh
//!
//! A bash-compatible shell written entirely in Rust, with one dependency
//! ([`oscall`]) and no libc: built with
//! [fullrust](https://github.com/KarpelesLab/fullrust) it is a single
//! static binary that needs nothing but the Linux kernel.
//!
//! What sets it apart from other shells:
//!
//! - **Automatic apkg lookup.** azsh keeps the host's `PATH` unless a
//!   working apkg mount is present at `/pkg/main`. Then the binary directories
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
#![doc = include_str!("../docs/embedding.md")]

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
pub mod help;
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
  -e -u -x -f -C -n..., -o name
                as for `set' (`-o'/`+o' alone list the options)
  -O name, +O name
                set or unset a `shopt' option (alone: list them)
  -l, --login   a login shell: read /etc/profile and ~/.azsh_profile or ~/.profile
  --noprofile   read no profile files
  --norc        do not read ~/.azshrc
  --noediting   do not use the line editor in an interactive shell
  --rcfile FILE, --init-file FILE
                read FILE instead of ~/.azshrc
  -r, --restricted
                a restricted shell (as rbash)
  --verbose     as -v
  --pretty-print
                print the commands read, as `declare -f' lays them out, and exit
  -D, --dump-strings, --dump-po-strings
                print the $\"...\" strings, plain or for gettext, and exit
  --debugger    turn on extdebug and read bashdb, if installed
  --posix       interactive shells read $ENV instead of ~/.azshrc
  --system-path keep the host PATH even when /pkg/main provides apkg
                (also when AZSH_SYSTEM_PATH is set and not empty)
  --applet NAME run a built-in fallback utility
  --applets     list the built-in fallback utilities
  --version     print the version
";

fn print(fd: i32, s: &str) {
    let _ = sys::write_all(fd, s.as_bytes());
}

/// Invalid shell options get a compact synopsis under the invoked name.
/// The longer `--help` also describes azsh's applets and path handling.
fn invalid_invocation_option(arg0: &[u8], option: &[u8]) -> i32 {
    let name = lossy(arg0);
    let mut usage = format!(
        "{name}: {}: invalid option\n\
         Usage:\t{name} [GNU long option] [option] ...\n\
         \t{name} [GNU long option] [option] script-file ...\n\
         GNU long options:\n",
        lossy(option)
    );
    for option in [
        "debug",
        "debugger",
        "dump-po-strings",
        "dump-strings",
        "help",
        "init-file",
        "login",
        "noediting",
        "noprofile",
        "norc",
        "posix",
        "pretty-print",
        "rcfile",
        "restricted",
        "verbose",
        "version",
    ] {
        usage.push_str("\t--");
        usage.push_str(option);
        usage.push('\n');
    }
    usage.push_str(
        "Shell options:\n\
         \t-ilrsD or -c command or -O shopt_option\t\t(invocation only)\n\
         \t-abefhkmnptuvxBCEHPT or -o option\n",
    );
    print(2, &usage);
    2
}

/// Runs azsh with `args` (the process's arguments, `$0` first). Returns
/// the exit status.
pub fn main(args: Vec<Vec<u8>>) -> i32 {
    let arg0 = args.first().cloned().unwrap_or_else(|| b"azsh".to_vec());

    // Rust's runtime ignores SIGPIPE; a shell and what it runs want the
    // default, so that `yes | head` ends.
    sys::default_signal(sys::sig::SIGPIPE);

    // Called as `ls` through a link: be `ls`.
    let invoked = applets_base(&arg0);
    if let Some(applet) = applets::find(invoked) {
        return applet(&args);
    }

    let mut command: Option<Vec<u8>> = None;
    let mut use_c = false;
    let mut stdin_mode = false;
    let mut force_interactive = false;
    let mut keep_path = false;
    let mut no_editing = false;
    let mut set_opts: Vec<StartOpt> = Vec::new();
    // Started as `rbash`, or with `-r`: restricted once the startup
    // files are read.
    let mut restricted = applets_base(&arg0) == b"rbash";
    // `--pretty-print`, `-D`/`--dump-strings`, `--dump-po-strings`: read
    // the commands and print them, run nothing.
    let mut pretty = false;
    let mut dump: Option<bool> = None;
    let mut debugger = false;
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
            b"--noediting" => no_editing = true,
            b"--posix" => startup.posix = true,
            b"--debug" => {}
            b"--debugger" => debugger = true,
            b"--dump-strings" => dump = Some(false),
            b"--dump-po-strings" => dump = Some(true),
            b"--pretty-print" => pretty = true,
            b"--restricted" => restricted = true,
            b"--verbose" => set_opts.push(StartOpt::Set(b"v".to_vec(), true, false)),
            b"--rcfile" | b"--init-file" => {
                i += 1;
                match args.get(i) {
                    Some(f) => startup.rc_file = Some(f.clone()),
                    None => {
                        print(
                            2,
                            &format!(
                                "{}: {}: option requires an argument\n",
                                lossy(&arg0),
                                lossy(&a[2..])
                            ),
                        );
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
            _ if a.len() > 1 && (a[0] == b'-' || a[0] == b'+') && !a.starts_with(b"--") => {
                let on = a[0] == b'-';
                for &c in &a[1..] {
                    match c {
                        // `-o name`, `-O name`: the name is the next
                        // argument; alone, a listing.
                        b'o' | b'O' => {
                            let shopt = c == b'O';
                            set_opts.push(match args.get(i + 1) {
                                Some(n) => {
                                    i += 1;
                                    StartOpt::Set(n.clone(), on, shopt)
                                }
                                None => StartOpt::List(on, shopt),
                            });
                        }
                        b'c' if on => use_c = true,
                        b's' if on => stdin_mode = true,
                        b'i' if on => force_interactive = true,
                        b'l' if on => startup.login = true,
                        b'l' => {}
                        b'r' if on => restricted = true,
                        b'D' if on => dump = Some(false),
                        b'e' | b'u' | b'x' | b'f' | b'C' | b'n' | b'v' | b'a' | b'b' | b'h'
                        | b'k' | b'm' | b'p' | b't' | b'B' | b'E' | b'H' | b'P' | b'T' => {
                            set_opts.push(StartOpt::Set(vec![c], on, false))
                        }
                        _ => return invalid_invocation_option(&arg0, &[a[0], c]),
                    }
                }
            }
            _ if a.starts_with(b"--") => return invalid_invocation_option(&arg0, a),
            _ => break,
        }
        i += 1;
    }
    let mut rest: Vec<Vec<u8>> = args[i.min(args.len())..].to_vec();
    // The environment's form of --system-path, which reaches the shells a
    // script starts as well.
    if std::env::var_os("AZSH_SYSTEM_PATH").is_some_and(|v| !v.is_empty()) {
        keep_path = true;
    }

    let mut sh = Shell::new(arg0.clone(), keep_path);
    // Catch Ctrl-C: a script decides between two commands whether it ends.
    sh.sync_signals();
    let monitor_off = set_opts.iter().any(|o| match o {
        StartOpt::Set(n, on, false) => !on && (n == b"m" || n == b"monitor"),
        _ => false,
    });
    // Interactive: `-i`, or commands read from a terminal. Its defaults
    // come first, for the options given to change them (`-i +H`).
    let reads_stdin = !use_c && (stdin_mode || rest.is_empty());
    sh.misc.stdin_commands = reads_stdin;
    startup.interactive = force_interactive || (reads_stdin && sys::isatty(0) && sys::isatty(2));
    if startup.interactive {
        edit::defaults(&mut sh);
        if no_editing {
            sh.edit.editing = false;
        }
    }
    sh.edit.login = startup.login;

    sh.opts.interactive = startup.interactive;
    sh.specials.interactive_shell = startup.interactive;
    sh.shopt.expand_aliases |= sh.opts.interactive || sh.opts.posix;
    if sh.opts.interactive {
        sh.set_default_prompts();
    }
    sh.shopt.login_shell = startup.login;
    sh.shopt.restricted_shell = restricted;
    startup.posix |= sh.vars.get(b"POSIXLY_CORRECT").is_some();
    if startup.posix {
        builtins::set_posix(&mut sh, true);
    }
    for o in set_opts {
        if !start_option(&mut sh, o) {
            return 2;
        }
    }
    if !restricted {
        sh.import_functions();
    }
    if sh.opts.interactive {
        // Job control is on by default in an interactive shell (`+m` on
        // the command line turns it off). Set up before the startup files,
        // so that they can change it.
        if !monitor_off {
            sh.set_monitor(true, true);
        }
        sh.sync_signals();
    }
    // Startup files see the invocation's $0 and positional arguments.
    // Keep any changes the files make to these variables.
    let script = if use_c {
        if rest.is_empty() {
            print(
                2,
                &format!("{}: -c: option requires an argument\n", lossy(&arg0)),
            );
            return 2;
        }
        command = Some(rest.remove(0));
        if let Some(c) = &command {
            let _ = sh.vars.set(b"BASH_EXECUTION_STRING", c.clone());
        }
        sh.misc.command_string = true;
        if !rest.is_empty() {
            sh.arg0 = rest.remove(0);
        }
        sh.positional = rest;
        inherit_argv0(&mut sh);
        None
    } else if !stdin_mode && !rest.is_empty() {
        let mut script = rest.remove(0);
        sh.positional = rest;
        // Not in the current directory: looked for in PATH, as bash does.
        if !script.contains(&b'/')
            && oscall::fs::metadata(&script[..]).is_err()
            && let Some(found) = script_in_path(&mut sh, &script)
        {
            script = found;
        }
        sh.arg0 = script.clone();
        inherit_argv0(&mut sh);
        Some(script)
    } else {
        sh.positional = rest;
        None
    };
    let printing = pretty || dump.is_some();
    if !printing && (startup.interactive || startup.login) {
        if let Some(n) = edit::run_startup(&mut sh, &startup) {
            edit::on_exit(&mut sh, &startup);
            return sh.finish(n);
        }
        if startup.interactive {
            // As bash, `-c` does not read the history file.
            edit::start(&mut sh, !use_c);
        }
    }
    // A non-interactive shell (not POSIX) sources `$BASH_ENV` first, once
    // `$0` and the arguments are set.
    let bash_env = !printing && !startup.interactive && !startup.posix && !sh.opts.posix;

    if let Some(script) = script {
        let src = match std::fs::read(
            <std::ffi::OsStr as shell::FromBytesCompat>::from_bytes_compat(&script),
        ) {
            Ok(s) => s,
            Err(e) => {
                let missing = e.kind() == std::io::ErrorKind::NotFound;
                let e = sys::Error::from_raw_os_error(e.raw_os_error().unwrap_or(0));
                // Bash names a script it cannot open after `$0`, already
                // the script's name, except when it is not there.
                let name = if missing { &arg0 } else { &script };
                print(
                    2,
                    &format!(
                        "{}: {}: {}\n",
                        lossy(name),
                        lossy(&script),
                        sys::strerror(e)
                    ),
                );
                return if missing { 127 } else { 126 };
            }
        };
        // As bash: a script that looks binary is not run.
        if shell::is_binary(&src[..src.len().min(80)]) {
            print(
                2,
                &format!(
                    "{}: {}: cannot execute binary file\n",
                    lossy(&script),
                    lossy(&script)
                ),
            );
            return 126;
        }
        if printing {
            return print_commands(&sh, &script, &script, &src, pretty, dump);
        }
        sh.specials.source = script.clone();
        if debugger {
            start_debugger(&mut sh);
        }
        if bash_env && let Some(n) = edit::run_bash_env(&mut sh) {
            return sh.finish(n);
        }
        if restricted {
            builtins::set_restricted(&mut sh);
        }
        let status = match sh.run_text(&src, shell::TextKind::Script, 1) {
            Ok(s) => s,
            Err(Flow::Exit(n) | Flow::Return(n) | Flow::Error(n)) => n,
            Err(Flow::Discard(_)) => 1,
            Err(_) => sh.status,
        };
        return sh.finish(status);
    }
    if bash_env && let Some(n) = edit::run_bash_env(&mut sh) {
        return sh.finish(n);
    }
    if restricted {
        builtins::set_restricted(&mut sh);
    }
    if printing {
        let src = match &command {
            Some(c) => c.clone(),
            None => {
                let mut src = Vec::new();
                let mut buf = [0u8; 4096];
                while let Ok(n) = sys::read(0, &mut buf) {
                    if n == 0 {
                        break;
                    }
                    src.extend_from_slice(&buf[..n]);
                }
                src
            }
        };
        let file = if command.is_some() {
            b"-c".to_vec()
        } else {
            sh.arg0.clone()
        };
        return print_commands(&sh, &sh.arg0, &file, &src, pretty, dump);
    }
    if debugger {
        start_debugger(&mut sh);
    }

    if let Some(cmd) = command {
        sh.specials.input_name = Some(b"-c".to_vec());
        let status = match sh.run_text(&cmd, shell::TextKind::CommandString, 1) {
            Ok(s) => s,
            Err(Flow::Exit(n) | Flow::Return(n) | Flow::Error(n)) => n,
            Err(Flow::Discard(_)) => 1,
            Err(_) => sh.status,
        };
        return sh.finish(status);
    }

    let status = sh.run_interactive(0);
    edit::on_exit(&mut sh, &startup);
    status
}

/// `--debugger`: `extdebug` on, and bash's debugger (bashdb) read, if
/// it is installed.
fn start_debugger(sh: &mut Shell) {
    const BASHDB: &str = "/usr/share/bashdb/bashdb-main.inc";
    if std::fs::metadata(BASHDB).is_ok() {
        sh.set_extdebug(true);
        let _ = sh.run_text(
            format!(". {BASHDB}\n").as_bytes(),
            shell::TextKind::Nested,
            1,
        );
        return;
    }
    let me = lossy(&sh.arg0).into_owned();
    print(
        2,
        &format!(
            "{me}: {BASHDB}: No such file or directory\n\
             {me}: warning: cannot start debugger; debugging mode disabled\n"
        ),
    );
}

/// `--pretty-print` and `--dump-strings`: reads the commands of `src`
/// and prints each (as `declare -f` lays out a function body), or the
/// `$"..."` strings in it (`po`: as `--dump-po-strings`, for gettext,
/// with `file` and the line). `name` starts error messages.
fn print_commands(
    sh: &Shell,
    name: &[u8],
    file: &[u8],
    src: &[u8],
    pretty: bool,
    dump: Option<bool>,
) -> i32 {
    let strings = locale_strings(src);
    let mut reader = parser::Reader::new(src);
    let mut out = String::new();
    let mut start = 0;
    let mut status = 0;
    loop {
        // A run of empty lines (or comments), and the end of the input,
        // is one empty line.
        if pretty && blank_line(&src[start.min(src.len())..]) {
            out.push('\n');
        }
        reader.set_posix(sh.opts.posix);
        let cmd = match reader.next_command_with_extglob(None, sh.shopt.extglob) {
            Ok(Some(c)) => c,
            Ok(None) => break,
            Err(e) => {
                let mut msg = format!("{}: line {}: {}\n", lossy(name), e.line, e.msg);
                if e.msg.contains("near unexpected token") {
                    msg.push_str(&format!(
                        "{}: line {}: `{}'\n",
                        lossy(name),
                        e.line,
                        lossy(reader.line_text(e.line))
                    ));
                }
                print(1, &out);
                print(2, &msg);
                return 1;
            }
        };
        let end = reader.offset();
        if let Some(po) = dump {
            for (line, text) in strings
                .iter()
                .filter(|(_, at, _)| (start..end).contains(at))
                .map(|(l, _, t)| (l, t))
            {
                out.push_str(&if po {
                    po_entry(file, *line, text)
                } else {
                    format!("\"{}\"\n", lossy(text))
                });
            }
        }
        if pretty {
            out.push_str(&print::pretty_in(&cmd, sh.opts.posix));
            out.push('\n');
        }
        start = end;
        status = 0;
    }
    print(1, &out);
    status
}

/// Whether `rest` starts with an empty line, a comment line, or ends.
fn blank_line(rest: &[u8]) -> bool {
    let t = rest.trim_ascii_start();
    let skipped = rest.len() - t.len();
    t.is_empty() || t.starts_with(b"#") || rest[..skipped].contains(&b'\n')
}

/// The `$"..."` strings of `src`: their line, offset and text, found by
/// a scan for quotes, escapes and comments.
fn locale_strings(src: &[u8]) -> Vec<(usize, usize, Vec<u8>)> {
    let mut found = Vec::new();
    let (mut i, mut line) = (0, 1);
    let mut word_start = true;
    while i < src.len() {
        let c = src[i];
        match c {
            b'\n' => line += 1,
            b'\\' => i += 1,
            b'#' if word_start => {
                while i < src.len() && src[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'\'' => {
                i += 1;
                while i < src.len() && src[i] != b'\'' {
                    line += usize::from(src[i] == b'\n');
                    i += 1;
                }
            }
            b'"' | b'$' => {
                let locale = c == b'$' && src.get(i + 1) == Some(&b'"');
                if c == b'$' && !locale {
                    i += 1;
                    word_start = false;
                    continue;
                }
                let (at, at_line) = (i, line);
                i += 1 + usize::from(locale);
                let begin = i;
                while i < src.len() && src[i] != b'"' {
                    if src[i] == b'\\' {
                        i += 1;
                    }
                    if src.get(i) == Some(&b'\n') {
                        line += 1;
                    }
                    i += 1;
                }
                if locale {
                    found.push((at_line, at, src[begin..i.min(src.len())].to_vec()));
                }
            }
            _ => {}
        }
        word_start = matches!(c, b' ' | b'\t' | b'\n' | b';' | b'&' | b'|' | b'(' | b')');
        i += 1;
    }
    found
}

/// A `--dump-po-strings` entry.
fn po_entry(file: &[u8], line: usize, text: &[u8]) -> String {
    let quote = |s: &[u8]| {
        let mut q = String::from("\"");
        for ch in lossy(s).chars() {
            match ch {
                '"' | '\\' => {
                    q.push('\\');
                    q.push(ch);
                }
                '\n' => q.push_str("\\n"),
                _ => q.push(ch),
            }
        }
        q.push('"');
        q
    };
    let mut e = format!("#: {}:{line}\nmsgid ", lossy(file));
    if text.contains(&b'\n') {
        e.push_str("\"\"\n");
        for piece in text.split_inclusive(|&b| b == b'\n') {
            e.push_str(&quote(piece));
            e.push('\n');
        }
    } else {
        e.push_str(&quote(text));
        e.push('\n');
    }
    e.push_str("msgstr \"\"\n");
    e
}

/// An option of the command line that is applied as `set` or `shopt`
/// would.
/// `BASH_ARGV0` in the environment sets `$0` (bash).
fn inherit_argv0(sh: &mut Shell) {
    use std::os::unix::ffi::OsStrExt;
    if let Some(v) = std::env::var_os("BASH_ARGV0") {
        sh.arg0 = v.as_bytes().to_vec();
    }
}

/// The first regular file called `name` in a `PATH` directory, else a
/// command of that name from apkg's `@/` entries.
fn script_in_path(sh: &mut Shell, name: &[u8]) -> Option<Vec<u8>> {
    let path = sh.vars.get(b"PATH")?.to_vec();
    path.split(|&b| b == b':')
        .filter(|d| !d.is_empty() && !d.starts_with(b"@"))
        .map(|d| {
            let mut full = d.to_vec();
            full.push(b'/');
            full.extend_from_slice(name);
            full
        })
        .find(|f| oscall::fs::metadata(&f[..]).is_ok_and(|m| m.is_file()))
        .or_else(|| sh.resolver.search(name, &path))
}

enum StartOpt {
    /// `-x`, `-o name` (on), `+O name` (off, `shopt`)...
    Set(Vec<u8>, bool, bool),
    /// `-o`, `+o`, `-O`, `+O` alone: list the options (`+`: as commands;
    /// `true`: the `shopt` ones).
    List(bool, bool),
}

/// Applies an option of the command line; `false` when it is not one.
fn start_option(sh: &mut Shell, o: StartOpt) -> bool {
    match o {
        StartOpt::List(on, shopt) => {
            let flag = if on { "-o" } else { "+o" };
            let argv: Vec<Vec<u8>> = if shopt {
                let mut v = vec![b"shopt".to_vec()];
                if !on {
                    v.push(b"-p".to_vec());
                }
                v
            } else {
                vec![b"set".to_vec(), flag.into()]
            };
            let _ = if shopt {
                shopt::shopt(sh, &argv)
            } else if let Some(set) = builtins::special(b"set") {
                set(sh, &argv)
            } else {
                Ok(0)
            };
            true
        }
        StartOpt::Set(name, on, true) => match sh.shopt.get_mut(&name) {
            Some(f) => {
                *f = on;
                true
            }
            None => {
                sh.error(format!("{}: invalid shell option name", lossy(&name)));
                false
            }
        },
        StartOpt::Set(name, true, false) if name == b"m" || name == b"monitor" => {
            // An interactive shell turns it on later anyway.
            if !sh.opts.interactive {
                sh.set_monitor(true, true);
            }
            true
        }
        StartOpt::Set(name, on, false) => {
            if name.len() > 1 && !builtins::is_option_name(&name) {
                // Bash names itself as the builtin here.
                let me = sh.arg0.clone();
                sh.error(format!(
                    "{}: {}: invalid option name",
                    lossy(&me),
                    lossy(&name)
                ));
                return false;
            }
            let flag = if on { b'-' } else { b'+' };
            let argv: Vec<Vec<u8>> = if name.len() == 1 {
                vec![b"set".to_vec(), vec![flag, name[0]]]
            } else {
                vec![b"set".to_vec(), vec![flag, b'o'], name]
            };
            match builtins::special(b"set") {
                Some(set) => set(sh, &argv) == Ok(0),
                None => true,
            }
        }
    }
}

fn lossy(b: &[u8]) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(b)
}

fn applets_base(arg0: &[u8]) -> &[u8] {
    let b = arg0.rsplit(|&c| c == b'/').next().unwrap_or(arg0);
    // A login shell is started as `-azsh`.
    b.strip_prefix(b"-").unwrap_or(b)
}
