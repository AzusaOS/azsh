//! Redirections: applied to the shell's own descriptors, and undone after
//! a builtin or compound command by restoring copies kept above
//! [`sys::SAVE_FD_BASE`].

use crate::ast::*;
use crate::shell::{Flow, Shell, lossy};
use crate::sys::{self, OpenMode};

/// Position on the shell's stack of saved descriptors. Nested commands
/// may move the actual copies, so keep them in the shell until restored.
pub struct Saved(usize);

/// A background job can read input explicitly supplied to its enclosing
/// compound command. Redirections of other descriptors do not count.
pub(crate) fn redirects_stdin(redirs: &[Redirect]) -> bool {
    redirs.iter().any(|r| {
        r.var.is_none()
            && r.fd.unwrap_or(0) == 0
            && matches!(
                r.op,
                RedirOp::In
                    | RedirOp::ReadWrite
                    | RedirOp::DupIn
                    | RedirOp::HereDoc
                    | RedirOp::HereString
            )
    })
}

/// Linux PIPE_BUF fits even in a one-page empty pipe. Larger documents
/// need a concurrent reader, regardless of the default pipe capacity.
const PIPE_INLINE: usize = 4096;

impl Shell {
    /// Applies `redirs`. With `save`, returns what
    /// [`restore_redirects`](Self::restore_redirects) needs to undo them.
    /// On failure, what was applied is undone and the error reported.
    pub fn apply_redirects(&mut self, redirs: &[Redirect], save: bool) -> Result<Saved, Flow> {
        let saved = Saved(self.saved_fds.len());
        for r in redirs {
            if let Err(f) = self.apply_one(r, save, &saved) {
                self.restore_redirects(saved);
                return Err(f);
            }
        }
        Ok(saved)
    }

    /// Undoes [`apply_redirects`](Self::apply_redirects).
    pub fn restore_redirects(&mut self, saved: Saved) {
        for (fd, copy) in self.saved_fds.drain(saved.0..).rev() {
            match copy {
                Some(c) => {
                    let _ = sys::dup2(c, fd);
                    sys::close(c);
                }
                None => sys::close(fd),
            }
        }
    }

    /// Keep the new descriptors after a successful `exec` redirection,
    /// releasing only the copies made for rollback.
    pub(crate) fn keep_redirects(&mut self, saved: Saved) {
        for (_, copy) in self.saved_fds.drain(saved.0..) {
            if let Some(fd) = copy {
                sys::close(fd);
            }
        }
    }

    fn save_fd(&mut self, fd: i32, save: bool, saved: &Saved) -> Result<(), Flow> {
        // An explicit target can collide with an outer backup even
        // when this command (e.g. exec) does not save its own changes.
        if fd >= sys::SAVE_FD_BASE
            && let Some(index) = self
                .saved_fds
                .iter()
                .position(|&(_, copy)| copy == Some(fd))
        {
            let replacement = sys::dup_above(fd, sys::SAVE_FD_BASE)
                .map_err(|e| self.redirect_fail(b"move saved fd", e))?;
            self.saved_fds[index].1 = Some(replacement);
            sys::close(fd);
        }
        if !save || self.saved_fds[saved.0..].iter().any(|(f, _)| *f == fd) {
            return Ok(());
        }
        let copy = if sys::is_open(fd) {
            Some(
                sys::dup_above(fd, sys::SAVE_FD_BASE)
                    .map_err(|e| self.redirect_fail(b"save fd", e))?,
            )
        } else {
            None
        };
        self.saved_fds.push((fd, copy));
        Ok(())
    }

    /// A moved or closed coprocess descriptor no longer belongs to the
    /// coprocess. Its number can be reused before the child exits.
    fn close_redirect_fd(&mut self, fd: i32) {
        sys::close(fd);
        for coproc in &mut self.coprocs {
            if let Some(index) = coproc.fds.iter().position(|&f| f == fd) {
                coproc.fds[index] = -1;
                let _ = self
                    .vars
                    .set_index(&coproc.name, index as i64, b"-1".to_vec());
            }
        }
    }

