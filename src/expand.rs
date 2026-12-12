//! Word expansion: tilde, parameters, command substitution, arithmetic,
//! field splitting, file name generation and quote removal, in bash's
//! order.

use crate::arith;
use crate::ast::*;
use crate::glob;
use crate::parser::is_name;
use crate::shell::{Flow, Shell, lossy};
use crate::sys;

/// What a parameter names, after `${!x}` indirection.
struct Target {
    name: Vec<u8>,
    index: Option<Sel>,
}

/// A subscript, expanded.
enum Sel {
    At,
    Star,
    /// An index or key, not evaluated yet.
    Text(Vec<u8>),
}

/// The value of a parameter, before its operator.
enum PVal {
    /// One value; `None` when unset.
    One(Option<Vec<u8>>),
    /// `$@`, `$*`, `${a[@]}`, `${a[*]}` (the bool: `*`).
    List(Vec<Vec<u8>>, bool),
}

/// Applies `f` to every value that is set.
fn map_pval(v: PVal, f: impl Fn(&[u8]) -> Vec<u8>) -> PVal {
    match v {
        PVal::One(v) => PVal::One(v.map(|v| f(&v))),
        PVal::List(items, star) => PVal::List(items.iter().map(|v| f(v)).collect(), star),
    }
}

/// `name` or `name[sub]`, for messages.
fn target_text(t: &Target) -> Vec<u8> {
    let mut s = t.name.clone();
    match &t.index {
        None => return s,
        Some(Sel::At) => s.extend_from_slice(b"[@]"),
        Some(Sel::Star) => s.extend_from_slice(b"[*]"),
        Some(Sel::Text(x)) => {
            s.push(b'[');
            s.extend_from_slice(x);
            s.push(b']');
        }
    }
    s
}

