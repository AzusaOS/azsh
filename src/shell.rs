//! The shell: its state, and the execution of the syntax tree.

use std::collections::HashMap;
use std::rc::Rc;

use crate::applets;
use crate::ast::*;
use crate::builtins;
use crate::parser::{ParseError, Reader};
use crate::path::{self, Resolver};
use crate::sys;
use crate::vars::Vars;

/// Something that stops the normal flow of commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    /// `break n`. Zero signals an invalid loop count, unwinding all
    /// enclosing loops with status 1.
    Break(u32),
    /// `continue n`
    Continue(u32),
    /// `return n`
    Return(i32),
    /// `exit n`, or a fatal error.
    Exit(i32),
    /// An error that ends the current command with this status (an
    /// expansion or a redirection failed).
    Error(i32),
    /// An error that abandons the whole command line being run, with
    /// status 1, or 2 for a usage error (an arithmetic or a bad substitution
    /// error, an assignment to a read-only variable...). A script goes on
    /// with its next line, an interactive shell with its next prompt, and
    /// a subshell exits. `true`: one that also abandons the `eval`, `.`
    /// or `-c` text it is in (an error in an array subscript), where
    /// other ones end just one command of that text.
    Discard(bool),
}

/// How [`Shell::run_text`] runs a text: what its errors end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextKind {
    /// A script file or standard input: the shell's own input.
    Script,
    /// The `-c` command string.
    CommandString,
    /// `eval`, `.`, a trap...: a syntax error ends the text (status 2),
    /// not the shell.
    Nested,
}

/// `set -v`: a command as read, ended by a newline (the last line of
/// the input may have none).
fn verbose_echo(text: &[u8]) {
    let _ = sys::write_all(2, text);
    if !text.is_empty() && !text.ends_with(b"\n") {
        let _ = sys::write_all(2, b"\n");
    }
}

/// What running something gives: a status, or a change of flow.
pub type Exec = Result<i32, Flow>;

/// A variable name and a value.
type NameValue = (Vec<u8>, Vec<u8>);

/// `set -o` options.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// `-e`
    pub errexit: bool,
    /// `-u`
    pub nounset: bool,
    /// `-x`
    pub xtrace: bool,
    /// `-f`
    pub noglob: bool,
    /// `-C`
    pub noclobber: bool,
    /// `-n`
    pub noexec: bool,
    /// `-o pipefail`
    pub pipefail: bool,
    /// `-i`
    pub interactive: bool,
    /// `-m`: job control.
    pub monitor: bool,
    /// `-E`: functions inherit the `ERR` trap.
    pub errtrace: bool,
    /// `-T`: functions inherit the `DEBUG` and `RETURN` traps.
    pub functrace: bool,
    /// `-v`
    pub verbose: bool,
    /// `-a`
    pub allexport: bool,
    /// `-b`
    pub notify: bool,
    /// `-h`
    pub hashall: bool,
    /// `-k`
    pub keyword: bool,
    /// `-p`
    pub privileged: bool,
    /// `-t`
    pub onecmd: bool,
    /// `-B` (stored: brace expansion is done elsewhere)
    pub braceexpand: bool,
    /// `-P`
    pub physical: bool,
    /// `-o vi`
    pub vi: bool,
    /// `-o ignoreeof`
    pub ignoreeof: bool,
    /// `-o posix`
    pub posix: bool,
    /// `-o interactive-comments`
    pub interactive_comments: bool,
    /// `-o nolog` (ignored, as in bash)
    pub nolog: bool,
    /// `-r`: a restricted shell.
    pub restricted: bool,
}

/// A coprocess (`coproc NAME`): its variables and the shell's ends of
/// its pipes.
pub(crate) struct Coproc {
    pub name: Vec<u8>,
    pub pid: u32,
    pub fds: [i32; 2],
}

/// A running shell.
pub struct Shell {
    /// Whether fresh scripts should retain the system PATH.
    keep_path: bool,
    /// Variables.
    pub vars: Vars,
    /// Functions.
    pub funcs: HashMap<Vec<u8>, Rc<Command>>,
    /// `$1`...
    pub positional: Vec<Vec<u8>>,
    /// `$0`
    pub arg0: Vec<u8>,
    /// `$?`
    pub status: i32,
    /// `$!`
    pub last_bg: Option<u32>,
    /// `$$`: the pid of the main shell, also in subshells.
    pub pid: u32,
    /// Options.
    pub opts: Options,
    /// Command lookup.
    pub resolver: Resolver,
    /// Jobs: background commands, and stopped ones.
    pub jobs: crate::jobs::JobTable,
    /// Traps, `EXIT` included.
    pub traps: crate::trap::Traps,
    /// The statuses of the commands of the last pipeline (`$PIPESTATUS`).
    pub pipestatus: Vec<i32>,
    /// The terminal, with job control; -1 without.
    pub tty_fd: i32,
    /// Error messages without the `name: line N: ` prefix (a builtin run
    /// as a fallback applet, which reports as the utility would).
    pub bare_errors: bool,
    /// The process group of the shell, with job control.
    pub shell_pgid: u32,
    /// The process group the shell started in, given the terminal back
    /// on exit.
    pub orig_pgid: u32,
    /// The terminal settings of the shell, put back after a job stops.
    pub shell_tmodes: Option<sys::Termios>,
    /// Commands run so far, to tell two `exit` in a row.
    pub command_count: u64,
    /// When `exit` warned of stopped jobs: the command count at which a
    /// second `exit` ends the shell all the same.
    pub exit_warned: Option<u64>,
    /// In a forked subshell: `exit` ends this process.
    pub is_child: bool,
    /// Above 0 while running a condition (`if`, `while`, `&&`...), where
    /// `set -e` does not apply.
    pub no_errexit: u32,
    /// Nesting of loops, for `break` and `continue`.
    pub loop_depth: u32,
    /// Nesting of function calls, for `return`.
    pub func_depth: u32,
    /// Nesting of `.`/`source`, for `return`.
    pub source_depth: u32,
    /// The current builtin has fatal error semantics in POSIX mode.
    posix_special: bool,
    /// The builtin abandoned this input line due to excess arguments.
    pub(crate) usage_error: bool,
    /// Command responsible for any descriptor variable assignments.
    pub(crate) redirect_command: Option<String>,
    /// `shopt` options.
    pub shopt: crate::shopt::ShoptOptions,
    /// The whole match and the groups of the last `[[ =~ ]]` (what
    /// `BASH_REMATCH` holds).
    pub rematch: Vec<Vec<u8>>,
    /// Process substitutions in use: the shell's descriptor and the pid.
    pub procsubs: Vec<(i32, u32)>,
    /// History, line editing and completion.
    pub edit: crate::edit::EditState,
    /// State of the special variables (`$RANDOM`, `$LINENO`...).
    pub specials: crate::params::Specials,
    /// The state of aliases, the directory stack, `enable`, `getopts`...
    pub misc: crate::builtins_misc::MiscState,
    /// In a child forked for a simple command: the parent ran its `DEBUG`
    /// trap already.
    pub(crate) debug_done: bool,
    /// `$BASH_COMMAND`: the command running, or the one a trap
    /// interrupted.
    pub(crate) bash_command: String,
    /// In a forked child: the job table is the parent's, shown by `jobs`
    /// but not waited for.
    pub(crate) jobs_inherited: bool,
    /// This process is a command substitution: `wait` takes the
    /// parent's jobs for its own, as in bash (see `builtins_jobs::wait`).
    pub(crate) in_comsub: bool,
    /// Stopped jobs `kill` signalled: shown again once the command is
    /// done (its redirections undone), as bash does.
    pub(crate) job_notes: Vec<usize>,
    /// The coprocesses running: once one is reaped, its variables are
    /// unset and its descriptors closed, as in bash.
    pub(crate) coprocs: Vec<Coproc>,
    /// Somewhere in a command substitution: jobs killed by signals are
    /// not reported, as in bash.
    pub(crate) under_comsub: bool,
    /// Background jobs a signal killed, to report (`line N: pid Killed
    /// cmd`) when the next command starts, as a script's bash does.
    pub(crate) killed_reports: Vec<String>,
    /// A command started: the reports are shown at its line.
    reports_armed: bool,
    /// Declaration and body opening lines for each function.
    func_lines: HashMap<Vec<u8>, (usize, usize)>,
    /// Compound diagnostics use the end of the complete input, or the
    /// current function's body opening when executing a function.
    compound_line: usize,
    /// `$BASH_SUBSHELL`: how many subshells deep this process is.
    pub(crate) subshell_level: u32,
    /// See [`Shell::defer_subshell_level`].
    subshell_pending: bool,
    /// The pending level above was counted: an external command takes
    /// it back, as bash counts no subshell for it.
    subshell_counted: bool,
    /// Command substitutions run so far: an assignment-only command's
    /// status is that of the last one it ran, if any.
    pub(crate) substs_run: u64,
    /// `eval`, `.` and command or process substitutions this command
    /// runs in: `set -x` repeats the first character of `PS4` as many
    /// more times.
    pub(crate) trace_level: usize,
    /// Destination selected by BASH_XTRACEFD. A failed assignment leaves
    /// the previous destination active even though the variable changes.
    xtrace_fd: Option<i32>,
    /// Redirections whose saved copies may need moving away from a
    /// descriptor subsequently named by a nested command.
    pub(crate) saved_fds: Vec<(i32, Option<i32>)>,
    /// An enclosing compound command supplied explicit standard input.
    compound_stdin: bool,
    /// Variables to restore on return from the current prefixed function.
    saved_function_env: TempAssignments,
}

#[derive(Default)]
pub(crate) struct TempAssignments {
    vars: Vec<(Vec<u8>, Option<crate::vars::Var>)>,
    // Names promoted to locals by this function. On the first unset
    // these retain the export flag from the function's environment.
    localized: Vec<Vec<u8>>,
    // The three shopt flags affected by entering POSIX mode. Other
    // shopt changes made by a function must survive the call.
    posix_flags: Option<(bool, bool, bool)>,
}

impl TempAssignments {
    /// Remove a name from the temporary layer and return the binding it hid.
    /// For repeated prefixes the first entry holds the original binding.
    fn take_previous(&mut self, name: &[u8]) -> Option<Option<crate::vars::Var>> {
        let index = self.vars.iter().position(|(key, _)| key == name)?;
        let (_, previous) = self.vars.remove(index);
        self.vars.retain(|(key, _)| key != name);
        Some(previous)
    }
}

/// Bytes of a value, for messages.
pub fn lossy(b: &[u8]) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(b)
}

impl Shell {
    /// A shell with the process's environment. A working system apkg mount
    /// enables [`PATH` rewriting](crate::path) unless `keep_path` is true.
    pub fn new(arg0: Vec<u8>, keep_path: bool) -> Shell {
        use std::os::unix::ffi::OsStringExt;
        let env = std::env::vars_os().map(|(k, v)| (k.into_vec(), v.into_vec()));
        Self::from_env(arg0, keep_path, env)
    }

    fn from_env(arg0: Vec<u8>, keep_path: bool, env: impl Iterator<Item = NameValue>) -> Shell {
        let mut vars = Vars::from_env(env);
        let system = vars
            .get(b"PATH")
            .map(path::system_dirs_in)
            .unwrap_or_default();
        let keep_path = keep_path || !crate::apkg::system_available();
        if let Some(path) = path::startup(vars.get(b"PATH"), !keep_path) {
            let _ = vars.set(b"PATH", path);
            vars.export(b"PATH", true);
        }
        for (k, v) in [
            (&b"IFS"[..], &b" \t\n"[..]),
            (b"PS4", b"+ "),
            (b"OPTIND", b"1"),
        ] {
            if vars.get(k).is_none() {
                let _ = vars.set(k, v);
            }
        }
        if let Ok(cwd) = sys::getcwd() {
            let _ = vars.set(b"PWD", cwd);
            vars.export(b"PWD", true);
        }
        let pid = sys::getpid();
        let _ = vars.set(b"PPID", oscall::process::parent_id().to_string());
        let mut resolver = Resolver::new(vars.get(b"HOME").map(<[u8]>::to_vec));
        resolver.system = system;
        let mut sh = Shell {
            keep_path,
            vars,
            funcs: HashMap::new(),
            positional: Vec::new(),
            arg0,
            status: 0,
            last_bg: None,
            pid,
            opts: Options {
                hashall: true,
                braceexpand: true,
                interactive_comments: true,
                ..Options::default()
            },
            resolver,
            jobs: Default::default(),
            traps: crate::trap::Traps::new(),
            pipestatus: vec![0],
            tty_fd: -1,
            bare_errors: false,
            shell_pgid: pid,
            orig_pgid: 0,
            shell_tmodes: None,
            command_count: 0,
            exit_warned: None,
            is_child: false,
            no_errexit: 0,
            loop_depth: 0,
            func_depth: 0,
            source_depth: 0,
            posix_special: false,
            usage_error: false,
            redirect_command: None,
            shopt: crate::shopt::ShoptOptions::default(),
            rematch: Vec::new(),
            procsubs: Vec::new(),
            edit: crate::edit::EditState::default(),
            specials: Default::default(),
            substs_run: 0,
            trace_level: 0,
            xtrace_fd: None,
            saved_fds: Vec::new(),
            compound_stdin: false,
            saved_function_env: TempAssignments::default(),
            misc: Default::default(),
            debug_done: false,
            bash_command: String::new(),
            jobs_inherited: false,
            in_comsub: false,
            job_notes: Vec::new(),
            coprocs: Vec::new(),
            under_comsub: false,
            killed_reports: Vec::new(),
            reports_armed: false,
            func_lines: HashMap::new(),
            compound_line: 0,
            subshell_level: 0,
            subshell_pending: false,
            subshell_counted: false,
        };
        sh.specials.shell_name = sh.arg0.clone();
        sh.opts.ignoreeof = sh.vars.get(b"IGNOREEOF").is_some();
        sh.init_vars();
        if let Some(value) = sh.vars.get(b"BASH_XTRACEFD").map(<[u8]>::to_vec) {
            sh.set_xtrace_fd(Some(&value));
        }
        sh
    }

    /// Writes an error message to standard error, as bash does:
    /// `name: line N: msg` (`name` is the script, or `$0`), or
    /// `azsh: msg` in an interactive shell.
    pub fn error(&self, msg: impl AsRef<str>) {
        let mut line = self.error_prefix();
        line.extend_from_slice(msg.as_ref().as_bytes());
        line.push(b'\n');
        let _ = sys::write_all(2, &line);
    }