    fn redirect_fail(&self, what: &[u8], e: sys::Error) -> Flow {
        self.error(format!("{}: {}", lossy(what), sys::strerror(e)));
        Flow::Error(1)
    }

    /// Allocate a named descriptor in the kernel so concurrent opens
    /// and the descriptor limit are handled by the same operation.
    fn duplicate_named(&mut self, src: i32, what: &[u8], save: bool) -> Result<i32, Flow> {
        let fd = sys::dup_above(src, sys::SAVE_FD_BASE).map_err(|e| {
            let msg = format!(
                "{}: redirection error: cannot duplicate fd: {}\n",
                lossy(self.error_name()),
                sys::strerror(e)
            );
            let _ = sys::write_all(2, msg.as_bytes());
            self.redirect_fail(what, e)
        })?;
        if let Err(e) = sys::set_cloexec(fd, false) {
            sys::close(fd);
            return Err(self.redirect_fail(what, e));
        }
        if save {
            self.saved_fds.push((fd, None));
        }
        Ok(fd)
    }

    /// An empty target list requests a new named descriptor.
    fn open_onto(
        &mut self,
        path: &[u8],
        mode: OpenMode,
        targets: &[i32],
        save: bool,
        saved: &Saved,
    ) -> Result<i32, Flow> {
        if self.opts.noclobber
            && matches!(mode, OpenMode::Truncate)
            && oscall::fs::metadata(path).is_ok_and(|m| m.is_file())
        {
            self.error(format!("{}: cannot overwrite existing file", lossy(path)));
            return Err(Flow::Error(1));
        }
        // An open can itself take a previously closed target number.
        for &t in targets {
            self.save_fd(t, save, saved)?;
        }
        let fd = sys::open(path, mode).map_err(|e| self.redirect_fail(path, e))?;
        if targets.is_empty() {
            let result = self.duplicate_named(fd, path, save);
            sys::close(fd);
            return result;
        }
        for &t in targets {
            if let Err(e) = sys::dup2(fd, t) {
                sys::close(fd);
                return Err(self.redirect_fail(path, e));
            }
        }
        if !targets.contains(&fd) {
            sys::close(fd);
        }
        Ok(targets[0])
    }

    /// `{name}>file`, `{name}>&-`: the descriptor is chosen (the lowest
    /// free from 10) and named by the variable, or the one it names is
    /// closed. Only varredir_close makes the allocation temporary.
    fn apply_var(
        &mut self,
        r: &Redirect,
        name: &[u8],
        save: bool,
        saved: &Saved,
    ) -> Result<(), Flow> {
        let element = if let Some((base, sub)) = crate::vars::split_subscript(name) {
            let word = crate::parser::parse_subscript(sub).ok_or_else(|| {
                self.error(format!("{}: bad array subscript", lossy(name)));
                Flow::Error(1)
            })?;
            Some((base, self.expand_string(&word)?))
        } else {
            None
        };
        let mut chosen = r.clone();
        if matches!(r.op, RedirOp::DupIn | RedirOp::DupOut)
            && let RedirTarget::Word(w) = &r.target
        {
            let expanded = self.expand_redirect_target(w)?;
            if expanded != b"-" {
                chosen.target = RedirTarget::Word(vec![WordPart::Quoted(expanded)]);
            } else {
                let value = match &element {
                    Some((base, sub)) if self.is_assoc(base) => self.var_key(base, sub),
                    Some((base, sub)) => {
                        let index = self
                            .arith(sub)
                            .map_err(|e| self.arith_error("", &e).unwrap_or(Flow::Error(1)))?;
                        self.var_index(base, index)
                    }
                    None => self.var_scalar(name),
                };
                let fd = value
                    .as_deref()
                    .and_then(|v| std::str::from_utf8(v).ok()?.parse::<i32>().ok());
                match fd {
                    Some(fd) if fd >= 0 => {
                        self.save_fd(fd, false, saved)?;
                        self.close_redirect_fd(fd);
                    }
                    _ => {
                        self.error(format!("{}: ambiguous redirect", lossy(name)));
                        return Err(Flow::Error(1));
                    }
                }
                return Ok(());
            }
        }
        let fd = self.apply_fd(&chosen, save && self.shopt.varredir_close, saved)?;
        let value = fd.to_string().into_bytes();
        let bind = |sh: &mut Shell| match element {
            Some((base, sub)) => sh.assign_element(base, &sub, value, false),
            None => sh.set_var(name, value),
        };
        let result = if let Some(command) = self.redirect_command.take() {
            let result = self.assigning_builtin(&command, bind);
            self.redirect_command = Some(command);
            result
        } else {
            bind(self)
        };
        result.inspect_err(|_| {
            sys::close(fd);
            self.error(format!("{}: cannot assign fd to variable", lossy(name)));
        })
    }

