//! The shell: its state, and the execution of the syntax tree.

use std::collections::HashMap;
use std::rc::Rc;

use crate::applets;
use crate::ast::*;
use crate::builtins;
use crate::parser::{ParseError, Parser};
use crate::path::{self, Resolver};
use crate::sys;
use crate::vars::Vars;

/// Something that stops the normal flow of commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    /// `break n`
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
}

/// What running something gives: a status, or a change of flow.
pub type Exec = Result<i32, Flow>;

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
}

/// A running shell.
pub struct Shell {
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
    /// Background processes not waited for yet.
    pub jobs: Vec<u32>,
    /// The `EXIT` trap.
    pub exit_trap: Option<Vec<u8>>,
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
}

/// Bytes of a value, for messages.
pub fn lossy(b: &[u8]) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(b)
}

impl Shell {
    /// A shell with the process's environment, `PATH` rewritten (see
    /// [`crate::path`]) unless `keep_path`.
    pub fn new(arg0: Vec<u8>, keep_path: bool) -> Shell {
        use std::os::unix::ffi::OsStringExt;
        let env = std::env::vars_os().map(|(k, v)| (k.into_vec(), v.into_vec()));
        let mut vars = Vars::from_env(env);
        if !keep_path {
            let filtered = match vars.get(b"PATH") {
                Some(p) => path::filter(p),
                None => path::DEFAULT_PATH.to_vec(),
            };
            let _ = vars.set(b"PATH", filtered);
            vars.export(b"PATH", true);
        }
        for (k, v) in [
            (&b"IFS"[..], &b" \t\n"[..]),
            (b"PS2", b"> "),
            (b"PS4", b"+ "),
            (b"OPTIND", b"1"),
        ] {
            if vars.get(k).is_none() {
                let _ = vars.set(k, v);
            }
        }
        if vars.get(b"PS1").is_none() {
            let _ = vars.set(b"PS1", &b"\\w \\$ "[..]);
        }
        if let Ok(cwd) = sys::getcwd() {
            let _ = vars.set(b"PWD", cwd);
            vars.export(b"PWD", true);
        }
        let pid = sys::getpid();
        let _ = vars.set(b"PPID", oscall::process::parent_id().to_string());
        let resolver = Resolver::new(vars.get(b"HOME").map(<[u8]>::to_vec));
        Shell {
            vars,
            funcs: HashMap::new(),
            positional: Vec::new(),
            arg0,
            status: 0,
            last_bg: None,
            pid,
            opts: Options::default(),
            resolver,
            jobs: Vec::new(),
            exit_trap: None,
            is_child: false,
            no_errexit: 0,
            loop_depth: 0,
            func_depth: 0,
            source_depth: 0,
        }
    }

    /// Writes `azsh: msg` to standard error.
    pub fn error(&self, msg: impl AsRef<str>) {
        let mut line = Vec::new();
        line.extend_from_slice(b"azsh: ");
        line.extend_from_slice(msg.as_ref().as_bytes());
        line.push(b'\n');
        let _ = sys::write_all(2, &line);
    }

    /// `$IFS`.
    pub fn ifs(&self) -> Vec<u8> {
        self.vars
            .get(b"IFS")
            .map_or_else(|| b" \t\n".to_vec(), <[u8]>::to_vec)
    }

    /// Sets a variable, reporting a read-only one.
    pub fn set_var(&mut self, name: &[u8], value: impl Into<Vec<u8>>) -> Result<(), Flow> {
        if self.vars.set(name, value).is_err() {
            self.error(format!("{}: readonly variable", lossy(name)));
            return Err(Flow::Error(1));
        }
        if name == b"PATH" {
            self.resolver.clear();
        }
        Ok(())
    }

    // ---- running source text -------------------------------------------------