    /// What error messages start with: `name: line N: `, or `name: `.
    pub fn error_prefix(&self) -> Vec<u8> {
        if self.bare_errors {
            return Vec::new();
        }
        let mut p = self.error_name().to_vec();
        let line = self.specials.lineno;
        // Bash says `line 0` too, before any command.
        if !self.specials.interactive_shell {
            p.extend_from_slice(format!(": line {line}: ").as_bytes());
        } else {
            p.extend_from_slice(b": ");
        }
        p
    }

    /// The name error messages start with: the file being read (as
    /// `$BASH_SOURCE`), else `$0`; the shell's own name when interactive.
    pub fn error_name(&self) -> &[u8] {
        if self.specials.interactive_shell {
            let n = &self.specials.shell_name;
            return n.rsplit(|&c| c == b'/').next().unwrap_or(n);
        }
        if self.specials.source.is_empty() {
            &self.arg0
        } else {
            &self.specials.source
        }
    }

    /// Writes an error message as bash's `report_error` does: under
    /// `set -e`, the shell then exits (status 1), what the returned flow
    /// says.
    pub fn report_error(&self, msg: impl AsRef<str>) -> Option<Flow> {
        self.error(msg);
        self.opts.errexit.then_some(Flow::Exit(1))
    }

    /// Abandons the command line being run (see [`Flow::Discard`]).
    pub fn discard(&self, hard: bool) -> Flow {
        Flow::Discard(hard)
    }

    /// A directly invoked special builtin in a non-interactive POSIX
    /// shell. A `command` prefix strips this behavior.
    pub(crate) fn posix_special(&self) -> bool {
        self.posix_special
    }

    /// An error that ends a non-interactive shell (`${x?}`, `set -u`):
    /// with status 1, or 127 running `-c` as bash; an interactive shell
    /// only abandons the command line.
    pub fn fatal(&self) -> Flow {
        if self.specials.interactive_shell {
            return self.discard(false);
        }
        // In the `EXIT` trap: the shell's status stays.
        if let Some(st) = self.traps.exiting {
            return Flow::Exit(st);
        }
        // bash's `-c` quirk: 127, but 1 under `set -e`.
        Flow::Exit(
            if self.misc.command_string && !self.is_child && !self.opts.errexit {
                127
            } else {
                1
            },
        )
    }

    /// An error that abandons the command line, or in POSIX mode ends a
    /// non-interactive shell (an assignment to a read-only variable, an
    /// arithmetic error in `$((...))`).
    pub fn discard_posix_fatal(&self) -> Flow {
        if self.opts.posix {
            self.fatal()
        } else {
            self.discard(false)
        }
    }

    /// `$IFS`.
    pub fn ifs(&self) -> Vec<u8> {
        self.vars
            .get(b"IFS")
            .map_or_else(|| b" \t\n".to_vec(), <[u8]>::to_vec)
    }

    /// Gives `PS1` and `PS2` their defaults when unset. Only an
    /// interactive shell has them: scripts test `$PS1` to tell.
    pub fn set_default_prompts(&mut self) {
        for (k, v) in [(&b"PS1"[..], &b"\\w \\$ "[..]), (b"PS2", b"> ")] {
            if self.vars.get(k).is_none() {
                let _ = self.vars.set(k, v);
            }
        }
    }

    // ---- running source text -------------------------------------------------

    /// Runs all of `src`, one complete command at a time, as `eval`
    /// does (see [`TextKind::Nested`]). Returns the status, or the flow
    /// that stopped it (`exit`, `return`).
    pub fn run_source(&mut self, src: &[u8]) -> Exec {
        self.run_text(src, TextKind::Nested, 1)
    }

    /// [`Shell::run_source`], with `src` starting on line `line` (for
    /// `$LINENO` in the `ERR` and `DEBUG` traps).
    pub fn run_source_at(&mut self, src: &[u8], line: usize) -> Exec {
        self.run_text(src, TextKind::Nested, line)
    }

    /// Runs `src` as [`Shell::run_source`], its syntax errors naming
    /// `input` (`eval`...) and its lines counted from `first_line`.
    pub fn run_source_as(&mut self, src: &[u8], input: &[u8], first_line: usize) -> Exec {
        let saved = self.specials.input_name.replace(input.to_vec());
        let r = self.run_text(src, TextKind::Nested, first_line);
        self.specials.input_name = saved;
        r
    }

    /// Runs all of `src`, one complete command at a time; `kind` says
    /// what its errors end.
    pub fn run_text(&mut self, src: &[u8], kind: TextKind, first_line: usize) -> Exec {
        let mut source = Reader::new(src).starting_at_line(first_line);
        loop {
            // Only top-level input is eligible. The text of an eval,
            // trap or sourced file must never be history-expanded again.
            let history = self.edit.history_on
                && (kind == TextKind::Script
                    || kind == TextKind::CommandString && self.edit.history_enabled_by_command);
            let mut expanded;
            let parser = if history {
                let (line, rest) = source.remaining_input();
                let mut lines = rest.split_inclusive(|&b| b == b'\n');
                let (n, text) = crate::edit::script_input(self, line, |buf| {
                    if let Some(next) = lines.next() {
                        buf.extend_from_slice(next);
                    }
                });
                if n == 0 {
                    return Ok(self.status);
                }
                source.advance_input(n, &text);
                expanded = Reader::new(&text).starting_at_line(line);
                &mut expanded
            } else {
                &mut source
            };
            parser.set_posix(self.opts.posix);
            parser.encoding = self.encoding();
            let command = parser.next_command_with_extglob(self.alias_table(), self.shopt.extglob);
            self.parser_warnings(parser);
            match command {
                Ok(Some(prog)) => {
                    if self.opts.verbose {
                        verbose_echo(parser.last_text());
                    }
                    if self.opts.noexec {
                        continue;
                    }
                    let last_line = parser.last_line();
                    // The last command of `-c` may replace the shell.
                    let ending = kind == TextKind::CommandString
                        && !self.is_child
                        && src[source.offset().min(src.len())..]
                            .iter()
                            .all(u8::is_ascii_whitespace);
                    let previous = std::mem::replace(&mut self.compound_line, last_line);
                    let r = if ending {
                        self.run_program_ending(&prog, false)
                    } else {
                        self.run_program(&prog)
                    };
                    self.compound_line = previous;
                    match r {
                        Ok(_) => {}
                        Err(Flow::Discard(hard)) => {
                            let caught = match kind {
                                TextKind::Script => true,
                                TextKind::CommandString => !hard,
                                TextKind::Nested => !hard && !self.is_child,
                            };
                            if !caught {
                                return Err(Flow::Discard(hard));
                            }
                            if kind != TextKind::Script || self.status == 0 {
                                self.status = 1;
                            }
                        }
                        Err(f) => return Err(f),
                    }
                    // `set -t`: one command, read from a file or standard
                    // input.
                    if self.opts.onecmd && kind == TextKind::Script {
                        return Err(Flow::Exit(self.status));
                    }
                }
                Ok(None) if history => continue,
                Ok(None) => return Ok(self.status),
                Err(e) => {
                    self.syntax_error_in(&e, parser);
                    if !self.opts.errexit && parser.recover_compound_assignment() {
                        if self.opts.posix {
                            return Err(self.fatal());
                        }
                        self.status = 1;
                        continue;
                    }
                    if e.msg == crate::parser::HEREDOC_MAX_MSG {
                        return Err(Flow::Exit(if kind == TextKind::Nested { 1 } else { 2 }));
                    }
                    // Bash reports an unexpected token inside `${ list; }`
                    // as a fatal expansion error in a `-c` string.
                    self.status = if kind == TextKind::CommandString
                        && !self.opts.errexit
                        && parser.substitution_syntax_error()
                    {
                        127
                    } else {
                        2
                    };
                    // In POSIX mode, one in `eval` or `.` ends a
                    // non-interactive shell too.
                    let ends_shell = kind != TextKind::Nested || self.posix_special();
                    if !ends_shell || self.opts.interactive {
                        return Ok(self.status);
                    }
                    return Err(Flow::Exit(self.status));
                }
            }
        }
    }

    /// The aliases to expand, when they are.
    pub fn alias_table(&self) -> Option<&crate::parser::Aliases> {
        self.shopt.expand_aliases.then_some(&self.misc.aliases)
    }

    fn parser_warnings(&mut self, reader: &Reader) {
        let saved = self.specials.lineno;
        for (line, warning) in reader.warnings() {
            self.specials.lineno = *line;
            self.error(warning);
        }
        self.specials.lineno = saved;
    }

    /// Writes a syntax error as bash does: `name: line N: msg`, or
    /// `name: input: line N: msg` when the text read is not the script
    /// itself (`-c`, `eval`); just `name: msg` at the prompt.
    fn syntax_error(&self, e: &ParseError) {
        for (line, note) in &e.notes {
            self.syntax_error(&ParseError {
                msg: note.clone(),
                incomplete: false,
                line: *line,
                notes: Vec::new(),
            });
        }
        let name = self.error_name();
        let mut line = name.to_vec();
        line.extend_from_slice(b": ");
        if !self.opts.interactive {
            let input = self.specials.input_name.as_deref().unwrap_or(name);
            if self.specials.interactive_shell || input != name {
                line.extend_from_slice(input);
                line.extend_from_slice(b": ");
            }
            line.extend_from_slice(format!("line {}: ", e.line).as_bytes());
        }
        // A message of several lines: each with the prefix.
        let prefix = line.clone();
        for (i, part) in e.msg.split('\n').enumerate() {
            if i > 0 {
                line.extend_from_slice(&prefix);
            }
            line.extend_from_slice(part.as_bytes());
            line.push(b'\n');
        }
        let _ = sys::write_all(2, &line);
    }

    /// Reports a syntax error, with the line it is on as bash does.
    fn syntax_error_in(&self, e: &ParseError, reader: &Reader) {
        self.syntax_error(e);
        if e.msg.contains("syntax error near ") && !self.opts.interactive {
            let text = lossy(reader.line_text(e.line)).into_owned();
            let quoted = ParseError {
                msg: format!("`{text}'"),
                incomplete: false,
                line: e.line,
                notes: Vec::new(),
            };
            self.syntax_error(&quoted);
        }
    }

    /// Reads commands from descriptor `fd` a line at a time (prompting
    /// when interactive) and runs them. Returns the exit status.
    pub fn run_interactive(&mut self, fd: i32) -> i32 {
        let mut buf: Vec<u8> = Vec::new();
        let mut eof = false;
        // The line `buf` starts on, for `$LINENO`.
        let mut first_line = 1;
        loop {
            self.reap_jobs();
            if self.opts.interactive {
                match crate::edit::read_input(self, fd, &mut buf) {
                    crate::edit::Read::Line => {}
                    crate::edit::Read::Eof => eof = true,
                    crate::edit::Read::Discard => {
                        buf.clear();
                        continue;
                    }
                    crate::edit::Read::Exit(n) => return self.finish(n),
                }
            } else if self.edit.history_on && buf.is_empty() {
                let (n, text) = crate::edit::script_input(self, first_line, |line| {
                    read_line(fd, line);
                });
                if n > 0 && text.is_empty() {
                    continue;
                }
                buf = text;
                eof = n == 0 || !buf.ends_with(b"\n");
            } else if !read_line(fd, &mut buf) {
                eof = true;
            }
            if buf.is_empty() && eof {
                if self.opts.interactive && self.exit_blocked(true) {
                    eof = false;
                    continue;
                }
                break;
            }
            let mut parser = Reader::new(&buf).starting_at_line(first_line);
            parser.set_input_complete(eof);
            let mut need_more = false;
            let consumed = loop {
                let start = parser.offset();
                parser.set_posix(self.opts.posix);
                parser.encoding = self.encoding();
                let command =
                    parser.next_command_with_extglob(self.alias_table(), self.shopt.extglob);
                if eof || !command.as_ref().is_err_and(|e| e.incomplete) {
                    self.parser_warnings(&parser);
                }
                match command {
                    Ok(Some(prog)) => {
                        if self.opts.verbose {
                            verbose_echo(parser.last_text());
                        }
                        if self.opts.noexec {
                            continue;
                        }
                        let previous =
                            std::mem::replace(&mut self.compound_line, parser.last_line());
                        let result = self.run_program(&prog);
                        self.compound_line = previous;
                        match result {
                            Ok(_) => {}
                            Err(Flow::Exit(n)) => return self.finish(n),
                            Err(Flow::Return(n) | Flow::Error(n)) => self.status = n,
                            Err(Flow::Discard(_)) => {
                                if self.status == 0 {
                                    self.status = 1;
                                }
                            }
                            Err(Flow::Break(_) | Flow::Continue(_)) => {}
                        }
                        // `set -t`: exit after one command.
                        if self.opts.onecmd {
                            let status = self.status;
                            return self.finish(status);
                        }
                    }
                    Ok(None) => break parser.offset(),
                    Err(e) if e.incomplete && !eof => {
                        need_more = true;
                        break start;
                    }
                    Err(e) => {
                        self.syntax_error_in(&e, &parser);
                        self.status = 2;
                        if !self.opts.interactive || e.msg == crate::parser::HEREDOC_MAX_MSG {
                            return self.finish(2);
                        }
                        break buf.len();
                    }
                }
            };
            let done = if need_more {
                consumed.min(buf.len())
            } else {
                buf.len()
            };
            first_line += buf[..done].iter().filter(|&&b| b == b'\n').count();
            buf.drain(..done);
            if eof {
                break;
            }
        }
        if self.opts.interactive {
            let word: &[u8] = if self.edit.login {
                b"logout\n"
            } else {
                b"exit\n"
            };
            let _ = sys::write_all(2, word);
        }
        let status = self.status;
        self.finish(status)
    }

    /// Runs the `EXIT` trap and returns the final status. The main shell
    /// also hangs up its stopped jobs and gives the terminal back.
    pub fn finish(&mut self, status: i32) -> i32 {
        let status = self.exit_actions(status);
        self.hangup_jobs();
        status
    }