    /// A restricted shell's refusal of an output redirection to `name`.
    fn restricted_redirect(&self, name: &[u8]) -> Flow {
        self.error(format!(
            "{}: restricted: cannot redirect output",
            lossy(name)
        ));
        Flow::Error(1)
    }

    fn apply_one(&mut self, r: &Redirect, save: bool, saved: &Saved) -> Result<(), Flow> {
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
            return self.apply_var(r, name, save, saved);
        }
        self.apply_fd(r, save, saved).map(drop)
    }

    fn apply_fd(&mut self, r: &Redirect, save: bool, saved: &Saved) -> Result<i32, Flow> {
        let input = matches!(
            r.op,
            RedirOp::In
                | RedirOp::ReadWrite
                | RedirOp::DupIn
                | RedirOp::HereDoc
                | RedirOp::HereString
        );
        let fd = r.fd.unwrap_or(if input { 0 } else { 1 });
        let named = r.var.is_some();
        let targets: &[i32] = if named { &[] } else { &[fd] };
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
                if r.op != RedirOp::In && self.opts.restricted {
                    return Err(self.restricted_redirect(&path));
                }
                let mode = match r.op {
                    RedirOp::In => OpenMode::Read,
                    RedirOp::Append => OpenMode::Append,
                    RedirOp::ReadWrite => OpenMode::ReadWrite,
                    RedirOp::Clobber => {
                        let nc = std::mem::take(&mut self.opts.noclobber);
                        let res = self.open_onto(&path, OpenMode::Truncate, targets, save, saved);
                        self.opts.noclobber = nc;
                        return res;
                    }
                    _ => OpenMode::Truncate,
                };
                self.open_onto(&path, mode, targets, save, saved)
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
                    self.save_fd(fd, save, saved)?;
                    self.close_redirect_fd(fd);
                    return Ok(fd);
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
                    if r.op == RedirOp::DupOut && r.fd.is_none() && !named {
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
                let fd = if named {
                    self.duplicate_named(src, num, save)?
                } else {
                    self.save_fd(fd, save, saved)?;
                    sys::dup2(src, fd).map_err(|e| self.redirect_fail(num, e))?;
                    fd
                };
                if close_after && src != fd {
                    self.save_fd(src, save, saved)?;
                    self.close_redirect_fd(src);
                }
                Ok(fd)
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
                if !named {
                    self.save_fd(fd, save, saved)?;
                }
                let rd = self.here_pipe(&content)?;
                if named {
                    let result = self.duplicate_named(rd, b"here-document", save);
                    sys::close(rd);
                    return result;
                }
                let res = sys::dup2(rd, fd);
                if rd != fd {
                    sys::close(rd);
                }
                res.map(|_| fd)
                    .map_err(|e| self.redirect_fail(b"here-document", e))
            }
        }
    }

    /// A pipe whose read end yields `content`.
    fn here_pipe(&mut self, content: &[u8]) -> Result<i32, Flow> {
        let (r, w) = sys::pipe().map_err(|e| self.redirect_fail(b"pipe", e))?;
        if content.len() <= PIPE_INLINE {
            let result = sys::write_all(w, content);
            sys::close(w);
            if let Err(e) = result {
                sys::close(r);
                return Err(self.redirect_fail(b"here-document", e));
            }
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