    /// Runs all of `src`, one complete command at a time. Returns the
    /// status, or the flow that stopped it (`exit`, `return`).
    pub fn run_source(&mut self, src: &[u8]) -> Exec {
        let mut parser = Parser::new(src);
        loop {
            match parser.next_command() {
                Ok(Some(prog)) => {
                    if self.opts.noexec {
                        continue;
                    }
                    self.run_program(&prog)?;
                }
                Ok(None) => return Ok(self.status),
                Err(e) => {
                    self.syntax_error(&e);
                    self.status = 2;
                    if !self.opts.interactive {
                        return Err(Flow::Exit(2));
                    }
                    return Ok(2);
                }
            }
        }
    }

    fn syntax_error(&self, e: &ParseError) {
        if self.opts.interactive {
            self.error(&e.msg);
        } else {
            self.error(format!("{}: {}", lossy(&self.arg0), e));
        }
    }

    /// Reads commands from descriptor `fd` a line at a time (prompting
    /// when interactive) and runs them. Returns the exit status.
    pub fn run_interactive(&mut self, fd: i32) -> i32 {
        let mut buf: Vec<u8> = Vec::new();
        let mut eof = false;
        loop {
            self.reap_jobs();
            if self.opts.interactive {
                let ps = if buf.is_empty() { b"PS1" } else { b"PS2" };
                let prompt = self.prompt(ps);
                let _ = sys::write_all(2, &prompt);
            }
            if !read_line(fd, &mut buf) {
                eof = true;
            }
            if buf.is_empty() && eof {
                break;
            }
            let mut parser = Parser::new(&buf);
            let mut need_more = false;
            let consumed = loop {
                let start = parser.offset();
                match parser.next_command() {
                    Ok(Some(prog)) => {
                        if self.opts.noexec {
                            continue;
                        }
                        match self.run_program(&prog) {
                            Ok(_) => {}
                            Err(Flow::Exit(n)) => return self.finish(n),
                            Err(Flow::Return(n) | Flow::Error(n)) => self.status = n,
                            Err(Flow::Break(_) | Flow::Continue(_)) => {}
                        }
                    }
                    Ok(None) => break parser.offset(),
                    Err(e) if e.incomplete && !eof => {
                        need_more = true;
                        break start;
                    }
                    Err(e) => {
                        self.syntax_error(&e);
                        self.status = 2;
                        if !self.opts.interactive {
                            return self.finish(2);
                        }
                        break buf.len();
                    }
                }
            };
            buf.drain(..consumed.min(buf.len()));
            if !need_more {
                buf.clear();
            }
            if eof {
                break;
            }
        }
        if self.opts.interactive {
            let _ = sys::write_all(2, b"exit\n");
        }
        let status = self.status;
        self.finish(status)
    }

    /// Runs the `EXIT` trap and returns the final status.
    pub fn finish(&mut self, status: i32) -> i32 {
        self.status = status;
        if let Some(trap) = self.exit_trap.take() {
            match self.run_source(&trap) {
                Err(Flow::Exit(n)) => return n,
                _ => return status,
            }
        }
        status
    }

    fn prompt(&mut self, which: &[u8]) -> Vec<u8> {
        let raw = self.vars.get(which).unwrap_or_default().to_vec();
        let mut out = Vec::new();
        let mut i = 0;
        while i < raw.len() {
            if raw[i] == b'\\' && i + 1 < raw.len() {
                i += 1;
                match raw[i] {
                    b'w' | b'W' => {
                        let pwd = self.vars.get(b"PWD").unwrap_or_default().to_vec();
                        let home = self.vars.get(b"HOME").unwrap_or_default().to_vec();
                        let shown = if !home.is_empty()
                            && pwd.starts_with(&home)
                            && (pwd.len() == home.len() || pwd[home.len()] == b'/')
                        {
                            let mut s = b"~".to_vec();
                            s.extend_from_slice(&pwd[home.len()..]);
                            s
                        } else {
                            pwd
                        };
                        if raw[i] == b'W' && shown != b"/" {
                            let base = shown.rsplit(|&b| b == b'/').next().unwrap_or(&shown);
                            out.extend_from_slice(base);
                        } else {
                            out.extend_from_slice(&shown);
                        }
                    }
                    b'u' => out.extend_from_slice(self.vars.get(b"USER").unwrap_or_default()),
                    b'h' | b'H' => {
                        let host = std::fs::read("/proc/sys/kernel/hostname").unwrap_or_default();
                        let host = host.trim_ascii_end();
                        if raw[i] == b'h' {
                            out.extend_from_slice(
                                host.split(|&b| b == b'.').next().unwrap_or(host),
                            );
                        } else {
                            out.extend_from_slice(host);
                        }
                    }
                    b'$' => out.push(if is_root() { b'#' } else { b'$' }),
                    b's' => out.extend_from_slice(b"azsh"),
                    b'n' => out.push(b'\n'),
                    b'\\' => out.push(b'\\'),
                    b'[' | b']' => {}
                    c => {
                        out.push(b'\\');
                        out.push(c);
                    }
                }
            } else {
                out.push(raw[i]);
            }
            i += 1;
        }
        out
    }