    fn exit_actions(&mut self, status: i32) -> i32 {
        // A login shell's `~/.azsh_logout` runs first, with `$?` from
        // before `exit`, as bash's.
        if crate::edit::logs_out(self) {
            self.edit.login = false;
            crate::edit::logout(self);
        }
        self.status = status;
        let status = match self.run_exit_trap() {
            Err(Flow::Exit(n)) => n,
            _ => status,
        };
        if !self.is_child && !self.specials.interactive_shell {
            crate::edit::save(self);
        }
        // A new EXIT trap installed during the action must not run
        // again as the stack unwinds to finish().
        self.traps.sig[0] = None;
        status
    }

    /// The prompt `which` (`PS1`, `PS2`), escapes decoded and expanded;
    /// `\[`/`\]` are left as bytes 1 and 2 for the line editor.
    pub(crate) fn prompt(&mut self, which: &[u8]) -> Vec<u8> {
        crate::edit::prompt::render(self, which)
    }

    // ---- lists ---------------------------------------------------------------

    /// Runs a list.
    pub fn run_program(&mut self, prog: &Program) -> Exec {
        if self.traps.depth == 0 && self.opts.interactive && !self.is_child {
            // A Ctrl-C typed at the prompt is not for this command.
            if self.traps.sig[sys::sig::SIGINT as usize].is_none() {
                crate::trap::take_pending(sys::sig::SIGINT);
            }
        }
        // A script hears of background jobs killed as a command starts.
        if self.traps.depth == 0 && !self.jobs.is_empty() && !self.specials.interactive_shell {
            self.update_jobs();
            self.reports_armed = !self.killed_reports.is_empty();
        }
        self.traps.depth += 1;
        let r = self.run_list(prog);
        self.traps.depth -= 1;
        r
    }

    fn run_list(&mut self, prog: &Program) -> Exec {
        for item in prog {
            // `set -n` takes effect at once (`set -n; echo hi` runs no
            // echo); interactive shells ignore it.
            if self.opts.noexec && !self.specials.interactive_shell {
                return Ok(self.status);
            }
            self.run_pending_traps()?;
            if self.opts.notify {
                self.notify_now();
            }
            self.command_count += 1;
            if item.background {
                self.status = self.spawn_background(&item.and_or)?;
                continue;
            }
            let mark = self.procsubs.len();
            self.usage_error = false;
            let r = self.run_and_or(&item.and_or);
            if !self.job_notes.is_empty() {
                self.show_job_notes();
            }
            if self.procsubs.len() > mark {
                self.close_procsubs(mark);
            }
            if let Err(Flow::Discard(_)) = r {
                self.status = if self.usage_error { 2 } else { 1 };
            }
            let (status, errexit_applies) = r?;
            self.status = status;
            self.run_pending_traps()?;
            if status != 0 && errexit_applies && self.no_errexit == 0 {
                self.run_err_trap()?;
                self.status = status;
                if self.opts.errexit {
                    return Err(Flow::Exit(status));
                }
            }
        }
        Ok(self.status)
    }

    /// Runs an and-or list. Returns the status, and whether `set -e`
    /// applies to it (its last pipeline ran and was not negated).
    fn run_and_or(&mut self, ao: &AndOr) -> Result<(i32, bool), Flow> {
        let has_rest = !ao.rest.is_empty();
        if has_rest {
            self.no_errexit += 1;
        }
        let first = self.run_pipeline(&ao.first);
        if has_rest {
            self.no_errexit -= 1;
        }
        let mut status = first?;
        // `false || echo $?`: the next pipeline sees this status.
        self.status = status;
        let mut last_ran = !has_rest;
        let mut negated = ao.first.negate;
        for (i, (conn, pl)) in ao.rest.iter().enumerate() {
            let run = match conn {
                Connector::And => status == 0,
                Connector::Or => status != 0,
            };
            if !run {
                continue;
            }
            let is_last = i + 1 == ao.rest.len();
            if !is_last {
                self.no_errexit += 1;
            }
            let r = self.run_pipeline(pl);
            if !is_last {
                self.no_errexit -= 1;
            }
            status = r?;
            self.status = status;
            last_ran = is_last;
            negated = pl.negate;
        }
        // A compound command (but a subshell, `[[ ]]` and `(( ))`) leaves
        // `ERR` and `set -e` to the commands in it.
        let last = ao.rest.last().map_or(&ao.first, |(_, pl)| pl);
        let simple = last.commands.len() != 1 || !defers_errors(&last.commands[0]);
        Ok((status, last_ran && !negated && simple))
    }

    fn spawn_background(&mut self, ao: &AndOr) -> Exec {
        self.update_jobs();
        // A lone pipeline runs as a job of its own processes, as in bash;
        // anything else in a subshell.
        if ao.rest.is_empty() && ao.first.commands.len() > 1 && !ao.first.negate {
            return match self.launch_pipeline(&ao.first.commands, false) {
                Some(job) => {
                    self.add_background(job);
                    Ok(0)
                }
                None => Err(Flow::Error(1)),
            };
        }
        // A lone simple command: the `DEBUG` trap runs in the shell, which
        // may skip the command (bash's `extdebug`).
        let lone = ao.rest.is_empty() && ao.first.commands.len() == 1 && !ao.first.negate;
        let debug_done = lone && matches!(ao.first.commands[0], Command::Simple(_));
        if debug_done && !self.debug_before_fork(&ao.first.commands[0])? {
            return Ok(0);
        }
        // A literal leading `%` followed by `&` resumes a job in this
        // shell. Forking would lose the job table and replace `$!`.
        if lone
            && let Command::Simple(cmd) = &ao.first.commands[0]
            && matches!(cmd.words.first().and_then(|w| w.first()),
                Some(WordPart::Lit(text)) if text.starts_with(b"%"))
        {
            let argv = self.expand_words(&cmd.words)?;
            let last = argv.last().cloned();
            let result = self.run_job_spec(argv, true);
            if let Some(word) = last {
                let _ = self.vars.set(b"_", word);
            }
            return result;
        }
        let mut pgid = 0;
        let jc = self.job_control();
        match self.fork_job(&mut pgid, false) {
            Err(e) => {
                self.error(format!("fork: {}", sys::strerror(e)));
                Err(Flow::Error(1))
            }
            Ok(Some(pid)) => {
                let text = crate::print::and_or(ao);
                let job = crate::jobs::Job::new(
                    pgid,
                    vec![crate::jobs::Proc {
                        pid,
                        state: crate::jobs::ProcState::Running,
                        text,
                    }],
                    true,
                    false,
                );
                self.add_background(job);
                Ok(0)
            }
            Ok(None) => {
                if !jc {
                    // Without job control, a background command does not
                    // get the terminal's signals nor its input.
                    self.ignore_in_background();
                    if !self.compound_stdin
                        && let Ok(fd) = sys::open(b"/dev/null", sys::OpenMode::Read)
                    {
                        let _ = sys::dup2(fd, 0);
                        if fd != 0 {
                            sys::close(fd);
                        }
                    }
                }
                // An asynchronous command has no jobs of the parent's.
                self.forget_inherited_jobs();
                // A lone command replaces the subshell, as in bash.
                if lone {
                    self.debug_done = debug_done;
                    let status = self.run_command_last(&ao.first.commands[0]);
                    self.exit_child(status)
                }
                self.forget_inherited_jobs();
                let status = match self.run_and_or(ao) {
                    Ok((s, _)) => s,
                    Err(Flow::Exit(n) | Flow::Return(n) | Flow::Error(n)) => n,
                    Err(Flow::Discard(_)) => 1,
                    Err(_) => self.status,
                };
                self.exit_child(status)
            }
        }
    }

    /// Registers a job started in the background: `$!`, and `[1] pid` in
    /// an interactive shell.
    pub(crate) fn add_background(&mut self, job: crate::jobs::Job) {
        let last = job.procs.last().map_or(0, |p| p.pid);
        self.last_bg = Some(last);
        let id = self.add_job(job);
        if self.opts.interactive && !self.is_child {
            let _ = sys::write_all(2, format!("[{id}] {last}\n").as_bytes());
        }
    }

    /// In a background subshell without job control: Ctrl-C and Ctrl-\
    /// are not for it.
    fn ignore_in_background(&mut self) {
        self.traps.ignore_from_start(sys::sig::SIGINT);
        self.traps.ignore_from_start(sys::sig::SIGQUIT);
        self.sync_signal(sys::sig::SIGINT);
        self.sync_signal(sys::sig::SIGQUIT);
    }

    /// Sets up the state of a freshly forked subshell.
    pub fn enter_child(&mut self) {
        self.is_child = true;
        self.subshell_level += 1;
        // The parent's jobs stay visible to `jobs` (as in `$(jobs -p)`)
        // until the child makes a job of its own or is a `( )` subshell.
        self.jobs_inherited = !self.jobs.is_empty();
        self.in_comsub = false;
        // The parent's to report.
        self.killed_reports.clear();
        self.reports_armed = false;
        if self.opts.interactive {
            self.opts.interactive = false;
        }
        // `set -m` still shows in `$-` (job control is off all the same,
        // see `job_control`), as in bash.
        self.reset_traps_in_child();
    }

    /// In a child forked for a simple command (`simple`): `$BASH_SUBSHELL`
    /// counts it only after its words are expanded, as in bash.
    fn defer_subshell_level(&mut self, simple: bool) {
        if simple {
            self.subshell_level -= 1;
            self.subshell_pending = true;
        }
    }

    /// Ends a forked subshell.
    pub fn exit_child(&mut self, status: i32) -> ! {
        let status = self.finish(status);
        sys::exit(status)
    }

    // ---- pipelines -----------------------------------------------------------

    fn run_pipeline(&mut self, pl: &Pipeline) -> Exec {
        if pl.negate {
            self.no_errexit += 1;
        }
        let r = if pl.commands.len() == 1 {
            self.run_command(&pl.commands[0])
        } else {
            self.run_multi(&pl.commands)
        };
        if pl.negate {
            self.no_errexit -= 1;
        }
        let status = r?;
        // A compound command leaves what its last pipeline set, as in bash
        // (but `[[ ]]` and `(( ))`, which are commands of their own).
        let sets = match &pl.commands[..] {
            [Command::Compound(c, _)] => matches!(**c, Compound::Cond(..) | Compound::Arith(..)),
            [_] => true,
            _ => false,
        };
        if sets {
            self.pipestatus = vec![status];
        }
        Ok(if pl.negate {
            (status == 0) as i32
        } else {
            status
        })
    }

    fn run_multi(&mut self, cmds: &[Command]) -> Exec {
        // The pipeline's line, for what is said of it.
        self.set_lineno(cmds.first().map_or(0, command_line));
        if self.shopt.lastpipe && !self.job_control() {
            return self.run_lastpipe(cmds);
        }
        match self.launch_pipeline(cmds, true) {
            Some(job) => Ok(self.wait_foreground(job)),
            None => Ok(1),
        }
    }

    /// `shopt -s lastpipe` without job control: the last command runs in
    /// the shell itself, reading from the pipe, as in bash.
    fn run_lastpipe(&mut self, cmds: &[Command]) -> Exec {
        let (last, rest) = cmds.split_last().expect("a pipeline");
        let mut read = None;
        let Some(job) = self.launch_procs(rest, true, Some(&mut read)) else {
            return Ok(1);
        };
        let Some(read) = read else {
            // The last pipe could not be made: as if the rest failed.
            return Ok(self.wait_foreground(job));
        };
        let saved = if read != 0 && sys::is_open(0) {
            sys::dup_above(0, sys::SAVE_FD_BASE).ok()
        } else {
            None
        };
        // With standard input closed, the pipe may be on it already.
        let _ = sys::dup2(read, 0);
        if read != 0 {
            sys::close(read);
        }
        let r = self.run_command(last);
        match saved {
            Some(fd) => {
                let _ = sys::dup2(fd, 0);
                sys::close(fd);
            }
            None => sys::close(0),
        }
        let status = match &r {
            Ok(s) => *s,
            Err(_) => self.status,
        };
        self.wait_foreground(job);
        self.pipestatus.push(status);
        r?;
        Ok(if self.opts.pipefail {
            self.pipestatus
                .iter()
                .rev()
                .find(|&&s| s != 0)
                .copied()
                .unwrap_or(0)
        } else {
            status
        })
    }

    /// Starts the processes of a pipeline, as one job. `fg`: it gets the
    /// terminal. `None` when not even the first could start.
    fn launch_pipeline(&mut self, cmds: &[Command], fg: bool) -> Option<crate::jobs::Job> {
        self.launch_procs(cmds, fg, None)
    }

    /// [`launch_pipeline`](Self::launch_pipeline); with `out`, the last
    /// command writes into one more pipe, whose read end goes there.
    fn launch_procs(
        &mut self,
        cmds: &[Command],
        fg: bool,
        out: Option<&mut Option<i32>>,
    ) -> Option<crate::jobs::Job> {
        use crate::jobs::{Job, Proc, ProcState};
        let mut procs = Vec::with_capacity(cmds.len());
        let mut pgid = 0;
        let mut prev_read: Option<i32> = None;
        for (i, cmd) in cmds.iter().enumerate() {
            let last = i + 1 == cmds.len() && out.is_none();
            let pipe = if last {
                None
            } else {
                match sys::pipe() {
                    Ok(p) => Some(p),
                    Err(e) => {
                        self.error(format!("pipe: {}", sys::strerror(e)));
                        if let Some(r) = prev_read {
                            sys::close(r);
                        }
                        break;
                    }
                }
            };
            // The `DEBUG` trap of a simple command runs in the shell, before
            // the fork, as in bash.
            let simple = matches!(cmd, Command::Simple(_));
            let run = !simple || self.debug_before_fork(cmd).unwrap_or(true);
            match self.fork_job(&mut pgid, fg) {
                Err(e) => {
                    self.error(format!("fork: {}", sys::strerror(e)));
                    if let Some((r, w)) = pipe {
                        sys::close(r);
                        sys::close(w);
                    }
                    if let Some(r) = prev_read.take() {
                        sys::close(r);
                    }
                    break;
                }
                Ok(None) => {
                    // The unused end may have taken descriptor 0. Close it
                    // before installing input from the preceding stage.
                    if let Some((r, _)) = pipe {
                        sys::close(r);
                    }
                    if let Some(r) = prev_read {
                        self.compound_stdin = true;
                        let _ = sys::dup2(r, 0);
                        if r != 0 {
                            sys::close(r);
                        }
                    }
                    if let Some((_, w)) = pipe {
                        let _ = sys::dup2(w, 1);
                        if w != 1 {
                            sys::close(w);
                        }
                    }
                    if !run {
                        // Skipped by the `DEBUG` trap (`extdebug`).
                        self.exit_child(0)
                    }
                    if !fg {
                        self.forget_inherited_jobs();
                    }
                    self.debug_done = simple;
                    // An asynchronous pipeline counts at once, as in bash.
                    self.defer_subshell_level(simple && fg);
                    let status = self.run_command_last(cmd);
                    self.exit_child(status)
                }
                Ok(Some(pid)) => {
                    procs.push(Proc {
                        pid,
                        state: ProcState::Running,
                        text: crate::print::command(cmd),
                    });
                    if let Some(r) = prev_read.take() {
                        sys::close(r);
                    }
                    if let Some((r, w)) = pipe {
                        sys::close(w);
                        prev_read = Some(r);
                    }
                }
            }
        }
        if procs.is_empty() {
            if let Some(r) = prev_read {
                sys::close(r);
            }
            return None;
        }
        match out {
            Some(o) => *o = prev_read,
            None => {
                if let Some(r) = prev_read {
                    sys::close(r);
                }
            }
        }
        Some(Job::new(pgid, procs, !fg, self.opts.pipefail))
    }

