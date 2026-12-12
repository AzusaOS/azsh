//! Word expansion: tilde, parameters, command substitution, arithmetic,
//! field splitting, file name generation and quote removal, in bash's
//! order.

use crate::arith;
use crate::ast::*;
use crate::glob;
use crate::shell::{Flow, Shell, lossy};
use crate::sys;

/// Fields being built from one or more words.
#[derive(Default)]
struct Fields {
    done: Vec<(Vec<u8>, Vec<u8>)>,
    /// The current field: its text, and its pattern form (quoted bytes
    /// escaped).
    text: Vec<u8>,
    pat: Vec<u8>,
    /// The current field exists, even if empty (something quoted, or
    /// some text, went into it).
    used: bool,
}

impl Fields {
    fn quoted(&mut self, s: &[u8]) {
        self.text.extend_from_slice(s);
        glob::escape(s, &mut self.pat);
        self.used = true;
    }

    /// Unquoted text: globbing applies.
    fn unquoted(&mut self, s: &[u8]) {
        if s.is_empty() {
            return;
        }
        self.text.extend_from_slice(s);
        self.pat.extend_from_slice(s);
        self.used = true;
    }

    fn finish(&mut self, force: bool) {
        if self.used || force {
            self.done.push((
                std::mem::take(&mut self.text),
                std::mem::take(&mut self.pat),
            ));
        }
        self.text.clear();
        self.pat.clear();
        self.used = false;
    }

    /// The result of an unquoted expansion: split on `ifs`.
    fn split(&mut self, s: &[u8], ifs: &[u8]) {
        let is_ws = |c: u8| ifs.contains(&c) && matches!(c, b' ' | b'\t' | b'\n');
        let is_delim = |c: u8| ifs.contains(&c) && !matches!(c, b' ' | b'\t' | b'\n');
        let mut i = 0;
        while i < s.len() {
            let c = s[i];
            if is_ws(c) {
                while i < s.len() && is_ws(s[i]) {
                    i += 1;
                }
                if i < s.len() && is_delim(s[i]) {
                    i += 1;
                    while i < s.len() && is_ws(s[i]) {
                        i += 1;
                    }
                    self.finish(true);
                } else {
                    self.finish(false);
                }
            } else if is_delim(c) {
                i += 1;
                while i < s.len() && is_ws(s[i]) {
                    i += 1;
                }
                self.finish(true);
            } else {
                let start = i;
                while i < s.len() && !ifs.contains(&s[i]) {
                    i += 1;
                }
                self.unquoted(&s[start..i]);
            }
        }
    }
}

struct ShellArith<'a>(&'a mut Shell);

impl arith::Env for ShellArith<'_> {
    fn get(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        self.0.vars.get(name).map(<[u8]>::to_vec)
    }
    fn set(&mut self, name: &[u8], value: i64) -> Result<(), String> {
        self.0
            .vars
            .set(name, value.to_string())
            .map_err(|_| format!("{}: readonly variable", lossy(name)))
    }
}

/// How a word is being expanded.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ctx {
    /// Command arguments: split and globbed.
    Fields,
    /// One string: no splitting, no globbing (assignments, `case` word,
    /// here-documents).
    String,
}

impl Shell {
    /// Evaluates an arithmetic expression.
    pub fn arith(&mut self, expr: &[u8]) -> Result<i64, String> {
        arith::eval(expr, &mut ShellArith(self))
    }

    /// Expands command words into fields.
    pub fn expand_words(&mut self, words: &[Word]) -> Result<Vec<Vec<u8>>, Flow> {
        let mut out = Vec::new();
        for w in words.iter().flat_map(crate::brace::expand) {
            let mut f = Fields::default();
            self.expand_parts(&w, &mut f, Ctx::Fields, false)?;
            f.finish(false);
            for (text, pat) in f.done {
                self.glob_field(text, &pat, &mut out)?;
            }
        }
        Ok(out)
    }

    /// Expands a word to one string, without splitting or globbing.
    pub fn expand_string(&mut self, w: &Word) -> Result<Vec<u8>, Flow> {
        let mut f = Fields::default();
        self.expand_parts(w, &mut f, Ctx::String, false)?;
        Ok(f.text)
    }

    /// Expands a word to a pattern: quoted parts match literally.
    pub fn expand_pattern(&mut self, w: &Word) -> Result<Vec<u8>, Flow> {
        let mut f = Fields::default();
        self.expand_parts(w, &mut f, Ctx::String, false)?;
        Ok(f.pat)
    }

    /// Expands the value of an assignment (tilde after `:` is not done
    /// yet).
    pub fn expand_assignment(&mut self, w: &Word) -> Result<Vec<u8>, Flow> {
        self.expand_string(w)
    }