    /// Collects background processes that ended.
    pub fn reap_jobs(&mut self) {
        while let Ok(Some((pid, st))) = sys::wait(-1, true) {
            self.jobs.retain(|&p| p != pid);
            if self.opts.interactive {
                let _ = sys::write_all(2, format!("[{pid}] Done ({})\n", st.code()).as_bytes());
            }
        }
    }

    // ---- lists ---------------------------------------------------------------

    /// Runs a list.
    pub fn run_program(&mut self, prog: &Program) -> Exec {
        for item in prog {
            if item.background {
                self.spawn_background(&item.and_or)?;
                self.status = 0;
                continue;
            }
            let (status, errexit_applies) = self.run_and_or(&item.and_or)?;
            self.status = status;
            if status != 0 && errexit_applies && self.opts.errexit && self.no_errexit == 0 {
                return Err(Flow::Exit(status));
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
        Ok((status, last_ran && !negated))
    }

    fn spawn_background(&mut self, ao: &AndOr) -> Result<(), Flow> {
        match sys::fork() {
            Err(e) => {
                self.error(format!("fork: {}", sys::strerror(e)));
                Err(Flow::Error(1))
            }
            Ok(Some(pid)) => {
                self.last_bg = Some(pid);
                self.jobs.push(pid);
                if self.opts.interactive {
                    let _ = sys::write_all(2, format!("[{}] {pid}\n", self.jobs.len()).as_bytes());
                }
                Ok(())
            }
            Ok(None) => {
                self.enter_child();
                // Without job control, a background command does not get
                // the terminal's signals nor its input.
                sys::ignore_signal(sys::sig::SIGINT);
                sys::ignore_signal(sys::sig::SIGQUIT);
                if let Ok(fd) = sys::open(b"/dev/null", sys::OpenMode::Read) {
                    let _ = sys::dup2(fd, 0);
                    sys::close(fd);
                }
                let status = match self.run_and_or(ao) {
                    Ok((s, _)) => s,
                    Err(Flow::Exit(n) | Flow::Return(n) | Flow::Error(n)) => n,
                    Err(_) => self.status,
                };
                self.exit_child(status)
            }
        }
    }

    /// Sets up the state of a freshly forked subshell.
    pub fn enter_child(&mut self) {
        self.is_child = true;
        self.jobs.clear();
        self.exit_trap = None;
        if self.opts.interactive {
            self.opts.interactive = false;
            sys::default_signal(sys::sig::SIGINT);
            sys::default_signal(sys::sig::SIGQUIT);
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
        Ok(if pl.negate {
            (status == 0) as i32
        } else {
            status
        })
    }

    fn run_multi(&mut self, cmds: &[Command]) -> Exec {
        let mut pids = Vec::with_capacity(cmds.len());
        let mut prev_read: Option<i32> = None;
        for (i, cmd) in cmds.iter().enumerate() {
            let last = i + 1 == cmds.len();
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
            match sys::fork() {
                Err(e) => {
                    self.error(format!("fork: {}", sys::strerror(e)));
                    if let Some((r, w)) = pipe {
                        sys::close(r);
                        sys::close(w);
                    }
                    break;
                }
                Ok(None) => {
                    self.enter_child();
                    if let Some(r) = prev_read {
                        let _ = sys::dup2(r, 0);
                        sys::close(r);
                    }
                    if let Some((r, w)) = pipe {
                        sys::close(r);
                        let _ = sys::dup2(w, 1);
                        sys::close(w);
                    }
                    let status = self.run_command_last(cmd);
                    self.exit_child(status)
                }
                Ok(Some(pid)) => {
                    pids.push(pid);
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
        let mut status = 0;
        let mut fail = 0;
        for pid in pids {
            let st = self.wait_pid(pid);
            if st != 0 {
                fail = st;
            }
            status = st;
        }
        if self.opts.pipefail && fail != 0 {
            status = fail;
        }
        Ok(status)
    }

    /// Waits for a foreground child and returns its status.
    pub fn wait_pid(&mut self, pid: u32) -> i32 {
        match sys::wait(pid as i32, false) {
            Ok(Some((_, st))) => {
                if let sys::WaitStatus::Signaled(sig) = st
                    && sig != sys::sig::SIGINT
                    && sig != sys::sig::SIGPIPE
                {
                    let _ = sys::write_all(2, signal_message(sig).as_bytes());
                }
                if st == sys::WaitStatus::Signaled(sys::sig::SIGINT) && self.opts.interactive {
                    let _ = sys::write_all(2, b"\n");
                }
                st.code()
            }
            _ => 127,
        }
    }

    /// Runs a command in a subshell that ends right after: an external
    /// command replaces the process instead of forking again.
    pub fn run_command_last(&mut self, cmd: &Command) -> i32 {
        let r = match cmd {
            Command::Simple(s) => self.run_simple(s, true),
            _ => self.run_command(cmd),
        };
        match r {
            Ok(s) => s,
            Err(Flow::Exit(n) | Flow::Return(n) | Flow::Error(n)) => n,
            Err(_) => self.status,
        }
    }

    // ---- commands ------------------------------------------------------------

    /// Runs one command.
    pub fn run_command(&mut self, cmd: &Command) -> Exec {
        match cmd {
            Command::Simple(s) => self.run_simple(s, false),
            Command::FuncDef(name, body) => {
                self.funcs.insert(name.clone(), body.clone());
                Ok(0)
            }
            Command::Compound(c, redirs) => {
                let saved = match self.apply_redirects(redirs, true) {
                    Ok(s) => s,
                    Err(f) => return flow_status(f),
                };
                let r = self.run_compound(c);
                self.restore_redirects(saved);
                r
            }
        }
    }

    fn run_compound(&mut self, c: &Compound) -> Exec {
        match c {
            Compound::Brace(p) => self.run_program(p),
            Compound::Subshell(p) => match sys::fork() {
                Err(e) => {
                    self.error(format!("fork: {}", sys::strerror(e)));
                    Ok(1)
                }
                Ok(Some(pid)) => Ok(self.wait_pid(pid)),
                Ok(None) => {
                    self.enter_child();
                    let status = match self.run_program(p) {
                        Ok(s) => s,
                        Err(Flow::Exit(n) | Flow::Return(n) | Flow::Error(n)) => n,
                        Err(_) => self.status,
                    };
                    self.exit_child(status)
                }
            },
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
                    match self.run_program(body) {
                        Ok(s) => status = s,
                        Err(Flow::Break(n)) => {
                            break if n > 1 {
                                Err(Flow::Break(n - 1))
                            } else {
                                Ok(status)
                            };
                        }
                        Err(Flow::Continue(n)) if n > 1 => break Err(Flow::Continue(n - 1)),
                        Err(Flow::Continue(_)) => {}
                        Err(f) => break Err(f),
                    }
                };
                self.loop_depth -= 1;
                r
            }
            Compound::For { var, words, body } => {
                let items = match words {
                    Some(ws) => self.expand_words(ws)?,
                    None => self.positional.clone(),
                };
                let mut status = 0;
                self.loop_depth += 1;
                let mut r = Ok(0);
                for item in items {
                    if let Err(f) = self.set_var(var, item) {
                        r = Err(f);
                        break;
                    }
                    match self.run_program(body) {
                        Ok(s) => status = s,
                        Err(Flow::Break(n)) => {
                            if n > 1 {
                                r = Err(Flow::Break(n - 1));
                            }
                            break;
                        }
                        Err(Flow::Continue(n)) if n > 1 => {
                            r = Err(Flow::Continue(n - 1));
                            break;
                        }
                        Err(Flow::Continue(_)) => {}
                        Err(f) => {
                            r = Err(f);
                            break;
                        }
                    }
                }
                self.loop_depth -= 1;
                r.map(|_| status)
            }
            Compound::Case { word, arms } => {
                let subject = self.expand_string(word)?;
                let mut i = 0;
                let mut status = 0;
                while i < arms.len() {
                    let mut hit = false;
                    for p in &arms[i].patterns {
                        let pat = self.expand_pattern(p)?;
                        if crate::glob::matches(&pat, &subject) {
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
            Compound::Cond(toks) => crate::test::cond(self, toks),
            Compound::Arith(expr) => {
                let text = self.expand_string(expr)?;
                match self.arith(&text) {
                    Ok(v) => Ok((v == 0) as i32),
                    Err(e) => {
                        self.error(format!("((: {}: {e}", lossy(&text)));
                        Ok(1)
                    }
                }
            }
        }
    }

    /// Runs a simple command. `last`: in a subshell that ends after it,
    /// so an external command may replace the process.
    fn run_simple(&mut self, cmd: &SimpleCommand, last: bool) -> Exec {
        let argv = match self.expand_words(&cmd.words) {
            Ok(a) => a,
            Err(f) => return flow_status(f),
        };
        if argv.is_empty() {
            return self.run_assignments_only(cmd);
        }
        let mut assigns = Vec::with_capacity(cmd.assigns.len());
        for (name, w) in &cmd.assigns {
            match self.expand_assignment(w) {
                Ok(v) => assigns.push((name.clone(), v)),
                Err(f) => return flow_status(f),
            }
        }
        if self.opts.xtrace {
            self.trace(&assigns, &argv);
        }
        let name = argv[0].as_slice();

        if name == b"exec" {
            return self.run_exec(cmd, &assigns, &argv[1..]);
        }
        if let Some(b) = builtins::special(name) {
            // Assignments before a special builtin stay.
            for (k, v) in &assigns {
                self.set_var(k, v.clone())?;
            }
            return self.with_redirects(&cmd.redirects, |sh| b(sh, &argv));
        }
        if let Some(body) = self.funcs.get(name).cloned() {
            let saved = self.push_temp_assigns(&assigns);
            let r = self.with_redirects(&cmd.redirects, |sh| sh.call_function(&body, &argv));
            self.pop_temp_assigns(saved);
            return r;
        }
        if let Some(b) = builtins::regular(name) {
            let saved = self.push_temp_assigns(&assigns);
            let r = self.with_redirects(&cmd.redirects, |sh| b(sh, &argv));
            self.pop_temp_assigns(saved);
            return r;
        }
        let path = if name.contains(&b'/') {
            Some(name.to_vec())
        } else {
            let p = self
                .vars
                .get(b"PATH")
                .unwrap_or(path::DEFAULT_PATH)
                .to_vec();
            self.resolver.find(name, &p)
        };
        let Some(path) = path else {
            if let Some(applet) = applets::find(name) {
                let saved = self.push_temp_assigns(&assigns);
                let r = self.with_redirects(&cmd.redirects, |_| Ok(applet(&argv)));
                self.pop_temp_assigns(saved);
                return r;
            }
            let msg = format!("{}: command not found", lossy(name));
            return self.with_redirects(&cmd.redirects, |sh| {
                sh.error(msg);
                Ok(127)
            });
        };
        let env = self.environ_with(&assigns);
        if last {
            if let Err(f) = self.apply_redirects(&cmd.redirects, false) {
                return flow_status(f);
            }
            self.exec_external(&path, &argv, &env)
        } else {
            match sys::fork() {
                Err(e) => {
                    self.error(format!("fork: {}", sys::strerror(e)));
                    Ok(1)
                }
                Ok(Some(pid)) => Ok(self.wait_pid(pid)),
                Ok(None) => {
                    self.enter_child();
                    if self.apply_redirects(&cmd.redirects, false).is_err() {
                        sys::exit(1);
                    }
                    let status = self.exec_external(&path, &argv, &env).unwrap_or(1);
                    sys::exit(status)
                }
            }
        }
    }

    fn trace(&self, assigns: &[(Vec<u8>, Vec<u8>)], argv: &[Vec<u8>]) {
        let mut line = self.vars.get(b"PS4").unwrap_or(b"+ ").to_vec();
        for (k, v) in assigns {
            line.extend_from_slice(k);
            line.push(b'=');
            line.extend_from_slice(&quote_for_trace(v));
            line.push(b' ');
        }
        for (i, a) in argv.iter().enumerate() {
            if i > 0 {
                line.push(b' ');
            }
            line.extend_from_slice(&quote_for_trace(a));
        }
        line.push(b'\n');
        let _ = sys::write_all(2, &line);
    }

    fn run_assignments_only(&mut self, cmd: &SimpleCommand) -> Exec {
        // The status is that of the last command substitution, if any.
        self.status = 0;
        for (name, w) in &cmd.assigns {
            let v = match self.expand_assignment(w) {
                Ok(v) => v,
                Err(f) => return flow_status(f),
            };
            if self.opts.xtrace {
                self.trace(&[(name.clone(), v.clone())], &[]);
            }
            if let Err(f) = self.set_var(name, v) {
                return flow_status(f);
            }
        }
        let status = self.status;
        let saved = match self.apply_redirects(&cmd.redirects, true) {
            Ok(s) => s,
            Err(f) => return flow_status(f),
        };
        self.restore_redirects(saved);
        Ok(status)
    }

    fn run_exec(
        &mut self,
        cmd: &SimpleCommand,
        assigns: &[(Vec<u8>, Vec<u8>)],
        args: &[Vec<u8>],
    ) -> Exec {
        if let Err(f) = self.apply_redirects(&cmd.redirects, false) {
            return flow_status(f);
        }
        let Some(name) = args.first() else {
            for (k, v) in assigns {
                self.set_var(k, v.clone())?;
            }
            return Ok(0);
        };
        let path = if name.contains(&b'/') {
            Some(name.clone())
        } else {
            let p = self
                .vars
                .get(b"PATH")
                .unwrap_or(path::DEFAULT_PATH)
                .to_vec();
            self.resolver.find(name, &p)
        };
        let Some(path) = path else {
            if let Some(applet) = applets::find(name) {
                return Err(Flow::Exit(applet(args)));
            }
            self.error(format!("exec: {}: not found", lossy(name)));
            return Err(Flow::Exit(127));
        };
        let env = self.environ_with(assigns);
        if self.opts.interactive {
            sys::default_signal(sys::sig::SIGINT);
            sys::default_signal(sys::sig::SIGQUIT);
        }
        let status = self.exec_external(&path, args, &env)?;
        Err(Flow::Exit(status))
    }

    /// Replaces the process with `path`. Returns only on failure, with the
    /// status to exit with.
    fn exec_external(&mut self, path: &[u8], argv: &[Vec<u8>], env: &[Vec<u8>]) -> Exec {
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
        if code == oscall::raw::linux::errno::ENOEXEC {
            // A script without `#!`: run it with this shell, in this
            // (already forked) process, as bash does.
            return Ok(self.run_script_in_place(path, argv));
        }
        self.error(format!("{}: {}", lossy(&argv[0]), sys::strerror(e)));
        Ok(if code == oscall::raw::linux::errno::ENOENT {
            127
        } else {
            126
        })
    }

    fn run_script_in_place(&mut self, path: &[u8], argv: &[Vec<u8>]) -> i32 {
        let src = match std::fs::read(std::ffi::OsStr::from_bytes_compat(path)) {
            Ok(s) => s,
            Err(_) => {
                self.error(format!("{}: cannot read", lossy(path)));
                return 126;
            }
        };
        self.funcs.clear();
        self.arg0 = path.to_vec();
        self.positional = argv[1..].to_vec();
        self.opts.interactive = false;
        match self.run_source(&src) {
            Ok(s) => self.finish(s),
            Err(Flow::Exit(n) | Flow::Return(n) | Flow::Error(n)) => self.finish(n),
            Err(_) => self.finish(self.status),
        }
    }

    /// The environment of a command: exported variables plus `assigns`.
    pub fn environ_with(&self, assigns: &[(Vec<u8>, Vec<u8>)]) -> Vec<Vec<u8>> {
        let mut env = self.vars.environ();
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

    /// Sets assignments for the duration of one command, exported.
    /// Returns what to restore.
    fn push_temp_assigns(
        &mut self,
        assigns: &[(Vec<u8>, Vec<u8>)],
    ) -> Vec<(Vec<u8>, Option<crate::vars::Var>)> {
        let mut saved = Vec::with_capacity(assigns.len());
        for (k, v) in assigns {
            saved.push((k.clone(), self.vars.var(k).cloned()));
            if self.set_var(k, v.clone()).is_ok() {
                self.vars.export(k, true);
            }
        }
        saved
    }

    fn pop_temp_assigns(&mut self, saved: Vec<(Vec<u8>, Option<crate::vars::Var>)>) {
        for (k, old) in saved.into_iter().rev() {
            let _ = self.vars.unset(&k);
            if let Some(var) = old {
                if let Some(v) = var.value {
                    let _ = self.vars.set(&k, v);
                }
                self.vars.export(&k, var.exported);
                if var.readonly {
                    self.vars.set_readonly(&k);
                }
            }
        }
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
        if self.func_depth >= 1000 {
            self.error(format!(
                "{}: maximum function nesting level exceeded",
                lossy(&argv[0])
            ));
            return Err(Flow::Error(1));
        }
        let old_pos = std::mem::replace(&mut self.positional, argv[1..].to_vec());
        let old_loop = std::mem::take(&mut self.loop_depth);
        self.vars.push_scope();
        self.func_depth += 1;
        let r = self.run_command(body);
        self.func_depth -= 1;
        self.vars.pop_scope();
        self.loop_depth = old_loop;
        self.positional = old_pos;
        match r {
            Err(Flow::Return(n)) => Ok(n),
            other => other,
        }
    }

    /// Runs a file with `.`/`source`.
    pub fn source_file(&mut self, path: &[u8], args: Option<Vec<Vec<u8>>>) -> Exec {
        let src = match std::fs::read(std::ffi::OsStr::from_bytes_compat(path)) {
            Ok(s) => s,
            Err(e) => {
                self.error(format!("{}: {e}", lossy(path)));
                return Ok(1);
            }
        };
        let old_pos = args.map(|a| std::mem::replace(&mut self.positional, a));
        self.source_depth += 1;
        let r = self.run_source(&src);
        self.source_depth -= 1;
        if let Some(p) = old_pos {
            self.positional = p;
        }
        match r {
            Err(Flow::Return(n)) => Ok(n),
            other => other,
        }
    }
}

/// Turns a flow that ends only the current command into its status.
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

fn is_root() -> bool {
    oscall::process::linux::effective_user_id() == 0
}

fn quote_for_trace(s: &[u8]) -> Vec<u8> {
    if !s.is_empty()
        && s.iter()
            .all(|&c| c.is_ascii_alphanumeric() || b"-_./=:,+@%".contains(&c))
    {
        return s.to_vec();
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

fn signal_message(sig: i32) -> String {
    let name = match sig {
        1 => "Hangup",
        3 => "Quit",
        4 => "Illegal instruction",
        6 => "Aborted",
        7 => "Bus error",
        8 => "Floating point exception",
        9 => "Killed",
        11 => "Segmentation fault",
        14 => "Alarm clock",
        15 => "Terminated",
        _ => return format!("Signal {sig}\n"),
    };
    format!("{name}\n")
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