    /// Sets `$BASH_COMMAND` and runs the `DEBUG` trap for a simple command
    /// the shell is about to fork for (in a pipeline, in the background),
    /// as bash does it before the fork. Returns whether it runs.
    fn debug_before_fork(&mut self, cmd: &Command) -> Result<bool, Flow> {
        let Command::Simple(s) = cmd else {
            return Ok(true);
        };
        if s.line > 0 {
            self.specials.lineno = s.line;
        }
        self.before_command(|b| crate::print::simple_into(b, s))
    }

    /// Forks a foreground job of one process running `cmd`'s text; the
    /// child gets `None`, the parent the job's status once it ends or
    /// stops.
    fn fork_foreground(&mut self, text: impl FnOnce() -> String) -> sys::Result<Option<i32>> {
        let mut pgid = 0;
        match self.fork_job(&mut pgid, true)? {
            None => Ok(None),
            Some(pid) => {
                let job = crate::jobs::Job::new(
                    pgid,
                    vec![crate::jobs::Proc {
                        pid,
                        state: crate::jobs::ProcState::Running,
                        text: text(),
                    }],
                    false,
                    false,
                );
                Ok(Some(self.wait_foreground(job)))
            }
        }
    }

    /// Runs a command in a subshell that ends right after: an external
    /// command replaces the process instead of forking again.
    pub fn run_command_last(&mut self, cmd: &Command) -> i32 {
        let r = match cmd {
            Command::Simple(s) => self.run_simple(s, true),
            // A subshell is this process already: no second fork, so that
            // it stops and gets signals as one process of the job.
            Command::Compound(c, redirs) if matches!(**c, Compound::Subshell(_)) => {
                let Compound::Subshell(p) = &**c else {
                    unreachable!()
                };
                self.set_bash_command(&crate::print::command(cmd));
                self.forget_inherited_jobs();
                self.compound_stdin |= crate::redir::redirects_stdin(redirs);
                match self.apply_redirects(redirs, false) {
                    Ok(_) => self.run_program_ending(p, true),
                    Err(f) => flow_status(f),
                }
            }
            _ => self.run_command(cmd),
        };
        match r {
            Ok(s) => s,
            Err(Flow::Exit(n) | Flow::Return(n) | Flow::Error(n)) => n,
            Err(Flow::Discard(_)) => 1,
            Err(_) => self.status,
        }
    }

    // ---- commands ------------------------------------------------------------

    /// Runs one command.
    pub fn run_command(&mut self, cmd: &Command) -> Exec {
        match cmd {
            Command::Simple(s) => self.run_simple(s, false).or_else(flow_status),
            Command::FuncDef(name, body, line, opening, end) => {
                if name.iter().any(|b| br#"$\"'`<>"#.contains(b)) {
                    self.set_lineno(*end);
                    self.error(format!("`{}': not a valid identifier", lossy(name)));
                    return Ok(1);
                }
                if self.opts.posix && builtins::special(name).is_some() {
                    self.set_lineno(self.compound_line.max(*end));
                    self.error(format!("`{}': is a special builtin", lossy(name)));
                    if !self.specials.interactive_shell {
                        return Err(Flow::Exit(2));
                    }
                    return Ok(2);
                }
                if self
                    .specials
                    .func_attrs
                    .get(name)
                    .is_some_and(|a| a.readonly)
                {
                    self.set_lineno(*end);
                    self.error(format!("{}: readonly function", lossy(name)));
                    return Ok(1);
                }
                self.funcs.insert(name.clone(), body.clone());
                let src = self.specials.source.clone();
                self.specials.func_source.insert(name.clone(), src);
                self.func_lines.insert(name.clone(), (*line, *opening));
                Ok(0)
            }
            // A subshell forks first: its redirections are its own, and
            // the job's text shows them.
            Command::Compound(c, redirs) if matches!(**c, Compound::Subshell(_)) => {
                let Compound::Subshell(p) = &**c else {
                    unreachable!()
                };
                // The text with its redirections: what an `ERR` trap of
                // the parent shows when the subshell fails.
                let text = crate::print::command(cmd);
                self.set_bash_command(&text);
                // Reports of the job are at the line it starts on.
                self.set_lineno(program_line(p));
                self.run_subshell(p, text, redirs)
            }
            Command::Compound(c, redirs) => {
                if !redirs.is_empty() {
                    self.set_lineno(if self.compound_line == 0 {
                        command_line(cmd)
                    } else {
                        self.compound_line
                    });
                }
                let saved = match self.apply_redirects(redirs, true) {
                    Ok(s) => s,
                    Err(f) => {
                        // No command in it ran: the failure is the
                        // compound's own, for `ERR` and `set -e` (bash).
                        let st = flow_status(f)?;
                        if st != 0 && self.no_errexit == 0 {
                            self.status = st;
                            self.run_err_trap()?;
                            self.status = st;
                            if self.opts.errexit {
                                return Err(Flow::Exit(st));
                            }
                        }
                        return Ok(st);
                    }
                };
                let prior = self.compound_stdin;
                self.compound_stdin |= crate::redir::redirects_stdin(redirs);
                let r = self.run_compound(c);
                self.compound_stdin = prior;
                self.restore_redirects(saved);
                r.or_else(flow_status)
            }
        }
    }

    fn run_compound(&mut self, c: &Compound) -> Exec {
        // Invalid loop names are a runtime diagnostic, including in
        // functions whose bodies have already been parsed.
        if let Compound::For { var, line, .. } | Compound::Select { var, line, .. } = c
            && !crate::parser::is_name(var)
        {
            self.set_lineno(
                if matches!(c, Compound::Select { .. }) && self.compound_line != 0 {
                    self.compound_line
                } else {
                    *line
                },
            );
            self.error(format!("`{}': not a valid identifier", lossy(var)));
            return if self.opts.posix && !self.specials.interactive_shell {
                Err(Flow::Exit(2))
            } else {
                Ok(1)
            };
        }
        match c {
            Compound::Brace(p) => self.run_program(p),
            Compound::Subshell(p) => {
                let text = crate::print::compound(c);
                self.set_bash_command(&text);
                self.run_subshell(p, text, &[])
            }
            Compound::If {
                branches,
                otherwise,
            } => {
                for (cond, body) in branches {
                    self.no_errexit += 1;
                    let r = self.run_program(cond);
                    self.no_errexit -= 1;
                    if r? == 0 {
                        return self.run_program(body);
                    }
                }
                match otherwise {
                    Some(body) => self.run_program(body),
                    None => Ok(0),
                }
            }
            Compound::Loop { until, cond, body } => {
                let mut status = 0;
                self.loop_depth += 1;
                let r = loop {
                    self.no_errexit += 1;
                    let c = self.run_program(cond);
                    self.no_errexit -= 1;
                    let c = match c {
                        Ok(c) => c,
                        Err(f) => break Err(f),
                    };
                    if (c == 0) == *until {
                        break Ok(status);
                    }
                    if let Some(r) = self.loop_body(body, &mut status) {
                        break r;
                    }
                };
                self.loop_depth -= 1;
                r
            }
            Compound::For {
                var,
                words,
                body,
                line,
            } => {
                self.set_lineno(*line);
                let items = match words {
                    Some(ws) => self.expand_words(ws)?,
                    None => self.positional.clone(),
                };
                let mut status = 0;
                self.loop_depth += 1;
                let mut r = None;
                let head = if self.opts.xtrace {
                    loop_head(b"for", var, words.as_deref())
                } else {
                    Vec::new()
                };
                for item in items {
                    self.set_lineno(*line);
                    match self.before_command(|b| {
                        b.push_str(&crate::print::for_head("for", var, words.as_deref()))
                    }) {
                        Ok(true) => {}
                        // Skipped by the `DEBUG` trap (`extdebug`).
                        Ok(false) => continue,
                        Err(f) => {
                            r = Some(Err(f));
                            break;
                        }
                    }
                    self.trace_text(&head);
                    if let Err(f) = self.assign_loop_variable(var, item) {
                        // A read-only variable: POSIX mode ends the shell.
                        r = Some(Err(match f {
                            Flow::Error(_) if self.opts.posix => self.fatal(),
                            f => f,
                        }));
                        break;
                    }
                    if let Some(result) = self.loop_body(body, &mut status) {
                        r = Some(result);
                        break;
                    }
                }
                self.loop_depth -= 1;
                r.unwrap_or(Ok(status))
            }
            Compound::Case { word, arms, line } => {
                self.set_lineno(*line);
                if !self.before_command(|b| b.push_str(&crate::print::case_head(word)))? {
                    return Ok(0);
                }
                if self.opts.xtrace {
                    let head = format!("case {} in", crate::print::word(word));
                    self.trace_text(head.as_bytes());
                }
                let subject = self.expand_string(word)?;
                let mut i = 0;
                let mut status = 0;
                while i < arms.len() {
                    let mut hit = false;
                    for p in &arms[i].patterns {
                        let pat = self.expand_pattern(p)?;
                        if crate::glob::matches_with(&pat, &subject, self.shopt.match_opts()) {
                            hit = true;
                            break;
                        }
                    }
                    if !hit {
                        i += 1;
                        continue;
                    }
                    loop {
                        status = if arms[i].body.is_empty() {
                            0
                        } else {
                            self.run_program(&arms[i].body)?
                        };
                        match arms[i].end {
                            CaseEnd::FallThrough if i + 1 < arms.len() => i += 1,
                            _ => break,
                        }
                    }
                    if arms[i].end == CaseEnd::Continue {
                        i += 1;
                        continue;
                    }
                    break;
                }
                Ok(status)
            }
            Compound::Cond(toks, line) => {
                self.set_lineno(*line);
                if !self.before_command(|b| b.push_str(&crate::print::compound(c)))? {
                    return Ok(0);
                }
                crate::test::cond(self, toks)
            }
            Compound::Arith(expr, line) => {
                self.set_lineno(*line);
                if !self.before_command(|b| b.push_str(&crate::print::compound(c)))? {
                    return Ok(0);
                }
                let text = self.expand_string(expr)?;
                if self.opts.xtrace {
                    let mut t = b"(( ".to_vec();
                    t.extend_from_slice(&text);
                    t.extend_from_slice(b" ))");
                    self.trace_text(&t);
                }
                match self.arith_context(&text, "((: ") {
                    Ok(v) => Ok((v == 0) as i32),
                    Err(e) => match self.arith_error("((: ", &e) {
                        Some(f) => Err(f),
                        None => Ok(1),
                    },
                }
            }
            Compound::ArithFor {
                init,
                cond,
                step,
                body,
                line,
            } => self.run_arith_for(*line, [init, cond, step], body),
            Compound::Select {
                var,
                words,
                body,
                line,
            } => {
                self.set_lineno(*line);
                let items = match words {
                    Some(ws) => self.expand_words(ws)?,
                    None => self.positional.clone(),
                };
                if self.opts.xtrace {
                    self.trace_text(&loop_head(b"select", var, words.as_deref()));
                }
                let head = crate::print::for_head("select", var, words.as_deref());
                self.run_select(var, &items, body, (&head, *line))
            }
            Compound::Time { posix, pipeline } => {
                crate::builtins_misc::time_pipeline(self, *posix, pipeline.as_deref())
            }
            Compound::Coproc { name, body } => {
                if self.compound_line != 0 {
                    self.set_lineno(self.compound_line);
                }
                crate::builtins_misc::coproc(self, name, body)
            }
        }
    }

    /// Runs `( p )` in a forked child, which applies `redirs`; `text` is
    /// the job's command.
    fn run_subshell(&mut self, p: &Program, text: String, redirs: &[Redirect]) -> Exec {
        match self.fork_foreground(|| text) {
            Err(e) => {
                self.error(format!("fork: {}", sys::strerror(e)));
                Ok(1)
            }
            Ok(Some(status)) => Ok(status),
            Ok(None) => {
                self.forget_inherited_jobs();
                self.compound_stdin |= crate::redir::redirects_stdin(redirs);
                if let Err(f) = self.apply_redirects(redirs, false) {
                    let status = match f {
                        Flow::Error(n) | Flow::Exit(n) => n,
                        _ => 1,
                    };
                    self.exit_child(status)
                }
                let status = match self.run_program_ending(p, true) {
                    Ok(s) => s,
                    Err(Flow::Exit(n) | Flow::Return(n) | Flow::Error(n)) => n,
                    Err(Flow::Discard(_)) => 1,
                    Err(_) => self.status,
                };
                self.exit_child(status)
            }
        }
    }