/// A piece of the replacement of `${v/pat/rep}`.
enum RepPiece {
    Text(Vec<u8>),
    /// `&`: the matched text.
    Match,
}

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
    /// A `"${a[@]}"` with no elements was just expanded.
    at_empty: bool,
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
        self.0.var_scalar(name)
    }
    fn set(&mut self, name: &[u8], value: i64) -> Result<(), String> {
        self.0
            .vars
            .set(name, value.to_string())
            .map_err(|_| format!("{}: readonly variable", lossy(name)))
    }
    fn get_elem(&mut self, name: &[u8], sub: &[u8]) -> Result<Option<Vec<u8>>, String> {
        if self.0.is_assoc(name) {
            return Ok(self.0.vars.get_key(name, sub).map(<[u8]>::to_vec));
        }
        let i = arith::eval(sub, self)?;
        Ok(self.0.var_index(name, i))
    }
    fn set_elem(&mut self, name: &[u8], sub: &[u8], value: i64) -> Result<(), String> {
        let v = value.to_string().into_bytes();
        let r = if self.0.is_assoc(name) {
            self.0.vars.set_key(name, sub.to_vec(), v)
        } else {
            let i = arith::eval(sub, self)?;
            self.0.vars.set_index(name, i, v)
        };
        r.map_err(|e| match e {
            crate::vars::VarError::ReadOnly => format!("{}: readonly variable", lossy(name)),
            crate::vars::VarError::BadSubscript => {
                format!("{}[{}]: bad array subscript", lossy(name), lossy(sub))
            }
        })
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
        let braces = self.opts.braceexpand;
        let words = words.iter().flat_map(|w| {
            if braces {
                crate::brace::expand(w)
            } else {
                vec![w.clone()]
            }
        });
        for w in words {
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
                    let was_used = f.used;
                    f.used = true;
                    f.at_empty = false;
                    self.expand_parts(inner, f, ctx, true)?;
                    if f.at_empty && matches!(inner.as_slice(), [WordPart::Param(_)]) {
                        // "$@", "${a[@]}" with no elements: no field at all.
                        f.used = was_used || !f.text.is_empty();
                    }
                    f.at_empty = false;
                }
                // `"${x-~}"`: no tilde expansion in double quotes.
                WordPart::Tilde(user) if in_dq => {
                    f.quoted(b"~");
                    f.quoted(user);
                }
                WordPart::Tilde(user) => {
                    let home = if user.is_empty() {
                        self.vars.get(b"HOME").map(<[u8]>::to_vec)
                    } else if user == b"+" {
                        self.vars.get(b"PWD").map(<[u8]>::to_vec)
                    } else if user == b"-" {
                        self.vars.get(b"OLDPWD").map(<[u8]>::to_vec)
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
                WordPart::Assign(a) => {
                    let text = self.decl_assign_text(a)?;
                    f.quoted(&text);
                }
                WordPart::CmdSub(prog) => {
                    let out = self.command_substitution(prog);
                    self.emit(f, &out, ctx, in_dq);
                }
                WordPart::ProcSub(write, prog) => {
                    let path = self.process_substitution(prog, *write)?;
                    f.quoted(&path);
                }
                WordPart::Arith(expr) | WordPart::OldArith(expr) => {
                    let text = self.expand_string(expr)?;
                    match self.arith(&text) {
                        Ok(v) => self.emit(f, v.to_string().as_bytes(), ctx, in_dq),
                        Err(e) => {
                            self.error(format!("{}: {e}", lossy(text.trim_ascii_start())));
                            return Err(self.discard_posix_fatal());
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Adds the result of an expansion: split when unquoted in a command
    /// word.
    /// The word of `${x-word}` / `${x+word}`: unquoted, its text is
    /// split as the rest of the expansion (`${p-/bin:/usr/bin}` with
    /// `IFS=:` is two fields).
    fn expand_operand(
        &mut self,
        w: &[WordPart],
        f: &mut Fields,
        ctx: Ctx,
        in_dq: bool,
    ) -> Result<(), Flow> {
        if in_dq || ctx != Ctx::Fields {
            return self.expand_parts(w, f, ctx, in_dq);
        }
        for part in w {
            match part {
                WordPart::Lit(s) => self.emit(f, s, ctx, false),
                p => self.expand_parts(std::slice::from_ref(p), f, ctx, false)?,
            }
        }
        Ok(())
    }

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

    /// The value of a parameter, `None` when unset: a special parameter,
    /// a positional one, or a variable (element 0 of an array).
    pub fn param_value(&self, name: &[u8]) -> Option<Vec<u8>> {
        match name {
            b"?" => Some(self.status.to_string().into_bytes()),
            b"$" => Some(self.pid.to_string().into_bytes()),
            b"#" => Some(self.positional.len().to_string().into_bytes()),
            b"!" => self.last_bg.map(|p| p.to_string().into_bytes()),
            b"0" => Some(self.arg0.clone()),
            b"-" => Some(crate::builtins::dash_flags(self)),
            b"@" | b"*" => {
                let sep = self.ifs().first().map_or(Vec::new(), |c| vec![*c]);
                Some(self.positional.join(&sep[..]))
            }
            n if n.iter().all(u8::is_ascii_digit) => {
                let i: usize = std::str::from_utf8(n).ok()?.parse().ok()?;
                self.positional.get(i.checked_sub(1)?).cloned()
            }
            n => self.var_scalar(n),
        }
    }

    /// The name and subscript a parameter expansion reads, after `${!x}`
    /// indirection.
    fn param_target(&mut self, p: &Param) -> Result<Target, Flow> {
        let index = match &p.index {
            None => None,
            Some(Subscript::At) => Some(Sel::At),
            Some(Subscript::Star) => Some(Sel::Star),
            Some(Subscript::Expr(w)) => Some(Sel::Text(self.expand_string(w)?)),
        };
        let t = Target {
            name: p.name.clone(),
            index,
        };
        if !p.indirect {
            return Ok(t);
        }
        let r = match self.lookup(&t)? {
            PVal::One(v) => v,
            PVal::List(items, _) => (!items.is_empty()).then(|| items.join(&b' ')),
        };
        let Some(r) = r.filter(|r| !r.is_empty()) else {
            self.error(format!("{}: invalid indirect expansion", lossy(&p.name)));
            return Err(self.discard(false));
        };
        if let Some((base, sub)) = crate::vars::split_subscript(&r)
            && is_name(base)
        {
            return Ok(Target {
                name: base.to_vec(),
                index: Some(match sub {
                    b"@" => Sel::At,
                    b"*" => Sel::Star,
                    s => Sel::Text(s.to_vec()),
                }),
            });
        }
        let special = r.len() == 1 && b"@*#?-$!0".contains(&r[0]);
        if is_name(&r) || special || r.iter().all(u8::is_ascii_digit) {
            return Ok(Target {
                name: r,
                index: None,
            });
        }
        let msg = format!("{}: invalid variable name", lossy(&r));
        Err(self.report_error(msg).unwrap_or(Flow::Discard(false)))
    }

    /// One element of an array: by key, or by arithmetic index.
    fn element(&mut self, name: &[u8], sub: &[u8]) -> Result<Option<Vec<u8>>, Flow> {
        if self.is_assoc(name) {
            return Ok(self.with_value(name, |v| match v {
                Some(crate::vars::Value::Assoc(a)) => a.get(sub).map(<[u8]>::to_vec),
                _ => None,
            }));
        }
        let i = match self.arith(sub) {
            Ok(i) => i,
            Err(e) => {
                self.error(format!("{}: {e}", lossy(sub.trim_ascii_start())));
                return Err(self.discard(true));
            }
        };
        if i < 0 {
            let end = self.with_value(name, |v| match v {
                Some(crate::vars::Value::Indexed(m)) => m.keys().next_back().map_or(0, |k| k + 1),
                Some(_) => 1,
                None => 0,
            });
            if end + i < 0 {
                if end > 0
                    && let Some(f) =
                        self.report_error(format!("{}: bad array subscript", lossy(name)))
                {
                    return Err(f);
                }
                return Ok(None);
            }
        }
        Ok(self.var_index(name, i))
    }

    /// The value(s) of a target.
    fn lookup(&mut self, t: &Target) -> Result<PVal, Flow> {
        let name = t.name.as_slice();
        Ok(match &t.index {
            None if name == b"@" || name == b"*" => {
                PVal::List(self.positional.clone(), name == b"*")
            }
            None => PVal::One(self.param_value(name)),
            Some(Sel::At) => PVal::List(self.var_values(name).unwrap_or_default(), false),
            Some(Sel::Star) => PVal::List(self.var_values(name).unwrap_or_default(), true),
            Some(Sel::Text(sub)) => PVal::One(self.element(name, sub)?),
        })
    }

    /// Adds a list of values: separate fields in `"${a[@]}"`, joined in
    /// `"${a[*]}"`, each split when unquoted.
    fn emit_list(&self, f: &mut Fields, items: &[Vec<u8>], star: bool, ctx: Ctx, in_dq: bool) {
        if in_dq && ctx == Ctx::Fields && !star {
            if items.is_empty() {
                f.at_empty = true;
            }
            for (i, a) in items.iter().enumerate() {
                if i > 0 {
                    f.finish(true);
                }
                f.quoted(a);
            }
            return;
        }
        if !in_dq && ctx == Ctx::Fields {
            let ifs = self.ifs();
            for (i, a) in items.iter().enumerate() {
                if i > 0 {
                    f.finish(false);
                }
                f.split(a, &ifs);
            }
            return;
        }
        let sep = if star {
            match self.vars.get(b"IFS") {
                Some(ifs) => ifs.first().map_or(Vec::new(), |c| vec![*c]),
                None => b" ".to_vec(),
            }
        } else {
            b" ".to_vec()
        };
        self.emit(f, &items.join(&sep[..]), ctx, in_dq);
    }

    fn emit_pval(&self, f: &mut Fields, v: PVal, ctx: Ctx, in_dq: bool) {
        match v {
            PVal::One(v) => self.emit(f, &v.unwrap_or_default(), ctx, in_dq),
            PVal::List(items, star) => self.emit_list(f, &items, star, ctx, in_dq),
        }
    }

    fn expand_param(
        &mut self,
        p: &Param,
        f: &mut Fields,
        ctx: Ctx,
        in_dq: bool,
    ) -> Result<(), Flow> {
        match &p.op {
            ParamOp::Names(at) => {
                let mut names: Vec<Vec<u8>> = self
                    .vars
                    .iter()
                    .filter(|(k, v)| k.starts_with(&p.name) && (v.value.is_some() || v.dynamic))
                    .map(|(k, _)| k.clone())
                    .collect();
                names.sort();
                self.emit_list(f, &names, !at, ctx, in_dq);
                return Ok(());
            }
            ParamOp::Bad(text) => {
                self.error(format!("{}: bad substitution", lossy(text)));
                return Err(self.discard_posix_fatal());
            }
            ParamOp::Keys => {
                let keys = self.var_keys(&p.name);
                let star = p.index == Some(Subscript::Star);
                self.emit_list(f, &keys, star, ctx, in_dq);
                return Ok(());
            }
            _ => {}
        }
        let t = self.param_target(p)?;
        if let ParamOp::Substring(off, len) = &p.op {
            let v = self.substring(&t, off, len.as_ref())?;
            self.emit_pval(f, v, ctx, in_dq);
            return Ok(());
        }
        let val = self.lookup(&t)?;
        let name = t.name.as_slice();
        let is_list = matches!(val, PVal::List(..));
        let (set, empty) = match &val {
            PVal::One(v) => (v.is_some(), v.as_ref().is_none_or(|v| v.is_empty())),
            PVal::List(items, _) => (
                !items.is_empty(),
                items.len() <= 1 && items.iter().all(|i| i.is_empty()),
            ),
        };

        let val = match &p.op {
            ParamOp::Plain
            | ParamOp::Names(_)
            | ParamOp::Keys
            | ParamOp::Substring(..)
            | ParamOp::Bad(_) => val,
            ParamOp::Length => {
                let n = match &val {
                    PVal::One(None) if self.opts.nounset => {
                        return Err(self.unset_error(&target_text(&t)));
                    }
                    PVal::One(v) => v
                        .as_ref()
                        .map_or(0, |v| String::from_utf8_lossy(v).chars().count()),
                    PVal::List(items, _) => items.len(),
                };
                self.emit(f, n.to_string().as_bytes(), ctx, in_dq);
                return Ok(());
            }
            ParamOp::Default(colon, w) | ParamOp::Assign(colon, w) | ParamOp::Error(colon, w) => {
                let missing = !set || (*colon && empty);
                if !missing {
                    val
                } else {
                    match &p.op {
                        ParamOp::Default(..) => return self.expand_operand(w, f, ctx, in_dq),
                        ParamOp::Assign(..) => {
                            let v = self.expand_string(w)?;
                            match &t.index {
                                None if is_name(name) => self.assign_scalar(name, v, false)?,
                                Some(Sel::Text(sub)) => self.assign_element(name, sub, v, false)?,
                                _ => {
                                    self.error(format!(
                                        "${}: cannot assign in this way",
                                        lossy(name)
                                    ));
                                    return Err(self.discard(false));
                                }
                            }
                            // The value as stored (attributes applied).
                            let v = self.lookup(&t)?;
                            self.emit_pval(f, v, ctx, in_dq);
                            return Ok(());
                        }
                        _ => {
                            let msg = self.expand_string(w)?;
                            let msg = if msg.is_empty() {
                                "parameter null or not set".to_string()
                            } else {
                                lossy(&msg).into_owned()
                            };
                            self.error(format!("{}: {msg}", lossy(&target_text(&t))));
                            return Err(self.fatal());
                        }
                    }
                }
            }
            ParamOp::Alternate(colon, w) => {
                let present = set && !(*colon && empty);
                if present {
                    return self.expand_operand(w, f, ctx, in_dq);
                }
                if in_dq {
                    f.used = true;
                }
                return Ok(());
            }
            ParamOp::TrimPrefix(longest, w) | ParamOp::TrimSuffix(longest, w) => {
                if matches!(val, PVal::One(None)) && self.opts.nounset {
                    return Err(self.unset_error(&target_text(&t)));
                }
                let pat = self.expand_pattern(w)?;
                let prefix = matches!(p.op, ParamOp::TrimPrefix(..));
                let o = self.op_opts(false);
                map_pval(val, |v| trim(v, &pat, prefix, *longest, o).to_vec())
            }
            ParamOp::Replace(mode, pw, rw) => {
                if matches!(val, PVal::One(None)) && self.opts.nounset {
                    return Err(self.unset_error(&target_text(&t)));
                }
                let pat = self.expand_pattern(pw)?;
                let rep = match rw {
                    Some(w) => self.replacement(w)?,
                    None => Vec::new(),
                };
                let o = self.op_opts(self.shopt.nocasematch);
                map_pval(val, |v| replace(v, &pat, &rep, *mode, o))
            }
            ParamOp::Case(op, all, w) => {
                if matches!(val, PVal::One(None)) && self.opts.nounset {
                    return Err(self.unset_error(&target_text(&t)));
                }
                let pat = self.expand_pattern(w)?;
                map_pval(val, |v| case_map(v, *op, *all, &pat))
            }
            ParamOp::Transform(c) => match self.transform(&t, val, *c)? {
                Some(v) => v,
                None => return Ok(()),
            },
        };

        if !set && self.opts.nounset && !is_list {
            return Err(self.unset_error(&target_text(&t)));
        }
        self.emit_pval(f, val, ctx, in_dq);
        Ok(())
    }

    /// The replacement of `${v/pat/rep}`: text, and where an unquoted
    /// `&` puts the matched text (bash 5.2's `patsub_replacement`).
    fn replacement(&mut self, w: &Word) -> Result<Vec<RepPiece>, Flow> {
        let mut out = Vec::new();
        for part in w {
            let unquoted = !matches!(part, WordPart::Quoted(_) | WordPart::DQuote(_));
            let text = self.expand_string(&vec![part.clone()])?;
            if !unquoted {
                out.push(RepPiece::Text(text));
                continue;
            }
            for (i, piece) in text.split(|&b| b == b'&').enumerate() {
                if i > 0 {
                    out.push(RepPiece::Match);
                }
                out.push(RepPiece::Text(piece.to_vec()));
            }
        }
        Ok(out)
    }

    /// `${name:off:len}`.
    fn substring(&mut self, t: &Target, off: &Word, len: Option<&Word>) -> Result<PVal, Flow> {
        let num = |sh: &mut Shell, w: &Word| -> Result<i64, Flow> {
            let text = sh.expand_string(w)?;
            sh.arith(&text).map_err(|e| {
                sh.error(format!(
                    "{}: {}: {e}",
                    lossy(&t.name),
                    lossy(text.trim_ascii_start())
                ));
                sh.discard(false)
            })
        };
        let off = num(self, off)?;
        let len = match len {
            Some(w) => Some(num(self, w)?),
            None => None,
        };
        let name = t.name.as_slice();
        let neg_len = |sh: &Shell, l: i64| {
            sh.error(format!("{l}: substring expression < 0"));
            sh.discard(false)
        };
        let list = |items: Vec<Vec<u8>>, start: i64| -> Result<Vec<Vec<u8>>, i64> {
            let n = items.len() as i64;
            let start = if start < 0 { n + start } else { start };
            if start < 0 || start >= n {
                return Ok(Vec::new());
            }
            let end = match len {
                None => n,
                Some(l) if l < 0 => return Err(l),
                Some(l) => n.min(start.saturating_add(l)),
            };
            Ok(items[start as usize..end as usize].to_vec())
        };
        match &t.index {
            None if name == b"@" || name == b"*" => {
                let mut items = vec![self.arg0.clone()];
                items.extend(self.positional.iter().cloned());
                match list(items, off) {
                    Ok(v) => Ok(PVal::List(v, name == b"*")),
                    Err(l) => Err(neg_len(self, l)),
                }
            }
            Some(sel @ (Sel::At | Sel::Star)) => {
                let star = matches!(sel, Sel::Star);
                let r = self.with_value(name, |v| match v {
                    None => Ok(Vec::new()),
                    Some(crate::vars::Value::Indexed(m)) => {
                        let top = m.keys().next_back().map_or(0, |k| k + 1);
                        let start = if off < 0 { top + off } else { off };
                        if start < 0 {
                            return Ok(Vec::new());
                        }
                        let it = m.range(start..).map(|(_, v)| v.clone());
                        match len {
                            None => Ok(it.collect()),
                            Some(l) if l < 0 => Err(l),
                            Some(l) => Ok(it.take(l as usize).collect()),
                        }
                    }
                    Some(v) => list(v.values(), off),
                });
                match r {
                    Ok(v) => Ok(PVal::List(v, star)),
                    Err(l) => Err(neg_len(self, l)),
                }
            }
            _ => {
                let PVal::One(v) = self.lookup(t)? else {
                    return Ok(PVal::One(None));
                };
                let Some(v) = v else {
                    if self.opts.nounset {
                        return Err(self.unset_error(&target_text(t)));
                    }
                    return Ok(PVal::One(None));
                };
                let bounds = char_bounds(&v);
                let n = bounds.len() as i64 - 1;
                let start = if off < 0 { n + off } else { off };
                if start < 0 || start > n {
                    return Ok(PVal::One(Some(Vec::new())));
                }
                let end = match len {
                    None => n,
                    Some(l) if l < 0 => {
                        let e = n + l;
                        if e < start {
                            return Err(neg_len(self, l));
                        }
                        e
                    }
                    Some(l) => n.min(start.saturating_add(l)),
                };
                Ok(PVal::One(Some(
                    v[bounds[start as usize]..bounds[end as usize]].to_vec(),
                )))
            }
        }
    }

    /// `${name@X}`. `None`: nothing to add.
    fn transform(&mut self, t: &Target, val: PVal, c: u8) -> Result<Option<PVal>, Flow> {
        let name = t.name.as_slice();
        Ok(Some(match c {
            b'Q' => map_pval(val, crate::params::quote_q),
            b'E' => map_pval(val, ansi_c_unescape),
            b'P' => {
                let items = match val {
                    PVal::One(v) => return Ok(Some(PVal::One(v.map(|v| self.prompt_expand(&v))))),
                    PVal::List(items, star) => (items, star),
                };
                PVal::List(
                    items.0.iter().map(|v| self.prompt_expand(v)).collect(),
                    items.1,
                )
            }
            b'U' => map_pval(val, |v| case_map(v, CaseOp::Upper, true, b"")),
            b'L' => map_pval(val, |v| case_map(v, CaseOp::Lower, true, b"")),
            b'u' => map_pval(val, |v| case_map(v, CaseOp::Upper, false, b"")),
            b'a' => {
                let resolved = self.vars.resolve(name).to_vec();
                let flags = self
                    .vars
                    .var(&resolved)
                    .map(|v| v.flags())
                    .unwrap_or_default()
                    .into_bytes();
                match val {
                    PVal::One(None) if !self.vars.exists(name) => PVal::One(None),
                    PVal::One(_) => PVal::One(Some(flags)),
                    PVal::List(items, star) => PVal::List(vec![flags; items.len()], star),
                }
            }
            b'A' => {
                if matches!(val, PVal::One(None)) || !is_name(name) {
                    return Ok(None);
                }
                let resolved = self.vars.resolve(name).to_vec();
                let var = self.vars.var(&resolved).cloned().unwrap_or_default();
                let flags = var.flags();
                let mut out = Vec::new();
                match val {
                    PVal::List(..) => {
                        out.extend_from_slice(format!("declare -{flags} ").as_bytes());
                        out.extend_from_slice(&resolved);
                        if let Some(v) = &var.value {
                            out.push(b'=');
                            out.extend_from_slice(&crate::params::array_literal(v));
                        }
                    }
                    PVal::One(v) => {
                        if !flags.is_empty() {
                            out.extend_from_slice(format!("declare -{flags} ").as_bytes());
                        }
                        out.extend_from_slice(&resolved);
                        out.push(b'=');
                        out.extend_from_slice(&crate::params::quote_q(&v.unwrap_or_default()));
                    }
                }
                PVal::One(Some(out))
            }
            b'K' | b'k' => {
                let PVal::List(..) = val else {
                    return Ok(Some(map_pval(val, crate::params::quote_q)));
                };
                let pairs: Vec<(Vec<u8>, Vec<u8>)> = self.with_value(name, |v| match v {
                    Some(v) => v.keys().into_iter().zip(v.values()).collect(),
                    None => Vec::new(),
                });
                if c == b'k' {
                    let mut items = Vec::new();
                    for (k, v) in pairs {
                        items.push(k);
                        items.push(v);
                    }
                    PVal::List(items, false)
                } else {
                    let assoc = self.is_assoc(name);
                    let mut out = Vec::new();
                    for (i, (k, v)) in pairs.iter().enumerate() {
                        if i > 0 && !assoc {
                            out.push(b' ');
                        }
                        if assoc {
                            out.extend_from_slice(&crate::params::quote_key(k));
                        } else {
                            out.extend_from_slice(k);
                        }
                        out.push(b' ');
                        out.extend_from_slice(&crate::params::quote_dq(v));
                        if assoc {
                            out.push(b' ');
                        }
                    }
                    PVal::One(Some(out))
                }
            }
            _ => val,
        }))
    }

    /// Prompt expansion for `${v@P}`: as `PS1` is expanded.
    pub fn prompt_expand(&mut self, raw: &[u8]) -> Vec<u8> {
        crate::edit::display::strip_markers(&crate::edit::prompt::expand(self, raw))
    }

    fn unset_error(&self, name: &[u8]) -> Flow {
        // A positional parameter is named with its `$`, as in bash.
        let dollar = if name.iter().all(u8::is_ascii_digit) {
            "$"
        } else {
            ""
        };
        self.error(format!("{dollar}{}: unbound variable", lossy(name)));
        self.fatal()
    }

    /// Runs `prog` in a subshell and returns its output, without trailing
    /// newlines. Sets `$?`.
    pub fn command_substitution(&mut self, prog: &Program) -> Vec<u8> {
        if let Some(file) = only_input_redirect(prog) {
            return self.read_file_substitution(file);
        }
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
                self.trace_level += 1;
                // `set -e` is not inherited, unless `inherit_errexit` or
                // POSIX mode says so.
                if !self.shopt.inherit_errexit && !self.opts.posix {
                    self.opts.errexit = false;
                }
                sys::close(r);
                let _ = sys::dup2(w, 1);
                sys::close(w);
                let status = match self.run_program(prog) {
                    Ok(s) => s,
                    Err(Flow::Exit(n) | Flow::Return(n) | Flow::Error(n)) => n,
                    Err(Flow::Discard(_)) => 1,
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
                self.substs_run += 1;
                while out.last() == Some(&b'\n') {
                    out.pop();
                }
                out
            }
        }
    }
}

/// `$(< file)`: the word of the program's only redirection, when it
/// is one simple command made of a single `<`.
fn only_input_redirect(prog: &Program) -> Option<&Word> {
    let [item] = prog.as_slice() else {
        return None;
    };
    if item.background || !item.and_or.rest.is_empty() || item.and_or.first.negate {
        return None;
    }
    let [Command::Simple(cmd)] = item.and_or.first.commands.as_slice() else {
        return None;
    };
    match (
        cmd.words.as_slice(),
        cmd.assigns.as_slice(),
        cmd.redirects.as_slice(),
    ) {
        (
            [],
            [],
            [
                Redirect {
                    fd: None | Some(0),
                    var: None,
                    op: RedirOp::In,
                    target: RedirTarget::Word(w),
                },
            ],
        ) => Some(w),
        _ => None,
    }
}

impl Shell {
    /// `$(< file)`: the file's contents, without trailing newlines, read
    /// by the shell itself. Sets `$?`.
    fn read_file_substitution(&mut self, file: &Word) -> Vec<u8> {
        self.substs_run += 1;
        let path = match self.expand_redirect_target(file) {
            Ok(p) => p,
            Err(f) => {
                self.status = match f {
                    Flow::Error(n) | Flow::Exit(n) => n,
                    _ => 1,
                };
                return Vec::new();
            }
        };
        let mut out = Vec::new();
        match sys::open(&path, sys::OpenMode::Read) {
            Ok(fd) => {
                let _ = sys::read_to_end(fd, &mut out);
                sys::close(fd);
                self.status = 0;
            }
            Err(e) => {
                self.error(format!("{}: {}", lossy(&path), sys::strerror(e)));
                self.status = 1;
            }
        }
        while out.last() == Some(&b'\n') {
            out.pop();
        }
        out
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
            let msg = format!("no match: {}", lossy(&text));
            return Err(self.report_error(msg).unwrap_or(Flow::Discard(false)));
        } else if !self.shopt.nullglob {
            out.push(text);
        }
        Ok(())
    }
}

/// Removes the shortest or longest prefix or suffix of `v` matching `pat`.
/// Cuts only between characters.
fn trim<'a>(v: &'a [u8], pat: &[u8], prefix: bool, longest: bool, o: glob::MatchOpts) -> &'a [u8] {
    let p = glob::Pattern::new(pat, o);
    let (chars, offs) = glob::decode(v);
    if prefix {
        let ends = p.prefix_ends(&chars);
        let cut = if longest {
            ends.iter().rposition(|&e| e)
        } else {
            ends.iter().position(|&e| e)
        };
        cut.map_or(v, |i| &v[offs[i]..])
    } else {
        // For a suffix, "shortest" means starting from the end.
        let starts = p.suffix_starts(&chars);
        let cut = if longest {
            starts.iter().position(|&s| s)
        } else {
            starts.iter().rposition(|&s| s)
        };
        cut.map_or(v, |i| &v[..offs[i]])
    }
}

/// A pattern of a `${...}` operator, compiled.
fn op_pattern(pat: &[u8], o: glob::MatchOpts) -> glob::Pattern {
    glob::Pattern::new(pat, o)
}

impl Shell {
    /// How the pattern of a `${...}` operator matches: extglob only with
    /// `shopt extglob` (the syntax is literal otherwise, as bash).
    fn op_opts(&self, nocase: bool) -> glob::MatchOpts {
        glob::MatchOpts {
            extglob: self.shopt.extglob,
            nocase,
            ..glob::MatchOpts::default()
        }
    }
}

/// `${v/pat/rep}` on one value.
fn replace(
    v: &[u8],
    pat: &[u8],
    rep: &[RepPiece],
    mode: ReplaceMode,
    o: glob::MatchOpts,
) -> Vec<u8> {
    let render = |out: &mut Vec<u8>, m: &[u8]| {
        for p in rep {
            match p {
                RepPiece::Text(t) => out.extend_from_slice(t),
                RepPiece::Match => out.extend_from_slice(m),
            }
        }
    };
    if pat.is_empty() && matches!(mode, ReplaceMode::First | ReplaceMode::All) {
        return v.to_vec();
    }
    let p = op_pattern(pat, o);
    let mut out = Vec::new();
    match mode {
        ReplaceMode::Prefix | ReplaceMode::Suffix => {
            let prefix = mode == ReplaceMode::Prefix;
            let Some((s, e)) = p.find(v, true, prefix, !prefix) else {
                return v.to_vec();
            };
            out.extend_from_slice(&v[..s]);
            render(&mut out, &v[s..e]);
            out.extend_from_slice(&v[e..]);
        }
        ReplaceMode::First | ReplaceMode::All => {
            let mut pos = 0;
            while pos < v.len() {
                let Some((s, e)) = p.find(&v[pos..], true, false, false) else {
                    break;
                };
                if e > s {
                    out.extend_from_slice(&v[pos..pos + s]);
                    render(&mut out, &v[pos + s..pos + e]);
                    pos += e;
                    if mode == ReplaceMode::First {
                        break;
                    }
                } else {
                    // An empty match: replaced too, then one character
                    // is stepped over.
                    out.extend_from_slice(&v[pos..pos + s]);
                    render(&mut out, b"");
                    if mode == ReplaceMode::First {
                        pos += s;
                        break;
                    }
                    let step = char_bounds(&v[pos + s..]).get(1).copied().unwrap_or(1);
                    let end = (pos + s + step).min(v.len());
                    out.extend_from_slice(&v[pos + s..end]);
                    pos = end;
                }
            }
            out.extend_from_slice(&v[pos.min(v.len())..]);
        }
    }
    out
}

/// The byte offsets of the characters of `v` (UTF-8; a byte that is not
/// valid UTF-8 is one character), and its length at the end.
fn char_bounds(v: &[u8]) -> Vec<usize> {
    let mut b = Vec::with_capacity(v.len() + 1);
    let mut i = 0;
    while i < v.len() {
        b.push(i);
        let len = match v[i] {
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf7 => 4,
            _ => 1,
        };
        let ok = i + len <= v.len() && v[i + 1..i + len].iter().all(|&c| c & 0xc0 == 0x80);
        i += if ok { len } else { 1 };
    }
    b.push(v.len());
    b
}

/// `${v^pat}`, `${v^^pat}`, `${v,pat}`, `${v~pat}`... on one value: the
/// characters matching `pat` (any, when empty) change case; only the
/// first character unless `all`.
pub(crate) fn case_map(v: &[u8], op: CaseOp, all: bool, pat: &[u8]) -> Vec<u8> {
    let bounds = char_bounds(v);
    // As bash, the pattern is always extglob here.
    let o = glob::MatchOpts {
        extglob: true,
        ..glob::MatchOpts::default()
    };
    let p = (!pat.is_empty()).then(|| op_pattern(pat, o));
    let mut out = Vec::with_capacity(v.len());
    for (k, w) in bounds.windows(2).enumerate() {
        let ch = &v[w[0]..w[1]];
        if (k > 0 && !all) || !p.as_ref().is_none_or(|p| p.matches(ch)) {
            out.extend_from_slice(ch);
            continue;
        }
        let Some(c) = std::str::from_utf8(ch).ok().and_then(|s| s.chars().next()) else {
            out.extend_from_slice(ch);
            continue;
        };
        let upper = match op {
            CaseOp::Upper => true,
            CaseOp::Lower => false,
            CaseOp::Toggle => !c.is_uppercase(),
        };
        let mut conv: Vec<char> = if upper {
            c.to_uppercase().collect()
        } else {
            c.to_lowercase().collect()
        };
        if conv.len() != 1 {
            conv = vec![c];
        }
        let mut buf = [0u8; 4];
        out.extend_from_slice(conv[0].encode_utf8(&mut buf).as_bytes());
    }
    out
}

/// The backslash escapes of `$'...'` (for `${v@E}`).
pub(crate) fn ansi_c_unescape(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        i += 1;
        if c != b'\\' || i >= s.len() {
            out.push(c);
            continue;
        }
        let e = s[i];
        i += 1;
        let digits = |i: &mut usize, max: usize, radix: u32| -> Option<u32> {
            let mut v = 0u32;
            let mut n = 0;
            while n < max
                && *i < s.len()
                && let Some(d) = (s[*i] as char).to_digit(radix)
            {
                v = v * radix + d;
                *i += 1;
                n += 1;
            }
            (n > 0).then_some(v)
        };
        match e {
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'r' => out.push(b'\r'),
            b'a' => out.push(7),
            b'b' => out.push(8),
            b'e' | b'E' => out.push(27),
            b'f' => out.push(12),
            b'v' => out.push(11),
            b'\\' | b'\'' | b'"' | b'?' => out.push(e),
            b'0'..=b'7' => {
                i -= 1;
                let v = digits(&mut i, 3, 8).unwrap_or(0);
                out.push(v as u8);
            }
            b'x' => match digits(&mut i, 2, 16) {
                Some(v) => out.push(v as u8),
                None => out.extend_from_slice(b"\\x"),
            },
            b'u' | b'U' => {
                let max = if e == b'u' { 4 } else { 8 };
                match digits(&mut i, max, 16).and_then(char::from_u32) {
                    Some(ch) => {
                        let mut buf = [0u8; 4];
                        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                    }
                    None => {
                        out.push(b'\\');
                        out.push(e);
                    }
                }
            }
            b'c' if i < s.len() => {
                out.push(s[i] & 0x1f);
                i += 1;
            }
            _ => {
                out.push(b'\\');
                out.push(e);
            }
        }
    }
    out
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

    const EXT: glob::MatchOpts = glob::MatchOpts {
        extglob: true,
        nocase: false,
        period: false,
    };

    #[test]
    fn trimming() {
        assert_eq!(trim(b"a.b.c", b"*.", true, false, EXT), b"b.c");
        assert_eq!(trim(b"a.b.c", b"*.", true, true, EXT), b"c");
        assert_eq!(trim(b"a.b.c", b".*", false, false, EXT), b"a.b");
        assert_eq!(trim(b"a.b.c", b".*", false, true, EXT), b"a");
        assert_eq!(trim(b"abc", b"x", true, false, EXT), b"abc");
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