    /// Expands a redirection target: one field.
    pub fn expand_redirect_target(&mut self, w: &Word) -> Result<Vec<u8>, Flow> {
        let mut fields = self.expand_words(std::slice::from_ref(w))?;
        if fields.len() != 1 {
            self.error("ambiguous redirect");
            return Err(Flow::Error(1));
        }
        Ok(fields.pop().unwrap_or_default())
    }

    fn expand_parts(
        &mut self,
        parts: &[WordPart],
        f: &mut Fields,
        ctx: Ctx,
        in_dq: bool,
    ) -> Result<(), Flow> {
        for part in parts {
            match part {
                WordPart::Lit(s) => {
                    if in_dq {
                        f.quoted(s);
                    } else {
                        f.unquoted(s);
                    }
                }
                WordPart::Quoted(s) => f.quoted(s),
                WordPart::DQuote(inner) => {
                    f.used = true;
                    let only_at = matches!(inner.as_slice(), [WordPart::Param(p)] if p.name == b"@" && p.op == ParamOp::Plain);
                    if only_at && self.positional.is_empty() {
                        // "$@" with no parameters: no field at all.
                        f.used = !f.text.is_empty();
                        continue;
                    }
                    self.expand_parts(inner, f, ctx, true)?;
                }
                WordPart::Tilde(user) => {
                    let home = if user.is_empty() {
                        self.vars.get(b"HOME").map(<[u8]>::to_vec)
                    } else {
                        home_of(user)
                    };
                    match home {
                        Some(h) => f.quoted(&h),
                        None => {
                            f.unquoted(b"~");
                            f.unquoted(user);
                        }
                    }
                }
                WordPart::Param(p) => self.expand_param(p, f, ctx, in_dq)?,
                WordPart::CmdSub(prog) => {
                    let out = self.command_substitution(prog);
                    self.emit(f, &out, ctx, in_dq);
                }
                WordPart::ProcSub(write, prog) => {
                    let path = self.process_substitution(prog, *write)?;
                    f.quoted(&path);
                }
                WordPart::Arith(expr) => {
                    let text = self.expand_string(expr)?;
                    match self.arith(&text) {
                        Ok(v) => self.emit(f, v.to_string().as_bytes(), ctx, in_dq),
                        Err(e) => {
                            self.error(format!("{}: {e}", lossy(text.trim_ascii())));
                            return Err(self.expansion_failure());
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Adds the result of an expansion: split when unquoted in a command
    /// word.
    fn emit(&self, f: &mut Fields, s: &[u8], ctx: Ctx, in_dq: bool) {
        if in_dq {
            f.quoted(s);
        } else if ctx == Ctx::Fields {
            f.split(s, &self.ifs());
        } else {
            // Unquoted, but not split: still a pattern for `case`.
            f.unquoted(s);
            if s.is_empty() {
                f.used = true;
            }
        }
    }

    fn expansion_failure(&self) -> Flow {
        if self.opts.interactive {
            Flow::Error(1)
        } else {
            Flow::Exit(1)
        }
    }

    /// The value of a parameter, `None` when unset.
    pub fn param_value(&self, name: &[u8]) -> Option<Vec<u8>> {
        match name {
            b"?" => Some(self.status.to_string().into_bytes()),
            b"$" => Some(self.pid.to_string().into_bytes()),
            b"#" => Some(self.positional.len().to_string().into_bytes()),
            b"!" => self.last_bg.map(|p| p.to_string().into_bytes()),
            b"0" => Some(self.arg0.clone()),
            b"-" => {
                let mut s = Vec::new();
                for (on, c) in [
                    (self.opts.errexit, b'e'),
                    (self.opts.noglob, b'f'),
                    (self.opts.interactive, b'i'),
                    (self.opts.monitor, b'm'),
                    (self.opts.noexec, b'n'),
                    (self.opts.nounset, b'u'),
                    (self.opts.xtrace, b'x'),
                    (self.opts.noclobber, b'C'),
                ] {
                    if on {
                        s.push(c);
                    }
                }
                Some(s)
            }
            b"@" | b"*" => {
                let sep = self.ifs().first().map_or(Vec::new(), |c| vec![*c]);
                Some(self.positional.join(&sep[..]))
            }
            n if n.iter().all(u8::is_ascii_digit) => {
                let i: usize = std::str::from_utf8(n).ok()?.parse().ok()?;
                self.positional.get(i.checked_sub(1)?).cloned()
            }
            // An array in bash; its first element until arrays exist.
            b"PIPESTATUS" => Some(
                self.pipestatus
                    .first()
                    .copied()
                    .unwrap_or(0)
                    .to_string()
                    .into_bytes(),
            ),
            n => self.vars.get(n).map(<[u8]>::to_vec),
        }
    }

    fn expand_param(
        &mut self,
        p: &Param,
        f: &mut Fields,
        ctx: Ctx,
        in_dq: bool,
    ) -> Result<(), Flow> {
        let name = p.name.as_slice();
        let is_list = name == b"@" || name == b"*";
        let value = self.param_value(name);
        let set = value.is_some() && !(is_list && self.positional.is_empty());
        let empty = value.as_ref().is_none_or(|v| v.is_empty());

        match &p.op {
            ParamOp::Plain => {}
            ParamOp::Length => {
                if value.is_none() && self.opts.nounset && !is_list {
                    return Err(self.unset_error(name));
                }
                let n = if is_list {
                    self.positional.len()
                } else {
                    value
                        .as_ref()
                        .map_or(0, |v| String::from_utf8_lossy(v).chars().count())
                };
                self.emit(f, n.to_string().as_bytes(), ctx, in_dq);
                return Ok(());
            }
            ParamOp::Default(colon, w) | ParamOp::Assign(colon, w) | ParamOp::Error(colon, w) => {
                let missing = !set || (*colon && empty);
                if missing {
                    match &p.op {
                        ParamOp::Default(..) => return self.expand_parts(w, f, ctx, in_dq),
                        ParamOp::Assign(..) => {
                            if !crate::parser::is_name(name) {
                                self.error(format!("${}: cannot assign in this way", lossy(name)));
                                return Err(self.expansion_failure());
                            }
                            let v = self.expand_string(w)?;
                            self.set_var(name, v.clone())?;
                            self.emit(f, &v, ctx, in_dq);
                            return Ok(());
                        }
                        _ => {
                            let msg = self.expand_string(w)?;
                            let msg = if msg.is_empty() {
                                "parameter null or not set".to_string()
                            } else {
                                lossy(&msg).into_owned()
                            };
                            self.error(format!("{}: {msg}", lossy(name)));
                            return Err(self.expansion_failure());
                        }
                    }
                }
            }
            ParamOp::Alternate(colon, w) => {
                let present = set && !(*colon && empty);
                if present {
                    return self.expand_parts(w, f, ctx, in_dq);
                }
                if in_dq {
                    f.used = true;
                }
                return Ok(());
            }
            ParamOp::TrimPrefix(longest, w) | ParamOp::TrimSuffix(longest, w) => {
                let Some(v) = value else {
                    if self.opts.nounset {
                        return Err(self.unset_error(name));
                    }
                    return Ok(());
                };
                let pat = self.expand_pattern(w)?;
                let prefix = matches!(p.op, ParamOp::TrimPrefix(..));
                let out = trim(&v, &pat, prefix, *longest);
                self.emit(f, out, ctx, in_dq);
                return Ok(());
            }
        }

        if !set && self.opts.nounset && !is_list {
            return Err(self.unset_error(name));
        }

        // "$@": one field per parameter.
        if name == b"@" && in_dq && ctx == Ctx::Fields {
            for (i, a) in self.positional.iter().enumerate() {
                if i > 0 {
                    f.finish(true);
                }
                f.quoted(a);
            }
            return Ok(());
        }
        // Unquoted $@ and $*: each parameter split on its own.
        if is_list && !in_dq && ctx == Ctx::Fields {
            let ifs = self.ifs();
            for (i, a) in self.positional.iter().enumerate() {
                if i > 0 {
                    f.finish(false);
                }
                f.split(a, &ifs);
            }
            return Ok(());
        }
        let v = value.unwrap_or_default();
        self.emit(f, &v, ctx, in_dq);
        Ok(())
    }

    fn unset_error(&self, name: &[u8]) -> Flow {
        self.error(format!("{}: unbound variable", lossy(name)));
        self.expansion_failure()
    }

    /// Runs `prog` in a subshell and returns its output, without trailing
    /// newlines. Sets `$?`.
    pub fn command_substitution(&mut self, prog: &Program) -> Vec<u8> {
        let (r, w) = match sys::pipe() {
            Ok(p) => p,
            Err(e) => {
                self.error(format!("pipe: {}", sys::strerror(e)));
                return Vec::new();
            }
        };
        match sys::fork() {
            Err(e) => {
                self.error(format!("fork: {}", sys::strerror(e)));
                sys::close(r);
                sys::close(w);
                Vec::new()
            }
            Ok(None) => {
                self.enter_child();
                sys::close(r);
                let _ = sys::dup2(w, 1);
                sys::close(w);
                let status = match self.run_program(prog) {
                    Ok(s) => s,
                    Err(Flow::Exit(n) | Flow::Return(n) | Flow::Error(n)) => n,
                    Err(_) => self.status,
                };
                self.exit_child(status)
            }
            Ok(Some(pid)) => {
                sys::close(w);
                let mut out = Vec::new();
                let _ = sys::read_to_end(r, &mut out);
                sys::close(r);
                self.status = self.wait_pid(pid);
                while out.last() == Some(&b'\n') {
                    out.pop();
                }
                out
            }
        }
    }
}

impl Shell {
    /// The file name generation options from `shopt` and `GLOBIGNORE`.
    fn glob_opts(&self) -> glob::GlobOpts {
        let o = &self.shopt;
        let ignore = self
            .vars
            .get(b"GLOBIGNORE")
            .map(|v| {
                v.split(|&b| b == b':')
                    .filter(|p| !p.is_empty())
                    .map(<[u8]>::to_vec)
                    .collect()
            })
            .unwrap_or_default();
        glob::GlobOpts {
            extglob: o.extglob,
            nocase: o.nocaseglob,
            dotglob: o.dotglob,
            globstar: o.globstar,
            no_skipdots: !o.globskipdots,
            ignore,
        }
    }

    /// File name generation for one field (`pat` is its pattern form):
    /// the matches, or the field itself, nothing (`nullglob`) or an
    /// error (`failglob`) when there is none.
    fn glob_field(&self, text: Vec<u8>, pat: &[u8], out: &mut Vec<Vec<u8>>) -> Result<(), Flow> {
        if self.opts.noglob || !glob::has_magic_with(pat, self.shopt.extglob) {
            out.push(text);
            return Ok(());
        }
        let matches = glob::glob_with(pat, &self.glob_opts());
        if !matches.is_empty() {
            out.extend(matches);
        } else if self.shopt.failglob {
            self.error(format!("no match: {}", lossy(&text)));
            return Err(self.expansion_failure());
        } else if !self.shopt.nullglob {
            out.push(text);
        }
        Ok(())
    }
}

/// Removes the shortest or longest prefix or suffix of `v` matching `pat`.
/// Cuts only between characters.
fn trim<'a>(v: &'a [u8], pat: &[u8], prefix: bool, longest: bool) -> &'a [u8] {
    let p = glob::Pattern::new(
        pat,
        glob::MatchOpts {
            extglob: true,
            ..glob::MatchOpts::default()
        },
    );
    let (chars, offs) = glob::decode(v);
    let n = chars.len();
    let mut cuts: Box<dyn Iterator<Item = usize>> = if longest {
        Box::new((0..=n).rev())
    } else {
        Box::new(0..=n)
    };
    if prefix {
        cuts.find(|&i| p.matches_chars(&chars[..i]))
            .map_or(v, |i| &v[offs[i]..])
    } else {
        // For a suffix, "shortest" means starting from the end.
        let mut it: Box<dyn Iterator<Item = usize>> = if longest {
            Box::new(0..=n)
        } else {
            Box::new((0..=n).rev())
        };
        it.find(|&i| p.matches_chars(&chars[i..]))
            .map_or(v, |i| &v[..offs[i]])
    }
}

/// The home directory of `user`, from `/etc/passwd`.
fn home_of(user: &[u8]) -> Option<Vec<u8>> {
    let passwd = std::fs::read("/etc/passwd").ok()?;
    passwd.split(|&b| b == b'\n').find_map(|line| {
        let mut f = line.split(|&b| b == b':');
        if f.next()? != user {
            return None;
        }
        f.nth(4).map(<[u8]>::to_vec)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trimming() {
        assert_eq!(trim(b"a.b.c", b"*.", true, false), b"b.c");
        assert_eq!(trim(b"a.b.c", b"*.", true, true), b"c");
        assert_eq!(trim(b"a.b.c", b".*", false, false), b"a.b");
        assert_eq!(trim(b"a.b.c", b".*", false, true), b"a");
        assert_eq!(trim(b"abc", b"x", true, false), b"abc");
    }

    #[test]
    fn splitting() {
        let mut f = Fields::default();
        f.split(b"  a b\t c ", b" \t\n");
        f.finish(false);
        let got: Vec<_> = f.done.into_iter().map(|x| x.0).collect();
        assert_eq!(got, vec![b"a".to_vec(), b"b".to_vec(), b"c".to_vec()]);

        let mut f = Fields::default();
        f.split(b"a,,b", b",");
        f.finish(false);
        let got: Vec<_> = f.done.into_iter().map(|x| x.0).collect();
        assert_eq!(got, vec![b"a".to_vec(), b"".to_vec(), b"b".to_vec()]);
    }
}