    /// Runs `prog` in a process that ends after it: its last command, a
    /// simple one, replaces the process when nothing is left to run after
    /// it (no trap set), as bash's fork optimization does. `redirs_ok`: the
    /// command may have redirections (in a subshell; not for `-c`).
    pub(crate) fn run_program_ending(&mut self, prog: &Program, redirs_ok: bool) -> Exec {
        let Some((last, rest)) = prog.split_last() else {
            return self.run_program(prog);
        };
        let lone = !last.background
            && last.and_or.rest.is_empty()
            && !last.and_or.first.negate
            && last.and_or.first.commands.len() == 1;
        // A simple command, or in a subshell a subshell (which then needs
        // no fork).
        let simple = match &last.and_or.first.commands[..] {
            [cmd @ Command::Simple(s)] if lone && (redirs_ok || s.redirects.is_empty()) => cmd,
            [cmd @ Command::Compound(c, r)]
                if lone
                    && self.is_child
                    && matches!(**c, Compound::Subshell(_))
                    && (redirs_ok || r.is_empty()) =>
            {
                cmd
            }
            _ => return self.run_program(prog),
        };
        if !rest.is_empty() {
            self.run_program(&rest.to_vec())?;
        }
        let traps_set = self.traps.running > 0
            || self.traps.err.is_some()
            || self.traps.sig.iter().any(Option::is_some);
        if traps_set || self.opts.noexec {
            return self.run_program(&vec![last.clone()]);
        }
        self.run_pending_traps()?;
        if matches!(simple, Command::Compound(..)) {
            // A subshell all the same, without the fork.
            self.subshell_level += 1;
        }
        let status = self.run_command_last(simple);
        self.status = status;
        // A builtin may have signalled the shell (`kill -INT $$`).
        self.run_pending_traps()?;
        Ok(status)
    }

    /// Runs a pipeline: for `time`.
    pub fn run_pipeline_pub(&mut self, pl: &Pipeline) -> Exec {
        self.run_pipeline(pl)
    }

    /// Evaluates an arithmetic word of `for ((...))`; an empty one is 1.
    fn arith_word(&mut self, w: &Word) -> Result<i64, Flow> {
        // Each expression is a command for the `DEBUG` trap; a skipped
        // one is 0.
        if !self.before_command(|b| crate::print::arith_part_into(b, w))? {
            return Ok(0);
        }
        let text = self.expand_string(w)?;
        if text.trim_ascii().is_empty() {
            self.trace_text(b"(( 1 ))");
            return Ok(1);
        }
        if self.opts.xtrace {
            let mut t = b"(( ".to_vec();
            t.extend_from_slice(text.trim_ascii_start());
            t.extend_from_slice(b" ))");
            self.trace_text(&t);
        }
        self.arith_context(&text, "((: ")
            .map_err(|e| self.arith_error("((: ", &e).unwrap_or(Flow::Error(1)))
    }

    /// Runs one pass of a loop body. Return `None` to go on, or
    /// `Some(r)` to leave the loop with `r`.
    fn loop_body(&mut self, body: &Program, status: &mut i32) -> Option<Exec> {
        match self.run_program(body) {
            Ok(s) => {
                *status = s;
                None
            }
            Err(Flow::Break(0)) => Some(if self.loop_depth > 1 {
                Err(Flow::Break(0))
            } else {
                Ok(1)
            }),
            Err(Flow::Break(n)) => Some(if n > 1 {
                Err(Flow::Break(n - 1))
            } else {
                Ok(0)
            }),
            Err(Flow::Continue(n)) if n > 1 => Some(Err(Flow::Continue(n - 1))),
            Err(Flow::Continue(_)) => {
                *status = 0;
                None
            }
            Err(f) => Some(Err(f)),
        }
    }

    fn run_arith_for(
        &mut self,
        line: usize,
        [init, cond, step]: [&Word; 3],
        body: &Program,
    ) -> Exec {
        self.set_lineno(line);
        if let Err(f) = self.arith_word(init) {
            return flow_status(f);
        }
        let mut status = 0;
        self.loop_depth += 1;
        let r = loop {
            self.set_lineno(line);
            match self.arith_word(cond) {
                Ok(0) => break Ok(status),
                Ok(_) => {}
                Err(f) => break flow_status(f),
            }
            if let Some(r) = self.loop_body(body, &mut status) {
                break r;
            }
            self.set_lineno(line);
            if let Err(f) = self.arith_word(step) {
                break flow_status(f);
            }
        };
        self.loop_depth -= 1;
        r
    }

