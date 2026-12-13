//! Redirections: applied to the shell's own descriptors, and undone after
//! a builtin or compound command by restoring copies kept above
//! [`sys::SAVE_FD_BASE`].

use crate::ast::*;
use crate::shell::{Flow, Shell, lossy};
use crate::sys::{self, OpenMode};

/// Puts back the standard output a function substitution replaced.
fn restore_stdout(file: i32, saved: Option<i32>) {
    match saved {
        Some(s) => {
            let _ = sys::dup2(s, 1);
            sys::close(s);
        }
        None => sys::close(1),
    }
    let _ = file;
}

/// What to restore: a descriptor, and the copy of what it was (`None`:
/// it was closed).
pub type Saved = Vec<(i32, Option<i32>)>;

/// Here-documents up to this size are written into the pipe at once; a
/// larger one is written by a child, so the pipe cannot fill up.
const PIPE_INLINE: usize = 60 * 1024;

impl Shell {
    /// `${ list; }` (`reply` false): runs `prog` in the shell as a function
    /// body (`local`, `return`), its standard output going to an
    /// anonymous file; the output without its final newlines. With
    /// `reply`, `${| list; }`: the value `prog` leaves in its own `REPLY`.
    pub(crate) fn function_substitution(
        &mut self,
        prog: &Program,
        reply: bool,
    ) -> Result<Vec<u8>, Flow> {
        let mut capture = None;
        if !reply {
            let file = match sys::memfd() {
                Ok(fd) => fd,
                Err(e) => {
                    self.error(format!("memfd: {}", sys::strerror(e)));
                    return Ok(Vec::new());
                }
            };
            let saved = sys::dup_above(1, sys::SAVE_FD_BASE).ok();
            let _ = sys::dup2(file, 1);
            capture = Some((file, saved));
        }
        self.vars.push_scope();
        self.func_depth += 1;
        if reply {
            self.vars.make_local(b"REPLY");
        }
        // `set -e` is off in it, as in a command substitution (unless
        // `inherit_errexit` or POSIX mode), and back on after.
        let errexit = self.opts.errexit;
        if !self.shopt.inherit_errexit && !self.opts.posix {
            self.opts.errexit = false;
        }
        let r = self.run_program(prog);
        self.opts.errexit = errexit;
        let value = if reply {
            self.vars
                .get(b"REPLY")
                .map(<[u8]>::to_vec)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        self.func_depth -= 1;
        self.vars.pop_scope();
        let status = match r {
            Ok(s) | Err(Flow::Return(s)) => s,
            Err(f) => {
                if let Some((file, saved)) = capture {
                    restore_stdout(file, saved);
                }
                return Err(f);
            }
        };
        self.subst_status = status;
        if !self.opts.posix {
            self.status = status;
        }
        self.substs_run += 1;
        let Some((file, saved)) = capture else {
            return Ok(value);
        };
        restore_stdout(file, saved);
        let mut out = Vec::new();
        let _ = sys::rewind(file);
        let _ = sys::read_to_end(file, &mut out);
        sys::close(file);
        while out.last() == Some(&b'\n') {
            out.pop();
        }
        Ok(out)
    }

    /// Applies `redirs`. With `save`, returns what
    /// [`restore_redirects`](Self::restore_redirects) needs to undo them.
    /// On failure, what was applied is undone and the error reported.
    pub fn apply_redirects(&mut self, redirs: &[Redirect], save: bool) -> Result<Saved, Flow> {
        let mut saved = Saved::new();
        for r in redirs {
            if let Err(f) = self.apply_one(r, save, &mut saved) {
                self.restore_redirects(saved);
                return Err(f);
            }
        }
        Ok(saved)
    }

    /// Undoes [`apply_redirects`](Self::apply_redirects).
    pub fn restore_redirects(&mut self, saved: Saved) {
        for (fd, copy) in saved.into_iter().rev() {
            match copy {
                Some(c) => {
                    let _ = sys::dup2(c, fd);
                    sys::close(c);
                }
                None => sys::close(fd),
            }
        }
    }

    fn save_fd(&self, fd: i32, save: bool, saved: &mut Saved) {
        if !save || saved.iter().any(|(f, _)| *f == fd) {
            return;
        }
        let copy = if sys::is_open(fd) {
            sys::dup_above(fd, sys::SAVE_FD_BASE).ok()
        } else {
            None
        };
        saved.push((fd, copy));
    }

    fn redirect_fail(&self, what: &[u8], e: sys::Error) -> Flow {
        self.error(format!("{}: {}", lossy(what), sys::strerror(e)));
        Flow::Error(1)
    }

    fn open_onto(
        &mut self,
        path: &[u8],
        mode: OpenMode,
        targets: &[i32],
        save: bool,
        saved: &mut Saved,
    ) -> Result<(), Flow> {
        if self.opts.noclobber
            && matches!(mode, OpenMode::Truncate)
            && oscall::fs::metadata(path).is_ok_and(|m| m.is_file())
        {
            self.error(format!("{}: cannot overwrite existing file", lossy(path)));
            return Err(Flow::Error(1));
        }
        let fd = sys::open(path, mode).map_err(|e| self.redirect_fail(path, e))?;
        for &t in targets {
            self.save_fd(t, save, saved);
            if let Err(e) = sys::dup2(fd, t) {
                sys::close(fd);
                return Err(self.redirect_fail(path, e));
            }
        }
        if !targets.contains(&fd) {
            sys::close(fd);
        }
        Ok(())
    }

    /// `{name}>file`, `{name}>&-`: the descriptor is chosen (the lowest
    /// free from 10) and named by the variable, or the one it names is
    /// closed. It stays open after the command.
    fn apply_var(&mut self, r: &Redirect, name: &[u8], saved: &mut Saved) -> Result<(), Flow> {
        if matches!(r.op, RedirOp::DupIn | RedirOp::DupOut)
            && let RedirTarget::Word(w) = &r.target
            && self.expand_redirect_target(w)? == b"-"
        {
            let fd = self
                .vars
                .get(name)
                .and_then(|v| std::str::from_utf8(v).ok()?.parse::<i32>().ok());
            match fd {
                Some(fd) if fd >= 0 => sys::close(fd),
                _ => {
                    let v = self.vars.get(name).unwrap_or_default().to_vec();
                    self.error(format!("{}: ambiguous redirect", lossy(&v)));
                    return Err(Flow::Error(1));
                }
            }
            return Ok(());
        }
        let mut fd = sys::SAVE_FD_BASE;
        while sys::is_open(fd) {
            fd += 1;
        }
        let chosen = Redirect {
            fd: Some(fd),
            var: None,
            op: r.op,
            target: r.target.clone(),
            line: r.line,
        };
        self.apply_one(&chosen, false, saved)?;
        self.set_var(name, fd.to_string().into_bytes())
    }

    /// A restricted shell's refusal of an output redirection to `name`.
    fn restricted_redirect(&self, name: &[u8]) -> Flow {
        self.error(format!(
            "{}: restricted: cannot redirect output",
            lossy(name)
        ));
        Flow::Error(1)
    }

    fn apply_one(&mut self, r: &Redirect, save: bool, saved: &mut Saved) -> Result<(), Flow> {
        let output = matches!(
            r.op,
            RedirOp::Out
                | RedirOp::Clobber
                | RedirOp::Append
                | RedirOp::ReadWrite
                | RedirOp::OutErr
                | RedirOp::AppendErr
        );
        if let Some(name) = &r.var {
            if output && self.opts.restricted {
                return Err(self.restricted_redirect(name));
            }
            return self.apply_var(r, name, saved);
        }
        let input = matches!(
            r.op,
            RedirOp::In
                | RedirOp::ReadWrite
                | RedirOp::DupIn
                | RedirOp::HereDoc
                | RedirOp::HereString
        );
        let fd = r.fd.unwrap_or(if input { 0 } else { 1 });
        let word = match &r.target {
            RedirTarget::Word(w) => Some(w),
            RedirTarget::HereDoc(..) => None,
        };
        match r.op {
            RedirOp::In
            | RedirOp::Out
            | RedirOp::Clobber
            | RedirOp::Append
            | RedirOp::ReadWrite => {
                let path =
                    self.expand_redirect_target(word.expect("file redirection has a word"))?;
                if output && self.opts.restricted {
                    return Err(self.restricted_redirect(&path));
                }
                let mode = match r.op {
                    RedirOp::In => OpenMode::Read,
                    RedirOp::Append => OpenMode::Append,
                    RedirOp::ReadWrite => OpenMode::ReadWrite,
                    RedirOp::Clobber => {
                        let nc = std::mem::take(&mut self.opts.noclobber);
                        let res = self.open_onto(&path, OpenMode::Truncate, &[fd], save, saved);
                        self.opts.noclobber = nc;
                        return res;
                    }
                    _ => OpenMode::Truncate,
                };
                self.open_onto(&path, mode, &[fd], save, saved)
            }
            RedirOp::OutErr | RedirOp::AppendErr => {
                let path =
                    self.expand_redirect_target(word.expect("file redirection has a word"))?;
                if self.opts.restricted {
                    return Err(self.restricted_redirect(&path));
                }
                let mode = if r.op == RedirOp::AppendErr {
                    OpenMode::Append
                } else {
                    OpenMode::Truncate
                };
                self.open_onto(&path, mode, &[1, 2], save, saved)
            }
            RedirOp::DupIn | RedirOp::DupOut => {
                let target =
                    self.expand_redirect_target(word.expect("dup redirection has a word"))?;
                if target == b"-" {
                    self.save_fd(fd, save, saved);
                    sys::close(fd);
                    self.coproc_fd_closed(fd);
                    return Ok(());
                }
                let (num, close_after) = match target.strip_suffix(b"-") {
                    Some(n) => (n, true),
                    None => (&target[..], false),
                };
                // Digits only: `-1` is a word (bash).
                let Some(src) = std::str::from_utf8(num)
                    .ok()
                    .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|s| s.parse::<i32>().ok())
                else {
                    if r.op == RedirOp::DupOut && r.fd.is_none() {
                        if self.opts.restricted {
                            return Err(self.restricted_redirect(&target));
                        }
                        // `>&file`: both outputs to a file.
                        return self.open_onto(&target, OpenMode::Truncate, &[1, 2], save, saved);
                    }
                    self.error(format!("{}: ambiguous redirect", lossy(&target)));
                    return Err(Flow::Error(1));
                };
                if !sys::is_open(src) {
                    // The word as written (`$a: Bad file descriptor`).
                    let text = word.map_or_else(|| src.to_string(), crate::print::word);
                    self.error(format!("{text}: Bad file descriptor"));
                    return Err(Flow::Error(1));
                }
                self.save_fd(fd, save, saved);
                if let Err(e) = sys::dup2(src, fd) {
                    return Err(self.redirect_fail(num, e));
                }
                if close_after && src != fd {
                    self.save_fd(src, save, saved);
                    sys::close(src);
                    self.coproc_fd_closed(src);
                }
                Ok(())
            }
            RedirOp::HereString | RedirOp::HereDoc => {
                let content = match &r.target {
                    RedirTarget::Word(w) => {
                        let mut s = self.expand_string(w)?;
                        s.push(b'\n');
                        s
                    }
                    RedirTarget::HereDoc(body, _) => {
                        let body = body.borrow().word.clone();
                        self.expand_string(&body)?
                    }
                };
                let rd = self.here_pipe(&content)?;
                self.save_fd(fd, save, saved);
                let res = sys::dup2(rd, fd);
                if rd != fd {
                    sys::close(rd);
                }
                res.map_err(|e| self.redirect_fail(b"here-document", e))
            }
        }
    }

    /// A pipe whose read end yields `content`.
    fn here_pipe(&mut self, content: &[u8]) -> Result<i32, Flow> {
        let (r, w) = sys::pipe().map_err(|e| self.redirect_fail(b"pipe", e))?;
        if content.len() <= PIPE_INLINE {
            let _ = sys::write_all(w, content);
            sys::close(w);
            return Ok(r);
        }
        match sys::fork() {
            Ok(Some(_pid)) => {
                // The writer is reaped with the other children.
                sys::close(w);
                Ok(r)
            }
            Ok(None) => {
                sys::close(r);
                let _ = sys::write_all(w, content);
                sys::exit(0)
            }
            Err(e) => {
                sys::close(r);
                sys::close(w);
                Err(self.redirect_fail(b"fork", e))
            }
        }
    }
}