    fn run_select(
        &mut self,
        var: &[u8],
        items: &[Vec<u8>],
        body: &Program,
        (head, line): (&str, usize),
    ) -> Exec {
        if items.is_empty() {
            return Ok(0);
        }
        let mut status = 0;
        let mut show_menu = true;
        self.loop_depth += 1;
        let r = loop {
            self.set_lineno(line);
            match self.before_command(|b| b.push_str(head)) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(f) => break Err(f),
            }
            if show_menu {
                let cols = self
                    .vars
                    .get(b"COLUMNS")
                    .and_then(|c| std::str::from_utf8(c).ok()?.parse::<usize>().ok())
                    .unwrap_or(80);
                let menu = crate::builtins_misc::select_menu(items, cols);
                let _ = sys::write_all(2, &menu);
                show_menu = false;
            }
            let ps3 = self.vars.get(b"PS3").unwrap_or(b"#? ").to_vec();
            let _ = sys::write_all(2, &ps3);
            let st = match builtins::read(self, &[b"read".to_vec()]) {
                Ok(s) => s,
                Err(f) => break Err(f),
            };
            if st != 0 {
                let _ = sys::write_all(1, b"\n");
                break Ok(1);
            }
            let reply = self.vars.get(b"REPLY").unwrap_or_default().to_vec();
            if reply.is_empty() {
                show_menu = true;
                continue;
            }
            let choice = std::str::from_utf8(&reply)
                .ok()
                .and_then(|r| r.trim_ascii().parse::<usize>().ok())
                .filter(|n| (1..=items.len()).contains(n))
                .map_or_else(Vec::new, |n| items[n - 1].clone());
            if let Err(f) = self.set_var(var, choice) {
                break Err(match f {
                    Flow::Error(_) if self.opts.posix => self.fatal(),
                    f => f,
                });
            }
            if let Some(r) = self.loop_body(body, &mut status) {
                break r;
            }
        };
        self.loop_depth -= 1;
        r
    }

    /// Sets `$LINENO` to the line of the command about to run (0:
    /// unknown).
    fn set_lineno(&mut self, line: usize) {
        if line > 0 {
            self.specials.lineno = line;
        }
        if self.reports_armed {
            self.reports_armed = false;
            self.show_killed_reports();
        }
    }

    /// Runs a simple command. `last`: in a subshell that ends after it,
    /// so an external command may replace the process.
    fn run_simple(&mut self, cmd: &SimpleCommand, last: bool) -> Exec {
        self.set_lineno(cmd.line);
        // In a child of a pipeline, the shell ran the `DEBUG` trap already.
        if !std::mem::take(&mut self.debug_done)
            && !self.before_command(|b| crate::print::simple_into(b, cmd))?
        {
            // Skipped by the `DEBUG` trap (`extdebug`).
            return Ok(0);
        }
        let keyed;
        let cmd = match self.opts.keyword.then(|| keyword_assigns(cmd)).flatten() {
            Some(c) => {
                keyed = c;
                &keyed
            }
            None => cmd,
        };
        let substs = self.substs_run;
        let mut subscripts = Vec::new();
        let track = self.shopt.assoc_expand_once.then_some(&mut subscripts);
        let argv = match self.expand_command_words(&cmd.words, track) {
            Ok(a) => a,
            Err(f) => return flow_status(f),
        };
        // A simple command forked in a pipeline or the background is a
        // subshell once its words are expanded (for a function or builtin).
        self.subshell_counted = std::mem::take(&mut self.subshell_pending);
        if self.subshell_counted {
            self.subshell_level += 1;
        }
        if argv.is_empty() {
            let r = self.run_assignments_only(cmd, substs);
            // No words: `$_` is empty, as in bash.
            let _ = self.vars.set(b"_", Vec::new());
            return r;
        }
        // `$_`: the last argument of the previous command.
        let underscore = argv.last().cloned();
        // Commands in `eval` and `.` determine their own builtin status.
        let outer_special = std::mem::take(&mut self.posix_special);
        let outer_subscripts =
            std::mem::replace(&mut self.specials.expanded_subscripts, subscripts);
        let redirect_command = cmd.redirects.iter().any(|r| r.var.is_some()).then(|| {
            let target = builtins::command_target(&argv).map_or(&argv[0], |(args, _)| &args[0]);
            lossy(target).into_owned()
        });
        let outer_command = std::mem::replace(&mut self.redirect_command, redirect_command);
        let r = self.run_argv(cmd, argv, last);
        self.redirect_command = outer_command;
        self.specials.expanded_subscripts = outer_subscripts;
        self.posix_special = outer_special;
        if let Some(u) = underscore {
            let _ = self.vars.set(b"_", u);
        }
        r
    }

    /// A command named by a job specification is shorthand for `fg` or `bg`.
    fn run_job_spec(&mut self, mut argv: Vec<Vec<u8>>, background: bool) -> Exec {
        if self.opts.xtrace {
            self.trace(&[], &argv);
        }
        if background {
            argv.insert(0, b"bg".to_vec());
            crate::builtins_jobs::bg(self, &argv)
        } else {
            argv.insert(0, b"fg".to_vec());
            crate::builtins_jobs::fg(self, &argv)
        }
    }

    fn run_argv(&mut self, cmd: &SimpleCommand, argv: Vec<Vec<u8>>, last: bool) -> Exec {
        if !last && argv[0].starts_with(b"%") {
            return self.run_job_spec(argv, false);
        }
        let mut assigns = Vec::with_capacity(cmd.assigns.len());
        // Each assignment is seen by the ones after it (`K=x A=${K#y} cmd`,
        // as bash), until they are all made for the command.
        let mut visible = TempAssignments::default();
        for a in &cmd.assigns {
            if let Some(index) = &a.index {
                self.error(format!(
                    "`{}[{}]': not a valid identifier",
                    lossy(&a.name),
                    crate::print::word(index)
                ));
                continue;
            }
            // Only `NAME=value` and `NAME+=value` are temporary.
            let r = if let (AssignValue::Scalar(w), None) = (&a.value, &a.index) {
                self.expand_assignment(w).and_then(|mut v| {
                    if a.append {
                        // `-i x; x+=5 cmd` adds.
                        let cur = self.var_scalar(&a.name).unwrap_or_default();
                        v = self.convert_value(&a.name, v, Some(cur))?;
                    }
                    // A temporary assignment through a nameref shadows
                    // and exports its target. An element reference has
                    // no environment name of its own, so shadow the
                    // reference itself with a temporary string.
                    let target = self.vars.resolve(&a.name);
                    let readonly = self.vars.var(target).is_some_and(|v| v.readonly);
                    let key = if readonly || !crate::parser::is_name(target) {
                        a.name.clone()
                    } else {
                        target.to_vec()
                    };
                    // Set as a plain value: no side effects of special
                    // variables (POSIXLY_CORRECT) for an external command.
                    if !readonly && !self.vars.var(&key).is_some_and(|v| v.dynamic) {
                        visible
                            .vars
                            .push((key.clone(), self.vars.var(&key).cloned()));
                        if key == b"PATH" {
                            // Later assignments may themselves run commands.
                            self.resolver.clear();
                        }
                        if self.vars.var(&key).is_some_and(|v| v.nameref) {
                            *self.vars.entry(&key) = Default::default();
                        }
                        let _ = self.vars.set(&key, v.clone());
                    }
                    assigns.push((key, v));
                    Ok(())
                })
            } else {
                self.run_assignment(a).map(drop)
            };
            if let Err(f) = r {
                self.pop_temp_assigns(visible);
                return flow_status(f);
            }
        }
        self.pop_temp_assigns(visible);
        if self.opts.xtrace {
            self.trace(&assigns, &argv);
        }
        let name = argv[0].as_slice();
        let special = builtins::special_enabled(self, name).is_some();
        let assigns = self.drop_readonly_assigns(assigns, special)?;

        // POSIXLY_CORRECT on a special builtin takes effect early
        // enough to make its prefix assignments persistent.
        let posix_special =
            special && (self.opts.posix || assigns.iter().any(|(k, _)| k == b"POSIXLY_CORRECT"));
        if !posix_special && let Some(body) = self.funcs.get(name).cloned() {
            return self.with_redirects(&cmd.redirects, |sh| {
                let saved = sh.push_temp_assigns(&assigns);
                let outer = std::mem::replace(&mut sh.saved_function_env, saved);
                let result = sh.call_function(&body, &argv);
                let restore = std::mem::replace(&mut sh.saved_function_env, outer);
                sh.pop_temp_assigns(restore);
                result
            });
        }
        if name == b"exec" && special {
            return self.run_exec(&cmd.redirects, &assigns, &argv[1..], None);
        }
        if let Some(b) = builtins::special_enabled(self, name) {
            // Assignments before a special builtin stay, in POSIX mode.
            if !posix_special {
                // Outside POSIX mode, bash keeps them only for the
                // builtin, as for any other.
                // As bash, the redirections are expanded before the
                // assignments are in place (`a=2 eval cmd >&$a`).
                let unexport = argv[1..]
                    .iter()
                    .any(|a| a.starts_with(b"-") && a.contains(&b'n'));
                return self.with_redirects(&cmd.redirects, |sh| {
                    let mut saved = sh.push_temp_assigns(&assigns);
                    let r = b(sh, &argv);
                    if matches!(name, b"export" | b"readonly") && !unexport {
                        // Those it exports or makes read-only stay.
                        saved.vars.retain(|(k, _)| {
                            !argv[1..]
                                .iter()
                                .any(|a| a.split(|&c| c == b'=').next() == Some(k.as_slice()))
                        });
                    }
                    sh.pop_temp_assigns(saved);
                    r
                });
            }
            for (k, v) in &assigns {
                self.set_var(k, v.clone())?;
                self.vars.export(k, true);
                // In POSIX mode a special builtin's prefix can supersede
                // the temporary binding used to enter this function.
                if !matches!(name, b"eval" | b".") && !self.vars.is_local(k) {
                    self.saved_function_env.vars.retain(|(name, _)| name != k);
                }
            }
            if !self.specials.interactive_shell {
                return self.run_special_posix(b, cmd, &argv);
            }
            return self.with_redirects(&cmd.redirects, |sh| b(sh, &argv));
        }
        if let Some(b) = builtins::regular_enabled(self, name) {
            if name == b"command"
                && let Some((args, standard)) = builtins::command_target(&argv)
                && args[0] == b"exec"
                && !(standard && self.opts.restricted)
                && builtins::special_enabled(self, b"exec").is_some()
            {
                return self.run_exec(&cmd.redirects, &assigns, &args[1..], Some(standard));
            }
            // A direct source or builtin eval also treats errors while
            // loading the input as fatal. A command prefix suppresses it.
            if self.opts.posix
                && !self.specials.interactive_shell
                && (name == b"source"
                    || (name == b"builtin"
                        && matches!(
                            argv.get(1).map(Vec::as_slice),
                            Some(b"source" | b"." | b"eval")
                        )))
            {
                self.posix_special = true;
            }
            if !assigns.is_empty() && matches!(name, b"declare" | b"typeset" | b"local") {
                return self.with_redirects(&cmd.redirects, |sh| {
                    let mut saved = sh.push_temp_assigns(&assigns);
                    let result = crate::builtins_vars::declare_prefixed(sh, &argv, &mut saved);
                    sh.pop_temp_assigns(saved);
                    result
                });
            }
            return self.with_command_env(cmd, &assigns, |sh| b(sh, &argv));
        }
        let path = if name.contains(&b'/') {
            if self.opts.restricted {
                let msg = format!(
                    "{}: restricted: cannot specify `/' in command names",
                    lossy(name)
                );
                self.error(msg);
                return Ok(1);
            }
            Some(name.to_vec())
        } else {
            self.resolve_for_exec(name, &assigns)
        };
        let Some(path) = path else {
            if let Some(applet) = applets::find(name) {
                return self.with_command_env(cmd, &assigns, |sh| {
                    Ok(applets::run_with_system(
                        applet,
                        &argv,
                        sh.command_env(&[]),
                        &sh.resolver.system,
                    ))
                });
            }
            if let Some(handler) = self.funcs.get(&b"command_not_found_handle"[..]).cloned() {
                return self.run_not_found_handler(cmd, &handler, &assigns, &argv, last);
            }
            let msg = format!("{}: command not found", lossy(name));
            return self.with_redirects(&cmd.redirects, |sh| {
                sh.error(msg);
                Ok(127)
            });
        };
        let env = self.environ_with(&assigns);
        if last {
            if std::mem::take(&mut self.subshell_counted) {
                self.subshell_level -= 1;
            }
            if let Err(f) = self.apply_redirects(&cmd.redirects, false) {
                return flow_status(f);
            }
            self.reset_signals_for_exec();
            self.exec_external(&path, &argv, &env, &path)
        } else {
            let text = || crate::print::command(&Command::Simple(cmd.clone()));
            match self.fork_foreground(text) {
                Err(e) => {
                    self.error(format!("fork: {}", sys::strerror(e)));
                    Ok(1)
                }
                Ok(Some(status)) => Ok(status),
                Ok(None) => {
                    // No subshell for a command run from the file system.
                    self.subshell_level -= 1;
                    if self.apply_redirects(&cmd.redirects, false).is_err() {
                        sys::exit(1);
                    }
                    self.reset_signals_for_exec();
                    let status = self.exec_external(&path, &argv, &env, &path).unwrap_or(1);
                    sys::exit(status)
                }
            }
        }
    }

    fn resolve_for_exec(&mut self, name: &[u8], assigns: &[NameValue]) -> Option<Vec<u8>> {
        let temporary = assigns.iter().rev().find(|(k, _)| k == b"PATH");
        // Startup already supplies a default. After an explicit unset,
        // try the bare name in the current directory as bash does.
        let path = temporary
            .map(|(_, v)| v.as_slice())
            .or_else(|| self.vars.get(b"PATH"))
            .unwrap_or_default();
        // Bash normally tries the cached path even after the file
        // disappears. POSIX mode and checkhash request a fresh search.
        self.resolver.lookup(
            name,
            path,
            temporary.is_none() && self.opts.hashall,
            true,
            self.opts.posix || self.shopt.checkhash,
        )
    }

    /// Finds command `name` (which has no `/`) in `$PATH`: remembered
    /// unless `set +h`.
    pub fn find_command(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        let p = self.vars.get(b"PATH").unwrap_or_default().to_vec();
        if self.opts.hashall {
            self.resolver.find(name, &p)
        } else {
            self.resolver.search(name, &p)
        }
    }

    /// Runs a special builtin in a non-interactive POSIX-mode shell,
    /// where a redirection or usage error ends the shell, as in bash.
    fn run_special_posix(
        &mut self,
        b: builtins::Builtin,
        cmd: &SimpleCommand,
        argv: &[Vec<u8>],
    ) -> Exec {
        let saved = match self.apply_redirects(&cmd.redirects, true) {
            Ok(s) => s,
            Err(Flow::Error(n)) => return Err(Flow::Exit(n)),
            Err(f) => return Err(f),
        };
        self.posix_special = true;
        let r = b(self, argv);
        self.posix_special = false;
        self.restore_redirects(saved);
        match r {
            // A usage error (not the status of what `eval` or `.` ran).
            Ok(2) if !matches!(argv[0].as_slice(), b"eval" | b"." | b"source") => {
                Err(Flow::Exit(2))
            }
            Err(Flow::Error(n)) => Err(Flow::Exit(n)),
            r => r,
        }
    }

    /// Reports the assignments before a command that are to read-only
    /// variables, and leaves them out: the command runs all the same, as
    /// in bash. In POSIX mode, the command line is abandoned instead (the
    /// shell ends before a special builtin).
    fn drop_readonly_assigns(
        &self,
        mut assigns: Vec<NameValue>,
        special: bool,
    ) -> Result<Vec<NameValue>, Flow> {
        let mut err = false;
        let mut kept = Vec::with_capacity(assigns.len());
        for (k, v) in assigns.drain(..) {
            let ro = self
                .vars
                .var(self.vars.resolve(&k))
                .is_some_and(|v| v.readonly);
            if !ro {
                kept.push((k, v));
                continue;
            }
            err = true;
            if let Some(f) = self.report_error(format!("{}: readonly variable", lossy(&k))) {
                return Err(f);
            }
        }
        if err && self.opts.posix {
            return Err(if special {
                self.fatal()
            } else {
                self.discard(false)
            });
        }
        Ok(kept)
    }

    /// `PS4` expanded, its first character repeated for each level of
    /// `eval`, `.` or substitution, as `set -x` prints it.
    pub(crate) fn ps4(&mut self) -> Vec<u8> {
        if self.vars.get(b"PS4").is_none() {
            return Vec::new();
        }
        // Expanding PS4 is not traced itself.
        let xtrace = std::mem::replace(&mut self.opts.xtrace, false);
        let mut p = self.prompt(b"PS4");
        p.retain(|&c| c != 1 && c != 2);
        self.opts.xtrace = xtrace;
        if let Some(&c) = p.first() {
            for _ in 0..self.trace_level {
                p.insert(0, c);
            }
        }
        p
    }

    /// Select an open descriptor for tracing, closing the previous
    /// explicitly selected stream on replacement, reset or unset.
    pub(crate) fn set_xtrace_fd(&mut self, value: Option<&[u8]>) {
        let next = if let Some(raw) = value.filter(|s| !s.is_empty()) {
            let Some(fd) = std::str::from_utf8(raw)
                .ok()
                .and_then(|s| s.trim().parse::<i32>().ok())
                .filter(|&n| sys::is_open(n))
            else {
                self.error(format!(
                    "BASH_XTRACEFD: {}: invalid value for trace file descriptor",
                    lossy(raw)
                ));
                return;
            };
            if !sys::is_writable_fd(fd) {
                self.error(format!("BASH_XTRACEFD: {fd}: cannot open as FILE"));
                return;
            }
            Some(fd)
        } else {
            None
        };
        if next != self.xtrace_fd
            && let Some(old) = std::mem::replace(&mut self.xtrace_fd, next)
        {
            sys::close(old);
        }
    }

    /// Under `set -x`, writes `PS4` and `text` (a compound command's
    /// head: `for i in ...`, `(( ... ))`, `[[ ... ]]`).
    pub(crate) fn trace_text(&mut self, text: &[u8]) {
        if !self.opts.xtrace {
            return;
        }
        let mut line = self.ps4();
        line.extend_from_slice(text);
        line.push(b'\n');
        let _ = sys::write_all(self.xtrace_fd.unwrap_or(2), &line);
    }

    fn trace(&mut self, assigns: &[(Vec<u8>, Vec<u8>)], argv: &[Vec<u8>]) {
        // Each assignment on a line of its own, then the command.
        let ps4 = self.ps4();
        let mut line = Vec::new();
        // A declaration builtin's array assignments (`declare a=(1)`)
        // come first, as `a=('1')`, and the command then shows `a`.
        let mut argv = argv.to_vec();
        for a in argv.iter_mut().skip(1) {
            if self.specials.compound_args.contains(a) {
                line.extend_from_slice(&ps4);
                line.extend_from_slice(a);
                line.push(b'\n');
                let eq = a.iter().position(|&c| c == b'=').unwrap_or(a.len());
                let end = if eq > 0 && a[eq - 1] == b'+' {
                    eq - 1
                } else {
                    eq
                };
                a.truncate(end);
            }
        }
        for (k, v) in assigns {
            line.extend_from_slice(&ps4);
            line.extend_from_slice(k);
            line.push(b'=');
            if !v.is_empty() {
                line.extend_from_slice(&quote_for_trace(v));
            }
            line.push(b'\n');
        }
        line.extend_from_slice(&ps4);
        for (i, a) in argv.iter().enumerate() {
            if i > 0 {
                line.push(b' ');
            }
            line.extend_from_slice(&quote_for_trace(a));
        }
        line.push(b'\n');
        let _ = sys::write_all(self.xtrace_fd.unwrap_or(2), &line);
    }

    /// Runs a command with no words left after expansion (`substs`: the
    /// count of command substitutions before its words were expanded).
    fn run_assignments_only(&mut self, cmd: &SimpleCommand, substs: u64) -> Exec {
        // The status is that of the last command substitution, if any
        // (`$(false)` alone fails); `$?` still reads the previous status
        // until one runs.
        for a in &cmd.assigns {
            // `PS4` as it was before the assignment (`PS4=...` itself).
            let ps4 = if self.opts.xtrace {
                self.ps4()
            } else {
                Vec::new()
            };
            // The assignment itself goes to the old trace stream. Its
            // hook can close that descriptor before we have the output.
            let old_trace = if self.opts.xtrace && a.name == b"BASH_XTRACEFD" {
                sys::dup_above(self.xtrace_fd.unwrap_or(2), sys::SAVE_FD_BASE).ok()
            } else {
                None
            };
            let shown = self.run_assignment(a);
            if let Ok(text) = &shown
                && self.opts.xtrace
            {
                let mut line = ps4;
                line.extend_from_slice(text);
                line.push(b'\n');
                let _ = sys::write_all(old_trace.or(self.xtrace_fd).unwrap_or(2), &line);
            }
            if let Some(copy) = old_trace {
                sys::close(copy);
            }
            match shown {
                Ok(_) => {}
                // A failed assignment (read-only variable...) abandons
                // the command line.
                Err(Flow::Error(_)) => return Err(self.discard_posix_fatal()),
                Err(f) => return Err(f),
            }
        }
        let status = if self.substs_run == substs {
            0
        } else {
            self.status
        };
        let saved = match self.apply_redirects(&cmd.redirects, true) {
            Ok(s) => s,
            Err(f) => return flow_status(f),
        };
        self.restore_redirects(saved);
        Ok(status)
    }

    /// A `command` prefix suppresses special builtin semantics. Its
    /// `-p` flag selects the standard search path for this lookup only.
    pub(crate) fn run_exec(
        &mut self,
        redirects: &[Redirect],
        assigns: &[(Vec<u8>, Vec<u8>)],
        args: &[Vec<u8>],
        command_prefix: Option<bool>,
    ) -> Exec {
        // exec [-cl] [-a name] [command [arguments]]
        let mut clear_env = false;
        let mut login = false;
        let mut arg0: Option<Vec<u8>> = None;
        let mut i = 0;
        while let Some(a) = args.get(i) {
            if a == b"--" {
                i += 1;
                break;
            }
            if a.len() < 2 || a[0] != b'-' {
                break;
            }
            let mut k = 1;
            while k < a.len() {
                match a[k] {
                    b'c' => clear_env = true,
                    b'l' => login = true,
                    b'a' => {
                        if k + 1 < a.len() {
                            arg0 = Some(a[k + 1..].to_vec());
                        } else {
                            i += 1;
                            match args.get(i) {
                                Some(n) => arg0 = Some(n.clone()),
                                None => {
                                    self.error("exec: -a: option requires an argument");
                                    return Ok(2);
                                }
                            }
                        }
                        k = a.len();
                        continue;
                    }
                    c => {
                        self.error(format!("exec: -{}: invalid option", c as char));
                        let _ = sys::write_all(2, b"exec: usage: exec [-cl] [-a name] [command [argument ...]] [redirection ...]\n");
                        return Ok(2);
                    }
                }
                k += 1;
            }
            i += 1;
        }
        let args = &args[i..];
        if self.opts.restricted && !args.is_empty() {
            self.error("exec: restricted");
            return Ok(1);
        }
        // A failed exec may return to the script. Back up descriptors
        // for that case, and for partial failure in a list of redirects.
        let may_return = !self.is_child && (self.opts.interactive || self.shopt.execfail);
        let save = redirects.len() > 1 || (!args.is_empty() && may_return);
        let saved = match self.apply_redirects(redirects, save) {
            Ok(saved) => saved,
            Err(Flow::Error(n))
                if command_prefix.is_none()
                    && self.opts.posix
                    && !self.specials.interactive_shell =>
            {
                return Err(Flow::Exit(n));
            }
            Err(f) => return flow_status(f),
        };
        let Some(name) = args.first() else {
            self.keep_redirects(saved);
            // Assignments stay, in POSIX mode only.
            if command_prefix.is_none() && self.opts.posix {
                for (k, v) in assigns {
                    self.set_var(k, v.clone())?;
                }
            }
            return Ok(0);
        };
        let path = if name.contains(&b'/') {
            Some(name.clone())
        } else if command_prefix == Some(true) {
            self.resolver
                .lookup(name, builtins::STD_PATH, false, true, false)
        } else {
            self.resolve_for_exec(name, assigns)
        };
        let Some(path) = path else {
            if let Some(applet) = applets::find(name) {
                let env = if clear_env {
                    Vec::new()
                } else {
                    self.command_env(assigns)
                };
                self.keep_redirects(saved);
                return Err(Flow::Exit(applets::run_with_system(
                    applet,
                    args,
                    env,
                    &self.resolver.system,
                )));
            }
            if oscall::fs::metadata(name).is_ok_and(|m| m.is_dir()) {
                self.error(format!(
                    "exec: {}: cannot execute: Is a directory",
                    lossy(name)
                ));
                return self.exec_failed(126, saved);
            }
            self.error(format!("exec: {}: not found", lossy(name)));
            return self.exec_failed(127, saved);
        };
        let env = if clear_env {
            Vec::new()
        } else {
            self.environ_with(assigns)
        };
        let mut argv = args.to_vec();
        if let Some(a0) = arg0 {
            argv[0] = a0;
        }
        if login {
            argv[0].insert(0, b'-');
        }
        // Bash names the file by its full path here.
        let shown = if path.starts_with(b"/") {
            path.clone()
        } else {
            let mut full = sys::getcwd().unwrap_or_default();
            full.push(b'/');
            full.extend_from_slice(path.strip_prefix(b"./").unwrap_or(&path));
            full
        };
        self.reset_signals_for_exec();
        let status = self.exec_external(&path, &argv, &env, &shown)?;
        // reset_signals_for_exec also reset user-installed traps beyond
        // the job-control signals that sync_signals normally updates.
        for signal in 1..=sys::sig::NSIG {
            self.sync_signal(signal);
        }
        self.exec_failed(status, saved)
    }

    /// A command that is found nowhere, with a `command_not_found_handle`
    /// function: it runs in a subshell, with the command's words as
    /// arguments, its redirections and assignments, as in bash.
    fn run_not_found_handler(
        &mut self,
        cmd: &SimpleCommand,
        handler: &Command,
        assigns: &[NameValue],
        argv: &[Vec<u8>],
        last: bool,
    ) -> Exec {
        if !last {
            let text = || crate::print::command(&Command::Simple(cmd.clone()));
            match self.fork_foreground(text) {
                Err(e) => {
                    self.error(format!("fork: {}", sys::strerror(e)));
                    return Ok(1);
                }
                Ok(Some(status)) => return Ok(status),
                Ok(None) => {}
            }
        }
        let status = match self.apply_redirects(&cmd.redirects, false) {
            Ok(_) => {
                self.push_temp_assigns(assigns);
                let mut args = vec![b"command_not_found_handle".to_vec()];
                args.extend_from_slice(argv);
                match self.call_function(handler, &args) {
                    Ok(s) => s,
                    Err(Flow::Exit(n) | Flow::Return(n) | Flow::Error(n)) => n,
                    Err(Flow::Discard(_)) => 1,
                    Err(_) => self.status,
                }
            }
            Err(_) => 1,
        };
        if last {
            return Ok(status);
        }
        self.exit_child(status)
    }

    /// After `exec` could not run its command: a non-interactive shell
    /// exits, unless `shopt -s execfail`.
    fn exec_failed(&mut self, status: i32, saved: crate::redir::Saved) -> Exec {
        if !self.is_child && (self.opts.interactive || self.shopt.execfail) {
            self.restore_redirects(saved);
            return Ok(status);
        }
        self.keep_redirects(saved);
        Err(Flow::Exit(status))
    }

    /// Replaces the process with `path`. Returns only on failure, with the
    /// status to exit with, having reported it (naming the command
    /// `shown`) as bash does.
    fn exec_external(
        &mut self,
        path: &[u8],
        argv: &[Vec<u8>],
        env: &[Vec<u8>],
        shown: &[u8],
    ) -> Exec {
        let cargv: Vec<Vec<u8>> = argv
            .iter()
            .map(|a| {
                let mut v = a.clone();
                v.push(0);
                v
            })
            .collect();
        let e = sys::execve(path, &cargv, env);
        let code = e.raw_os_error();
        let os = std::ffi::OsStr::from_bytes_compat(path);
        let head = read_head(path);
        if code == oscall::raw::linux::errno::ENOEXEC {
            if is_binary(&head) {
                self.error(format!(
                    "{}: cannot execute binary file: {}",
                    lossy(shown),
                    sys::strerror(e)
                ));
                return Ok(126);
            }
            // A script without `#!`: run it with this shell, in this
            // (already forked) process, as bash does.
            return Ok(self.run_script_in_place(path, argv, env));
        }
        if std::fs::metadata(os).is_ok_and(|m| m.is_dir()) {
            self.error(format!("{}: Is a directory", lossy(shown)));
            return Ok(126);
        }
        if code == oscall::raw::linux::errno::ENOENT
            && let Some(interp) = head.strip_prefix(b"#!")
        {
            // The file is there: its interpreter is not.
            let interp = interp.trim_ascii_start();
            let end = interp
                .iter()
                .position(|&b| matches!(b, b' ' | b'\t' | b'\n'))
                .unwrap_or(interp.len());
            let mut msg = self.error_name().to_vec();
            msg.extend_from_slice(b": ");
            msg.extend_from_slice(shown);
            msg.extend_from_slice(b": ");
            // Control characters (a `\r` of a DOS file) made visible.
            for &c in &interp[..end] {
                if c < 0x20 || c == 0x7f {
                    msg.extend_from_slice(&[b'^', c ^ 0x40]);
                } else {
                    msg.push(c);
                }
            }
            msg.extend_from_slice(b": bad interpreter: ");
            msg.extend_from_slice(sys::strerror(e).as_bytes());
            msg.push(b'\n');
            let _ = sys::write_all(2, &msg);
            return Ok(126);
        }
        self.error(format!("{}: {}", lossy(shown), sys::strerror(e)));
        Ok(if code == oscall::raw::linux::errno::ENOENT {
            127
        } else {
            126
        })
    }

    fn run_script_in_place(&self, path: &[u8], argv: &[Vec<u8>], env: &[Vec<u8>]) -> i32 {
        let src = match std::fs::read(std::ffi::OsStr::from_bytes_compat(path)) {
            Ok(s) => s,
            Err(_) => {
                self.error(format!("{}: cannot read", lossy(path)));
                return 126;
            }
        };
        // Start over with precisely the environment prepared for execve.
        // In particular, aliases, unexported variables and shell options
        // from the caller must not survive a successful script launch.
        let entries = env.iter().filter_map(|entry| {
            let entry = entry.strip_suffix(b"\0").unwrap_or(entry);
            let eq = entry.iter().position(|&c| c == b'=')?;
            Some((entry[..eq].to_vec(), entry[eq + 1..].to_vec()))
        });
        let mut script = Self::from_env(path.to_vec(), self.keep_path, entries);
        script.positional = argv[1..].to_vec();
        script.specials.source = path.to_vec();
        // Ignored signal traps survive exec and are visible to `trap`.
        for (dst, src) in script.traps.sig.iter_mut().zip(&self.traps.sig).skip(1) {
            if src.as_ref().is_some_and(Vec::is_empty) {
                *dst = Some(Vec::new());
            }
        }
        script.sync_signals();
        script.import_functions();
        let status = match script.run_text(&src, TextKind::Script, 1) {
            Ok(s) | Err(Flow::Exit(s) | Flow::Return(s) | Flow::Error(s)) => s,
            Err(Flow::Discard(_)) => 1,
            Err(_) => script.status,
        };
        // A successful exec never returns to the caller, even with
        // execfail or an EXIT trap in the old shell.
        sys::exit(script.finish(status))
    }

    /// The environment of a command: exported variables plus `assigns`.
    pub fn environ_with(&self, assigns: &[(Vec<u8>, Vec<u8>)]) -> Vec<Vec<u8>> {
        let mut env = self.command_env(assigns);
        path::expand_env(&mut env, &self.resolver.system);
        env
    }

    // Keep the original search path until we cross an exec boundary.
    fn command_env(&self, assigns: &[NameValue]) -> Vec<Vec<u8>> {
        let mut env = self.vars.environ();
        self.function_environ(&mut env);
        for (k, v) in assigns {
            env.retain(|e| !(e.starts_with(k) && e.get(k.len()) == Some(&b'=')));
            let mut e = k.clone();
            e.push(b'=');
            e.extend_from_slice(v);
            e.push(0);
            env.push(e);
        }
        env
    }

    /// A function prefix belongs to the call itself. When the function
    /// declares that name, its local scope takes over restoration.
    fn adopt_function_prefix(&mut self, name: &[u8]) -> bool {
        let Some(caller) = self.saved_function_env.take_previous(name) else {
            return false;
        };
        self.saved_function_env.localized.push(name.to_vec());
        self.vars.localize_prefix(name, caller);
        true
    }

    pub(crate) fn make_local_binding(&mut self, name: &[u8], inherit: bool) {
        if !self.adopt_function_prefix(name) {
            self.vars.make_local_with(name, inherit);
        }
    }

    /// Resolve a prefix of the declaration itself, as in `x=1 local x`.
    /// `declare -g` bypasses it. A local inherits the prefix while its
    /// scope saves the actual caller value, even for nested prefixes.
    pub(crate) fn prepare_declaration_prefix(
        &mut self,
        saved: &mut TempAssignments,
        name: &[u8],
        global: bool,
        persist: bool,
    ) {
        if !global && self.func_depth == 0 && !persist {
            return;
        }
        let Some(previous) = saved.take_previous(name) else {
            return;
        };
        if global {
            self.restore_binding(name, previous);
        } else if self.func_depth > 0 && !self.adopt_function_prefix(name) {
            self.vars.localize_prefix(name, previous);
        }
    }

    pub(crate) fn unset_binding(&mut self, name: &[u8]) -> Result<(), crate::vars::ReadOnly> {
        // Unsetting the prefix exposes the caller's variable. Running
        // unset_scoped first would remove the caller's own local scope.
        if !self.vars.var(name).is_some_and(|v| v.readonly)
            && let Some(caller) = self.saved_function_env.take_previous(name)
        {
            self.restore_binding(name, caller);
            return Ok(());
        }
        self.vars.unset_scoped(name, self.shopt.localvar_unset)?;
        if let Some(index) = self
            .saved_function_env
            .localized
            .iter()
            .position(|key| key == name)
        {
            self.saved_function_env.localized.swap_remove(index);
            self.vars.export(name, true);
        }
        Ok(())
    }

    fn restore_binding(&mut self, name: &[u8], previous: Option<crate::vars::Var>) {
        match previous {
            Some(var) => *self.vars.entry(name) = var,
            None => self.vars.remove_transient(name),
        }
    }

    /// Sets assignments for the duration of one command, exported.
    /// Returns what to restore.
    fn push_temp_assigns(&mut self, assigns: &[(Vec<u8>, Vec<u8>)]) -> TempAssignments {
        let mut saved = TempAssignments {
            vars: Vec::with_capacity(assigns.len()),
            ..TempAssignments::default()
        };
        for (k, v) in assigns {
            if k == b"POSIXLY_CORRECT" && saved.posix_flags.is_none() {
                saved.posix_flags = Some((
                    self.shopt.expand_aliases,
                    self.shopt.shift_verbose,
                    self.shopt.inherit_errexit,
                ));
            }
            saved.vars.push((k.clone(), self.vars.var(k).cloned()));
            // A prefix supplies an exported string, even if the caller
            // declared an integer or case-converting variable.
            if self
                .vars
                .var(k)
                .is_some_and(|var| !var.dynamic && !var.readonly)
            {
                *self.vars.entry(k) = Default::default();
            }
            if self.set_var(k, v.clone()).is_ok() {
                self.vars.export(k, true);
            }
        }
        saved
    }

    fn pop_temp_assigns(&mut self, saved: TempAssignments) {
        if saved.vars.iter().any(|(name, _)| name == b"PATH") {
            self.resolver.clear();
        }
        let restore_posix = saved
            .vars
            .iter()
            .any(|(name, _)| name == b"POSIXLY_CORRECT");
        for (k, old) in saved.vars.into_iter().rev() {
            if k == b"IGNOREEOF" {
                self.opts.ignoreeof = old.as_ref().is_some_and(|v| v.value.is_some());
            }
            self.restore_binding(&k, old);
        }
        if restore_posix && let Some(flags) = saved.posix_flags {
            self.sync_posix_variable();
            (
                self.shopt.expand_aliases,
                self.shopt.shift_verbose,
                self.shopt.inherit_errexit,
            ) = flags;
        }
    }

    fn sync_posix_variable(&mut self) {
        let on = self.vars.get(b"POSIXLY_CORRECT").is_some();
        if self.opts.posix != on {
            builtins::set_posix(self, on);
        }
    }

    // Expand and install redirections with the caller's variables.
    fn with_command_env(
        &mut self,
        cmd: &SimpleCommand,
        assigns: &[NameValue],
        f: impl FnOnce(&mut Shell) -> Exec,
    ) -> Exec {
        self.with_redirects(&cmd.redirects, |sh| {
            let saved = sh.push_temp_assigns(assigns);
            let result = f(sh);
            sh.pop_temp_assigns(saved);
            result
        })
    }

    fn with_redirects(&mut self, redirs: &[Redirect], f: impl FnOnce(&mut Shell) -> Exec) -> Exec {
        let saved = match self.apply_redirects(redirs, true) {
            Ok(s) => s,
            Err(fl) => return flow_status(fl),
        };
        let r = f(self);
        self.restore_redirects(saved);
        r
    }

    /// Calls a function with `argv` (whose first element is its name).
    pub fn call_function(&mut self, body: &Command, argv: &[Vec<u8>]) -> Exec {
        // FUNCNEST: past it, the whole command line is abandoned (bash).
        let max = self
            .vars
            .get(b"FUNCNEST")
            .and_then(|v| std::str::from_utf8(v).ok()?.trim().parse::<u32>().ok())
            .filter(|&n| n > 0);
        if let Some(max) = max
            && self.func_depth >= max
        {
            self.error(format!(
                "{}: maximum function nesting level exceeded ({max})",
                lossy(&argv[0])
            ));
            return Err(self.discard(false));
        }
        if self.func_depth >= 1000 {
            self.error(format!(
                "{}: maximum function nesting level exceeded",
                lossy(&argv[0])
            ));
            return Err(Flow::Error(1));
        }
        let old_pos = std::mem::replace(&mut self.positional, argv[1..].to_vec());
        let old_loop = std::mem::take(&mut self.loop_depth);
        let pushed = self.shopt.extdebug && self.push_bash_argv(&argv[1..]);
        self.vars.push_scope();
        self.push_frame(&argv[0]);
        self.func_depth += 1;
        let saved_traps = self.enter_function_traps();
        let saved_getopts = (self.misc.getopts_char, self.misc.getopts_optind);
        let def_line = self.func_lines.get(&argv[0]).map_or(0, |lines| lines.1);
        let caller_line = std::mem::replace(&mut self.compound_line, def_line);
        // With `set -T`, the `DEBUG` trap runs again as the function starts
        // (bash), at the line of its definition, and may skip its body
        // (`extdebug`).
        let run = if self.traps.debug.is_some() {
            self.set_lineno(def_line);
            self.run_debug_trap()
        } else {
            Ok(true)
        };
        let r = match run {
            Ok(true) => self.run_command(body),
            Ok(false) => Ok(0),
            Err(f) => Err(f),
        };
        let r = match r {
            Err(Flow::Return(n)) => Ok(n),
            other => other,
        };
        let r = match (r, self.traps.ret.is_some()) {
            (Ok(st), true) => {
                // At the line of the definition, as bash. `$?` is that of
                // the last command (not what `return` gave), and `return`
                // in the trap sets the function's status.
                self.set_lineno(def_line);
                match self.run_return_trap() {
                    Ok(()) => Ok(st),
                    Err(Flow::Return(n)) => Ok(n),
                    Err(f) => Err(f),
                }
            }
            (r, _) => r,
        };
        // EXIT observes the terminating function's arguments, variables,
        // call stack and redirects. Run it before any of those are restored.
        let r = match r {
            Err(Flow::Exit(n)) if self.traps.sig[0].is_some() && self.traps.exiting.is_none() => {
                Err(Flow::Exit(self.exit_actions(n)))
            }
            other => other,
        };
        self.compound_line = caller_line;
        self.restore_function_traps(saved_traps);
        // A function with its own `local OPTIND` leaves the caller's
        // `getopts` where it was, in the middle of `-xyz` (bash).
        if self.vars.is_local(b"OPTIND") {
            (self.misc.getopts_char, self.misc.getopts_optind) = saved_getopts;
        }
        self.func_depth -= 1;
        self.pop_frame();
        if self.vars.is_local(b"PATH") {
            self.resolver.clear();
        }
        let restore_posix = self.vars.is_local(b"POSIXLY_CORRECT");
        self.vars.pop_scope();
        self.opts.ignoreeof = self.vars.get(b"IGNOREEOF").is_some();
        if restore_posix {
            self.sync_posix_variable();
        }
        if pushed {
            self.pop_bash_argv();
        }
        self.loop_depth = old_loop;
        self.positional = old_pos;
        match r {
            Err(Flow::Return(n)) => Ok(n),
            other => other,
        }
    }

    /// Where function `name` was defined, as `declare -F` shows it with
    /// `shopt -s extdebug`: its line, and the file (`$0` outside one).
    pub fn function_definition(&self, name: &[u8]) -> Option<(usize, Vec<u8>)> {
        self.funcs.get(name)?;
        let line = self.func_lines.get(name).map_or(0, |lines| lines.0);
        let file = match self.specials.func_source.get(name) {
            Some(f) if !f.is_empty() => f.clone(),
            _ => self.arg0.clone(),
        };
        Some((line, file))
    }

    /// `shopt -s extdebug`: pushes the arguments of a function or sourced
    /// file on `BASH_ARGV` (last first) and their count on `BASH_ARGC`.
    /// Returns true, for [`Shell::pop_bash_argv`].
    pub fn push_bash_argv(&mut self, args: &[Vec<u8>]) -> bool {
        let mut v: Vec<Vec<u8>> = args.iter().rev().cloned().collect();
        v.extend(self.vars.get_array(b"BASH_ARGV").unwrap_or_default());
        let _ = self.set_array_var(b"BASH_ARGV", v);
        let mut c = vec![args.len().to_string().into_bytes()];
        c.extend(self.vars.get_array(b"BASH_ARGC").unwrap_or_default());
        let _ = self.set_array_var(b"BASH_ARGC", c);
        true
    }

    /// Takes off `BASH_ARGV` and `BASH_ARGC` what the last
    /// [`Shell::push_bash_argv`] put there.
    pub fn pop_bash_argv(&mut self) {
        let mut c = self.vars.get_array(b"BASH_ARGC").unwrap_or_default();
        if c.is_empty() {
            return;
        }
        let n: usize = std::str::from_utf8(&c.remove(0))
            .ok()
            .and_then(|t| t.parse().ok())
            .unwrap_or(0);
        let _ = self.set_array_var(b"BASH_ARGC", c);
        let mut v = self.vars.get_array(b"BASH_ARGV").unwrap_or_default();
        v.drain(..n.min(v.len()));
        let _ = self.set_array_var(b"BASH_ARGV", v);
    }

    /// `shopt -s/-u extdebug`: also turns `set -E` and `set -T` on or
    /// off, and starts `BASH_ARGV`/`BASH_ARGC` with the shell's arguments,
    /// as bash does.
    pub fn set_extdebug(&mut self, on: bool) {
        self.shopt.extdebug = on;
        self.opts.errtrace = on;
        self.opts.functrace = on;
        if on
            && self
                .vars
                .get_array(b"BASH_ARGC")
                .is_none_or(|c| c.is_empty())
        {
            let args = self.positional.clone();
            self.push_bash_argv(&args);
        }
    }

    /// Runs a file with `.`/`source`.
    pub fn source_file(&mut self, path: &[u8], args: Option<Vec<Vec<u8>>>) -> Exec {
        self.source_file_as(".", path, args)
    }

    /// [`Shell::source_file`] for the builtin called `name` (`.` or
    /// `source`), which messages are about.
    pub fn source_file_as(&mut self, name: &str, path: &[u8], args: Option<Vec<Vec<u8>>>) -> Exec {
        let src = match std::fs::read(std::ffi::OsStr::from_bytes_compat(path)) {
            Ok(s) => s,
            Err(e) => {
                let e = sys::Error::from_raw_os_error(e.raw_os_error().unwrap_or(0));
                if e.raw_os_error() == oscall::raw::linux::errno::EISDIR {
                    self.error(format!("{name}: {}: is a directory", lossy(path)));
                } else {
                    self.error(format!("{}: {}", lossy(path), sys::strerror(e)));
                }
                if self.posix_special() {
                    return Err(Flow::Exit(1));
                }
                return Ok(1);
            }
        };
        // As bash: a file that looks binary is not run.
        if is_binary(&src[..src.len().min(80)]) {
            self.error(format!(
                "{name}: {}: cannot execute binary file",
                lossy(path)
            ));
            return Ok(126);
        }
        // `extdebug`: the arguments, or the file's name without any.
        let pushed = self.shopt.extdebug
            && match &args {
                Some(a) => self.push_bash_argv(a),
                None => self.push_bash_argv(&[path.to_vec()]),
            };
        let old_pos = args.map(|a| std::mem::replace(&mut self.positional, a));
        let line = self.specials.lineno;
        self.push_source_frame(path);
        self.source_depth += 1;
        self.trace_level += 1;
        let old_input = self.specials.input_name.take();
        // Without `set -T`, the file runs without the `DEBUG` trap (bash).
        let saved_debug = if self.opts.functrace {
            None
        } else {
            self.traps.debug.take()
        };
        let r = self.run_source(&src);
        self.specials.input_name = old_input;
        let r = match r {
            Err(Flow::Return(n)) => Ok(n),
            other => other,
        };
        self.source_depth -= 1;
        self.trace_level -= 1;
        self.pop_frame();
        if pushed {
            self.pop_bash_argv();
        }
        if let Some(p) = old_pos {
            self.positional = p;
        }
        // The `RETURN` trap runs once the file is done with, at the line
        // of the `.` command: a `return` in it is for the function that
        // sourced the file, as in bash.
        let r = match (r, self.traps.ret.is_some()) {
            (Ok(st), true) => {
                self.specials.lineno = line;
                self.run_return_trap().map(|()| st)
            }
            (r, _) => r,
        };
        if saved_debug.is_some() && self.traps.debug.is_none() {
            self.traps.debug = saved_debug;
        }
        r
    }
}

/// The first bytes of a file (what bash looks at to tell a binary file,
/// or a `#!` line).
fn read_head(path: &[u8]) -> Vec<u8> {
    use std::io::Read;
    let mut buf = Vec::new();
    if let Ok(f) = std::fs::File::open(std::ffi::OsStr::from_bytes_compat(path)) {
        let _ = f.take(80).read_to_end(&mut buf);
    }
    buf
}

/// Whether a file starting with `head` is binary, as bash tells: an ELF
/// header, or a NUL byte in its first line (two lines after `#!`).
pub(crate) fn is_binary(head: &[u8]) -> bool {
    if head.starts_with(b"\x7fELF") {
        return true;
    }
    let mut lines = if head.starts_with(b"#!") { 2 } else { 1 };
    for &c in head {
        if c == b'\n' {
            lines -= 1;
            if lines == 0 {
                return false;
            }
        }
        if c == 0 {
            return true;
        }
    }
    false
}

/// `set -k`: `cmd` with its arguments written as assignments
/// (`name=value`) moved to its assignments; `None` when there is none.
fn keyword_assigns(cmd: &SimpleCommand) -> Option<SimpleCommand> {
    let (first, rest) = cmd.words.split_first()?;
    let mut out = cmd.clone();
    out.words = vec![first.clone()];
    for w in rest {
        match word_as_assign(w) {
            Some(a) => out.assigns.push(a),
            None => out.words.push(w.clone()),
        }
    }
    (out.words.len() < cmd.words.len()).then_some(out)
}

/// A word written as `name=value` or `name+=value`, as an assignment.
fn word_as_assign(w: &Word) -> Option<Assign> {
    let Some(WordPart::Lit(text)) = w.first() else {
        return None;
    };
    let eq = text.iter().position(|&b| b == b'=')?;
    let (name, append) = match text[..eq].strip_suffix(b"+") {
        Some(n) => (n, true),
        None => (&text[..eq], false),
    };
    if !crate::parser::is_name(name) {
        return None;
    }
    let mut value = Vec::new();
    if eq + 1 < text.len() {
        value.push(WordPart::Lit(text[eq + 1..].to_vec()));
    }
    value.extend(w[1..].iter().cloned());
    Some(Assign {
        name: name.to_vec(),
        index: None,
        append,
        value: AssignValue::Scalar(value),
    })
}

/// Whether `cmd` is a compound command whose failure is not itself an
/// error for `ERR` and `set -e` (the commands in it were).
fn defers_errors(cmd: &Command) -> bool {
    match cmd {
        Command::Compound(c, _) => !matches!(
            **c,
            Compound::Subshell(_)
                | Compound::Cond(..)
                | Compound::Arith(..)
                | Compound::Time { .. }
        ),
        _ => false,
    }
}

/// Turns a flow that ends only the current command into its status.
/// The line `p` starts on, as far as its commands say (0 when unknown).
fn program_line(p: &Program) -> usize {
    p.first()
        .and_then(|i| i.and_or.first.commands.first())
        .map_or(0, command_line)
}

/// The line `cmd` starts on (0 when unknown).
fn command_line(cmd: &Command) -> usize {
    match cmd {
        Command::Simple(s) => s.line,
        Command::FuncDef(_, _, line, ..) => *line,
        Command::Compound(c, _) => match &**c {
            Compound::Brace(p) | Compound::Subshell(p) => program_line(p),
            Compound::If { branches, .. } => branches.first().map_or(0, |(c, _)| program_line(c)),
            Compound::Loop { cond, .. } => program_line(cond),
            Compound::For { line, .. }
            | Compound::Case { line, .. }
            | Compound::Cond(_, line)
            | Compound::Arith(_, line)
            | Compound::ArithFor { line, .. }
            | Compound::Select { line, .. } => *line,
            Compound::Time { pipeline, .. } => pipeline
                .as_ref()
                .and_then(|pl| pl.commands.first())
                .map_or(0, command_line),
            Compound::Coproc { body, .. } => command_line(body),
        },
    }
}

pub fn flow_status(f: Flow) -> Exec {
    match f {
        Flow::Error(n) => Ok(n),
        other => Err(other),
    }
}

/// Reads one line (with its newline) from `fd`, a byte at a time so that
/// nothing after it is taken from commands that read the same input.
/// Returns `false` at end of file.
fn read_line(fd: i32, buf: &mut Vec<u8>) -> bool {
    let mut b = [0u8; 1];
    loop {
        match sys::read(fd, &mut b) {
            Ok(1) => {
                buf.push(b[0]);
                if b[0] == b'\n' {
                    return true;
                }
            }
            _ => return false,
        }
    }
}

/// `for name in words` as `set -x` shows it: the words as written.
fn loop_head(kw: &[u8], var: &[u8], words: Option<&[Word]>) -> Vec<u8> {
    let mut t = kw.to_vec();
    t.push(b' ');
    t.extend_from_slice(var);
    t.extend_from_slice(b" in");
    match words {
        Some(ws) => {
            for w in ws {
                t.push(b' ');
                t.extend_from_slice(crate::print::word(w).as_bytes());
            }
        }
        None => t.extend_from_slice(b" \"$@\""),
    }
    t
}

pub(crate) fn quote_for_trace(s: &[u8]) -> Vec<u8> {
    if !s.is_empty()
        && s.iter()
            .all(|&c| c.is_ascii_alphanumeric() || b"-_./=:,+@%".contains(&c))
    {
        return s.to_vec();
    }
    if s.iter().any(|&c| c < b' ' || c == 0x7f) {
        return crate::params::ansi_c_quote(s);
    }
    let mut out = vec![b'\''];
    for &c in s {
        if c == b'\'' {
            out.extend_from_slice(b"'\\''");
        } else {
            out.push(c);
        }
    }
    out.push(b'\'');
    out
}

/// `OsStr` from bytes, on Unix.
pub trait FromBytesCompat {
    /// The `OsStr` with these bytes.
    fn from_bytes_compat(b: &[u8]) -> &std::ffi::OsStr;
}

impl FromBytesCompat for std::ffi::OsStr {
    fn from_bytes_compat(b: &[u8]) -> &std::ffi::OsStr {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(b)
    }
}
