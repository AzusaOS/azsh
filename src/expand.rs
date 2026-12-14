//! Word expansion: tilde, parameters, command substitution, arithmetic,
//! field splitting, file name generation and quote removal, in bash's
//! order.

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
    /// `${!ref}` for a nameref yields the target's name itself.
    Reference,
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
        None | Some(Sel::Reference) => return s,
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
    /// For each byte of `text`: whether it was quoted (what `[[ ]]`
    /// needs to build a pattern or a regular expression).
    quoted_mask: Vec<bool>,
}

impl Fields {
    fn quoted(&mut self, s: &[u8]) {
        self.text.extend_from_slice(s);
        self.quoted_mask.resize(self.text.len(), true);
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
        self.quoted_mask.resize(self.text.len(), false);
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
        self.quoted_mask.clear();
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

/// How a word is being expanded.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ctx {
    /// Command arguments: split and globbed.
    Fields,
    /// One string: no splitting, no globbing (assignments, `case` word,
    /// here-documents).
    String,
}

/// In unquoted star slices Bash treats SOH as escaping one byte and
/// an unescaped DEL as an empty field. A final SOH is literal.
pub(crate) fn dequote_controls(value: &mut Vec<u8>, remove_del: bool) {
    let mut read = 0;
    let mut write = 0;
    while read < value.len() {
        if value[read] == 1 && read + 1 < value.len() {
            read += 1;
        } else if value[read] == 127 && remove_del {
            read += 1;
            continue;
        }
        value[write] = value[read];
        write += 1;
        read += 1;
    }
    value.truncate(write);
}

impl Shell {
    /// Expands command words into fields.
    pub fn expand_words(&mut self, words: &[Word]) -> Result<Vec<Vec<u8>>, Flow> {
        self.expand_command_words(words, None)
    }

    /// Record already-expanded subscripts for builtins when the caller
    /// requests it. Quoting a whole operand leaves its brackets as data.
    pub(crate) fn expand_command_words(
        &mut self,
        words: &[Word],
        mut subscripts: Option<&mut Vec<Vec<u8>>>,
    ) -> Result<Vec<Vec<u8>>, Flow> {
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
            if let [WordPart::Assign(a)] = w.as_slice() {
                let text = self.decl_assign_text_with_args(a, &out)?;
                if a.index.is_some()
                    && let Some(list) = &mut subscripts
                {
                    list.push(text.clone());
                }
                out.push(text);
                continue;
            }
            let w = match self.opts.posix {
                false => assignment_tildes(&w).unwrap_or(w),
                true => w,
            };
            let mut f = Fields::default();
            self.expand_parts(&w, &mut f, Ctx::Fields, false)?;
            f.finish(false);
            let start = out.len();
            for (text, pat) in f.done {
                self.glob_field(text, &pat, &mut out)?;
            }
            if let Some(list) = &mut subscripts
                && matches!(w.first(), Some(WordPart::Lit(prefix)) if prefix.contains(&b'['))
            {
                list.extend_from_slice(&out[start..]);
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

    /// Expands a `[[ ]]` operand: one string, no splitting or globbing,
    /// with tildes expanded after `=` as in an assignment word. Gives
    /// the text and, for each of its bytes, whether it was quoted.
    pub fn expand_cond_word(&mut self, w: &Word) -> Result<(Vec<u8>, Vec<bool>), Flow> {
        let tilded = match self.opts.posix {
            false => assignment_tildes(w),
            true => None,
        };
        let mut f = Fields::default();
        self.expand_parts(tilded.as_ref().unwrap_or(w), &mut f, Ctx::String, false)?;
        f.quoted_mask.resize(f.text.len(), false);
        Ok((f.text, f.quoted_mask))
    }

    /// Expands the value of an assignment (tilde after `:` is not done
    /// yet).
    pub fn expand_assignment(&mut self, w: &Word) -> Result<Vec<u8>, Flow> {
        self.expand_string(w)
    }

    /// Expands a redirection target: one field.
    pub fn expand_redirect_target(&mut self, w: &Word) -> Result<Vec<u8>, Flow> {
        // A non-interactive shell in posix mode does not glob it (bash).
        let noglob = self.opts.noglob;
        if self.opts.posix && !self.opts.interactive {
            self.opts.noglob = true;
        }
        let fields = self.expand_words(std::slice::from_ref(w));
        self.opts.noglob = noglob;
        let mut fields = fields?;
        if fields.len() != 1 {
            self.error(format!("{}: ambiguous redirect", crate::print::word(w)));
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
                WordPart::Quoted(s) | WordPart::Escaped(s) => f.quoted(s),
                WordPart::Unparsed(_, msg, line) => {
                    let mut text = self.error_name().to_vec();
                    text.extend_from_slice(
                        format!(": command substitution: line {line}: {msg}\n").as_bytes(),
                    );
                    let _ = sys::write_all(2, &text);
                    return Err(self.discard_posix_fatal());
                }
                WordPart::DQuote(inner) => {
                    let was_used = f.used;
                    f.used = true;
                    f.at_empty = false;
                    let (before, fields) = (f.text.len(), f.done.len());
                    self.expand_parts(inner, f, ctx, true)?;
                    // "$@", "${a[@]}" with no elements, and other
                    // expansions that give nothing ("$x$@"): no field at
                    // all. A `$@` inside `"${x-$@}"` does not count, as `x`
                    // is not a list.
                    let direct = inner.iter().any(|p| {
                        matches!(p, WordPart::Param(q)
                            if q.name == b"@" || q.index == Some(Subscript::At))
                    });
                    let only_expansions = inner.iter().all(|p| {
                        matches!(
                            p,
                            WordPart::Param(_)
                                | WordPart::CmdSub(_)
                                | WordPart::FunctionSub { .. }
                                | WordPart::Backquote(..)
                                | WordPart::Arith(_)
                                | WordPart::OldArith(_)
                        )
                    });
                    if f.at_empty
                        && direct
                        && only_expansions
                        && f.text.len() == before
                        && f.done.len() == fields
                    {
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
                    } else if let Some(d) = crate::builtins_misc::stack_tilde(self, user) {
                        d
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
                    let body = crate::print::substitution_program(prog, self.specials.lineno);
                    let out = self.command_substitution(&body);
                    self.emit(f, &out, ctx, in_dq);
                }
                WordPart::Backquote(prog, _) => {
                    let out = self.command_substitution(prog);
                    self.emit(f, &out, ctx, in_dq);
                }
                WordPart::FunctionSub { body, reply } => {
                    let body = crate::print::substitution_program(body, self.specials.lineno);
                    let out = self.function_substitution(&body, *reply)?;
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
                            return Err(self
                                .arith_error("", &e)
                                .unwrap_or_else(|| self.discard_posix_fatal()));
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
                // `$@`, as bash: with an `IFS` set, the parameters stay
                // whole when it holds a space after its first character,
                // else they are joined with spaces, then split.
                WordPart::Param(p)
                    if p.name == b"@"
                        && p.op == ParamOp::Plain
                        && p.index.is_none()
                        && !p.indirect
                        && self.vars.get(b"IFS").is_some_and(|v| !v.is_empty()) =>
                {
                    let ifs = self.ifs();
                    if ifs[0] != b' ' && ifs.contains(&b' ') {
                        let quoted = WordPart::DQuote(vec![part.clone()]);
                        self.expand_parts(std::slice::from_ref(&quoted), f, ctx, false)?;
                    } else {
                        let joined = self.positional.join(&b' ');
                        self.emit(f, &joined, ctx, false);
                    }
                }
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

    fn character_count(&self, v: &[u8]) -> usize {
        if v.is_ascii() {
            return v.len();
        }
        let encoding = self.encoding();
        match encoding {
            crate::encoding::Encoding::Bytes => v.len(),
            crate::encoding::Encoding::Utf8 => v
                .utf8_chunks()
                .map(|part| part.valid().chars().count() + part.invalid().len())
                .sum(),
            crate::encoding::Encoding::Big5 => encoding.offsets(v).count(),
        }
    }

    pub(crate) fn case_map(&self, v: &[u8], op: CaseOp, all: bool, pat: &[u8]) -> Vec<u8> {
        map_case(v, op, all, pat, self.utf8_locale())
    }

    /// The name and subscript a parameter expansion reads, after `${!x}`
    /// indirection.
    fn param_target(&mut self, p: &Param) -> Result<Target, Flow> {
        if p.index.is_none() && self.vars.var(&p.name).is_some_and(|v| v.nameref) {
            if p.indirect {
                // Follow the chain to the last reference, without reading
                // the referenced variable or evaluating an array subscript.
                let name = self.vars.resolve(&p.name);
                let var = self.vars.var(name);
                if !var.is_some_and(|v| v.nameref) {
                    let array = crate::vars::split_subscript(name).is_some()
                        || var.is_some_and(|v| v.is_indexed() || v.is_assoc());
                    // Array string transformations instead act on the
                    // referenced element, just like a direct expansion.
                    if !array
                        || matches!(
                            p.op,
                            ParamOp::Plain
                                | ParamOp::Default(..)
                                | ParamOp::Alternate(..)
                                | ParamOp::Assign(..)
                                | ParamOp::Error(..)
                        )
                    {
                        return Ok(Target {
                            name: name.to_vec(),
                            index: Some(Sel::Reference),
                        });
                    }
                    if !name.contains(&b'[') {
                        return Ok(Target {
                            name: name.to_vec(),
                            index: None,
                        });
                    }
                }
            }
            if let Some((name, sub)) = self.expand_nameref_target(&p.name)? {
                let index = match sub.as_slice() {
                    b"@" => Sel::At,
                    b"*" => Sel::Star,
                    _ => Sel::Text(sub),
                };
                return Ok(Target {
                    name,
                    index: Some(index),
                });
            }
        }
        let index = match &p.index {
            None => None,
            Some(Subscript::At) => Some(Sel::At),
            Some(Subscript::Star) => Some(Sel::Star),
            Some(Subscript::Expr(w)) => {
                let text = if !self.is_assoc(&p.name)
                    && w.iter()
                        .any(|part| matches!(part, WordPart::Quoted(_) | WordPart::Tilde(_)))
                {
                    // In an indexed reference apostrophes and tildes
                    // are arithmetic input, not shell quoting or paths.
                    let mut index = w.clone();
                    for part in &mut index {
                        match part {
                            WordPart::Quoted(s) => *s = crate::params::single_quote(s),
                            WordPart::Tilde(user) => {
                                *part = WordPart::Lit([b"~", user.as_slice()].concat())
                            }
                            _ => {}
                        }
                    }
                    self.expand_string(&index)?
                } else {
                    self.expand_string(w)?
                };
                Some(Sel::Text(text))
            }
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
        // An unset positional or special parameter: unset (bash), and
        // `${!1:-default}` is the default.
        if r.is_none() && !is_name(&p.name) {
            return Ok(Target {
                name: Vec::new(),
                index: None,
            });
        }
        let Some(r) = r.filter(|r| !r.is_empty() || !is_name(&p.name)) else {
            self.error(format!(
                "{}: invalid indirect expansion",
                lossy(&target_text(&t))
            ));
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
                    s => Sel::Text(self.expand_element_subscript(base, s)?),
                }),
            });
        }
        let special = r.len() == 1 && b"@*#?-$!0".contains(&r[0]);
        if is_name(&r) || special || (!r.is_empty() && r.iter().all(u8::is_ascii_digit)) {
            return Ok(Target {
                name: r,
                index: None,
            });
        }
        let msg = format!("{}: invalid variable name", lossy(&r));
        Err(self.report_error(msg).unwrap_or(Flow::Discard(false)))
    }

    /// One element of an array: by key, or by arithmetic index.
    fn element(
        &mut self,
        name: &[u8],
        sub: &[u8],
        length: Option<&Word>,
    ) -> Result<Option<Vec<u8>>, Flow> {
        if self.is_assoc(name) {
            return Ok(self.var_key(name, sub));
        }
        let i = match self.arith(sub) {
            Ok(i) => i,
            Err(e) => {
                return Err(self.arith_error("", &e).unwrap_or(self.discard(true)));
            }
        };
        if i < 0 {
            let index = self.with_value(name, |v| match v {
                Some(crate::vars::Value::Indexed(m)) => crate::vars::array_index(m, i),
                Some(_) => 1 + i,
                None => i,
            });
            if index < 0 {
                if let Some(raw) = length {
                    if self.vars.exists(name) {
                        self.error(format!(
                            "[{}]: bad array subscript",
                            crate::print::word(raw)
                        ));
                        return Err(self.discard(false));
                    }
                } else if let Some(f) =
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
        // A reference to a single element has no further subscripts.
        if let Some(sel @ (Sel::Text(_) | Sel::Star | Sel::At)) = &t.index
            && crate::vars::split_subscript(self.vars.resolve(name)).is_some()
        {
            return Ok(match sel {
                Sel::At | Sel::Star => PVal::List(Vec::new(), matches!(sel, Sel::Star)),
                _ => PVal::One(None),
            });
        }
        Ok(match &t.index {
            None if name == b"@" || name == b"*" => {
                PVal::List(self.positional.clone(), name == b"*")
            }
            None => PVal::One(self.param_value(name)),
            Some(Sel::Reference) => PVal::One(Some(name.to_vec())),
            Some(Sel::At) => PVal::List(self.var_values(name).unwrap_or_default(), false),
            Some(Sel::Star) => PVal::List(self.var_values(name).unwrap_or_default(), true),
            Some(Sel::Text(sub)) => PVal::One(self.element(name, sub, None)?),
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
            // As bash: joined with the first character of IFS, then
            // split; it matters when that is not a blank (`a:` `:b` with
            // IFS=: are three fields).
            if let Some(&c) = ifs.first()
                && !matches!(c, b' ' | b'\t' | b'\n')
                && !items.is_empty()
            {
                f.split(&items.join(&[c][..]), &ifs);
                return;
            }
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
                // `${x@Z}`: nothing when `x` is unset, fatal when set.
                let transform = self.bad_transform_is_set(text);
                if transform == Some(false) {
                    if in_dq {
                        f.quoted(b"");
                    }
                    return Ok(());
                }
                self.error(format!("{}: bad substitution", lossy(text)));
                if transform == Some(true) {
                    return Err(self.fatal());
                }
                return Err(self.discard_posix_fatal());
            }
            ParamOp::Keys => {
                if crate::vars::split_subscript(self.vars.resolve(&p.name)).is_some() {
                    return Ok(());
                }
                let keys = self.var_keys(&p.name);
                let star = p.index == Some(Subscript::Star);
                self.emit_list(f, &keys, star, ctx, in_dq);
                return Ok(());
            }
            _ => {}
        }
        let t = self.param_target(p)?;
        if let Some(Sel::Text(key)) = &t.index
            && key.is_empty()
            && self.is_assoc(&t.name)
        {
            if matches!(p.op, ParamOp::Length) {
                // An empty table has length zero without a key lookup.
                if self.with_value(&t.name, |v| v.is_some_and(|v| !v.is_empty()))
                    && let Some(Subscript::Expr(word)) = &p.index
                {
                    self.error(format!(
                        "[{}]: bad array subscript",
                        crate::print::word(word)
                    ));
                    return Err(self.discard(false));
                }
            } else {
                self.error(format!("{}: bad array subscript", lossy(&t.name)));
            }
        }
        if let ParamOp::Substring(off, len) = &p.op {
            let mut v = self.substring(&t, off, len.as_ref())?;
            if !in_dq
                && ctx == Ctx::String
                && let PVal::List(items, true) = &mut v
            {
                for item in items {
                    dequote_controls(item, true);
                }
            }
            self.emit_pval(f, v, ctx, in_dq);
            return Ok(());
        }
        let val = if let (ParamOp::Length, Some(Sel::Text(sub)), Some(Subscript::Expr(w))) =
            (&p.op, &t.index, &p.index)
        {
            PVal::One(self.element(&t.name, sub, Some(w))?)
        } else {
            self.lookup(&t)?
        };
        let name = t.name.as_slice();
        let is_list = matches!(val, PVal::List(..));
        let (set, empty) = match &val {
            PVal::One(v) => (v.is_some(), v.as_ref().is_none_or(|v| v.is_empty())),
            PVal::List(items, star) => (
                !items.is_empty(),
                (items.len() <= 1 || (*star && self.ifs().is_empty()))
                    && items.iter().all(|i| i.is_empty()),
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
                        return Err(self.unset_error(&target_text(&t), false));
                    }
                    PVal::One(v) => v.as_ref().map_or(0, |v| self.character_count(v)),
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
                            // `${IFS:=-}`: its own value is split with the
                            // IFS from before (bash).
                            let old_ifs = (name == b"IFS").then(|| self.ifs());
                            // Assigning an unbound nameref sets the name it
                            // will point to. This expansion returns that name,
                            // even if its new target already has a value.
                            let binds_ref = t.index.is_none()
                                && self.vars.var(name).is_some_and(|var| {
                                    var.nameref && var.scalar().is_none_or(<[u8]>::is_empty)
                                });
                            let assigned = match &t.index {
                                None if is_name(name) => self.assign_scalar(name, v, false),
                                Some(Sel::Text(sub)) => self.assign_element(name, sub, v, false),
                                Some(Sel::At) => self.assign_element(name, b"@", v, false),
                                Some(Sel::Star) => self.assign_element(name, b"*", v, false),
                                _ => {
                                    self.error(format!(
                                        "${}: cannot assign in this way",
                                        lossy(name)
                                    ));
                                    return Err(self.discard(false));
                                }
                            };
                            assigned.map_err(|err| match err {
                                Flow::Error(_) => self.discard_posix_fatal(),
                                other => other,
                            })?;
                            // The value as stored (attributes applied).
                            let v = if binds_ref {
                                PVal::One(
                                    self.vars
                                        .var(name)
                                        .and_then(|var| var.scalar())
                                        .map(<[u8]>::to_vec),
                                )
                            } else {
                                self.lookup(&t)?
                            };
                            match (old_ifs, v) {
                                (Some(ifs), PVal::One(v)) if !in_dq && ctx == Ctx::Fields => {
                                    f.split(&v.unwrap_or_default(), &ifs)
                                }
                                (_, v) => self.emit_pval(f, v, ctx, in_dq),
                            }
                            return Ok(());
                        }
                        _ => {
                            let msg = self.expand_string(w)?;
                            let msg = if msg.is_empty() && !*colon {
                                "parameter not set".to_string()
                            } else if msg.is_empty() {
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
                // `"${a[@]+x}"` of an empty array is no word, as `"$@"`
                // (but `"${a[@]:+x}"` of `a=('')` is an empty one).
                if (matches!(t.index, Some(Sel::At)) || t.name == b"@") && !set {
                    f.at_empty = true;
                } else if in_dq {
                    f.used = true;
                }
                return Ok(());
            }
            ParamOp::TrimPrefix(longest, w) | ParamOp::TrimSuffix(longest, w) => {
                if matches!(val, PVal::One(None)) && self.opts.nounset {
                    return Err(self.unset_error(&target_text(&t), false));
                }
                let pat = self.expand_pattern(w)?;
                let prefix = matches!(p.op, ParamOp::TrimPrefix(..));
                let o = self.op_opts(false);
                map_pval(val, |v| trim(v, &pat, prefix, *longest, o).to_vec())
            }
            ParamOp::Replace(mode, pw, rw) => {
                if matches!(val, PVal::One(None)) && self.opts.nounset {
                    return Err(self.unset_error(&target_text(&t), false));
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
                    return Err(self.unset_error(&target_text(&t), false));
                }
                let pat = self.expand_pattern(w)?;
                map_pval(val, |v| self.case_map(v, *op, *all, &pat))
            }
            ParamOp::Transform(c) => match self.transform(&t, val, *c)? {
                Some(v) => v,
                None => return Ok(()),
            },
        };

        // `${a@a}` needs `a` to have a value, not its element 0.
        let set = set
            || matches!(p.op, ParamOp::Transform(b'a'))
                && self.vars.var(self.vars.resolve(name)).is_some_and(|v| {
                    v.value.as_ref().is_some_and(
                        |v| !matches!(v, crate::vars::Value::Indexed(m) if m.is_empty()),
                    )
                });
        if !set && self.opts.nounset && !is_list {
            // `${!ref}` is named as written.
            let shown = if p.indirect {
                [b"!".as_slice(), &p.name].concat()
            } else if p.index.is_none() && self.vars.var(&p.name).is_some_and(|v| v.nameref) {
                p.name.clone()
            } else {
                target_text(&t)
            };
            return Err(self.unset_error(&shown, !p.braced));
        }
        self.emit_pval(f, val, ctx, in_dq);
        Ok(())
    }

    /// The replacement of `${v/pat/rep}`: text, and where an unquoted
    /// `&` puts the matched text (bash 5.2's `patsub_replacement`).
    fn replacement(&mut self, w: &Word) -> Result<Vec<RepPiece>, Flow> {
        if !self.shopt.patsub_replacement {
            return Ok(vec![RepPiece::Text(self.expand_string(w)?)]);
        }
        // As bash: the replacement expands to a string where quoted `&`
        // and `\` have a backslash before them, and unquoted expansions
        // are left as they are; in that, `\&` and `\\` stand for the
        // character and `&` for the match.
        let mut rep = Vec::new();
        for part in w {
            let piece = self.expand_string(&vec![part.clone()])?;
            if matches!(
                part,
                WordPart::Quoted(_)
                    | WordPart::Escaped(_)
                    | WordPart::DQuote(_)
                    | WordPart::Tilde(_)
            ) {
                for c in piece {
                    if matches!(c, b'&' | b'\\') {
                        rep.push(b'\\');
                    }
                    rep.push(c);
                }
            } else {
                rep.extend_from_slice(&piece);
            }
        }
        let mut out = Vec::new();
        let mut text = Vec::new();
        let mut i = 0;
        while i < rep.len() {
            match (rep[i], rep.get(i + 1)) {
                (b'\\', Some(&c @ (b'&' | b'\\'))) => {
                    text.push(c);
                    i += 1;
                }
                (b'&', _) => {
                    out.push(RepPiece::Text(std::mem::take(&mut text)));
                    out.push(RepPiece::Match);
                }
                (c, _) => text.push(c),
            }
            i += 1;
        }
        out.push(RepPiece::Text(text));
        Ok(out)
    }

    /// `${name:off:len}`.
    fn substring(&mut self, t: &Target, off: &Word, len: Option<&Word>) -> Result<PVal, Flow> {
        // Resolve the target before the offsets. In particular, an unset
        // parameter does not cause side effects or errors in the offsets.
        enum Source {
            Args,
            Array(bool),
            Scalar(Vec<u8>),
        }
        let name = t.name.as_slice();
        let source = match &t.index {
            None if name == b"@" || name == b"*" => Source::Args,
            Some(sel @ (Sel::At | Sel::Star))
                if !self.with_value(name, |v| matches!(v, Some(crate::vars::Value::Str(_)))) =>
            {
                let star = matches!(sel, Sel::Star);
                if self.with_value(name, |v| v.is_none_or(crate::vars::Value::is_empty)) {
                    return Ok(PVal::List(Vec::new(), star));
                }
                Source::Array(star)
            }
            _ => {
                let value = match &t.index {
                    Some(Sel::Reference) => Some(name.to_vec()),
                    Some(Sel::Text(sub)) => self.element(name, sub, None)?,
                    _ => self.param_value(name),
                };
                let Some(value) = value else {
                    if self.opts.nounset {
                        return Err(self.unset_error(&target_text(t), false));
                    }
                    return Ok(PVal::One(None));
                };
                Source::Scalar(value)
            }
        };
        let num = |sh: &mut Shell, w: &Word| -> Result<i64, Flow> {
            let text = sh.expand_string(w)?;
            sh.arith(&text).map_err(|e| {
                let prefix = format!("{}: ", lossy(&target_text(t)));
                sh.arith_error(&prefix, &e).unwrap_or(sh.discard(false))
            })
        };
        let off = num(self, off)?;
        let len_word = len;
        let len = match len {
            Some(w) => Some(num(self, w)?),
            None => None,
        };
        // Named by the length as written (bash).
        let len_text = len_word.map(crate::print::raw_word).unwrap_or_default();
        let neg_len = |sh: &Shell, _: i64| {
            sh.error(format!("{len_text}: substring expression < 0"));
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
        match source {
            Source::Args => {
                let mut items = vec![self.arg0.clone()];
                items.extend(self.positional.iter().cloned());
                match list(items, off) {
                    Ok(v) => Ok(PVal::List(v, name == b"*")),
                    Err(l) => Err(neg_len(self, l)),
                }
            }
            Source::Array(star) => {
                let r = self.with_value(name, |v| match v {
                    None => Ok(Vec::new()),
                    Some(crate::vars::Value::Indexed(m)) => {
                        let start = crate::vars::array_index(m, off);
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
            Source::Scalar(v) => {
                let bounds: Vec<_> = self.encoding().offsets(&v).chain([v.len()]).collect();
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
            b'E' => map_pval(val, |v| {
                crate::params::decode_escapes(v, false, self.encoding())
            }),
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
            b'U' => map_pval(val, |v| self.case_map(v, CaseOp::Upper, true, b"")),
            b'L' => map_pval(val, |v| self.case_map(v, CaseOp::Lower, true, b"")),
            b'u' => map_pval(val, |v| self.case_map(v, CaseOp::Upper, false, b"")),
            b'a' => {
                let resolved = self.vars.resolve(name).to_vec();
                let flags = self
                    .vars
                    .var(&resolved)
                    .map(|v| v.flags())
                    .unwrap_or_default()
                    .into_bytes();
                let exists = is_name(name) && self.vars.exists(name);
                match val {
                    PVal::One(None) if !exists => PVal::One(None),
                    PVal::One(_) => PVal::One(Some(flags)),
                    // Declared without a value: its attributes still show.
                    PVal::List(items, _) if items.is_empty() && exists => PVal::One(Some(flags)),
                    PVal::List(items, star) => PVal::List(vec![flags; items.len()], star),
                }
            }
            b'A' => return Ok(self.transform_a(t, val)),
            b'K' | b'k' if name == b"@" || name == b"*" => map_pval(val, crate::params::quote_q),
            b'K' | b'k' => {
                let PVal::List(_, star) = val else {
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
                    PVal::List(items, star)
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

    /// `${v@A}`: an assignment (a `declare` command) that recreates `v`;
    /// `None` when there is nothing to show.
    fn transform_a(&mut self, t: &Target, val: PVal) -> Option<PVal> {
        let name = t.name.as_slice();
        let q = crate::params::quote_q;
        if name == b"@" || name == b"*" {
            // `set -- 'a' 'b'`; quoted, `"${@@A}"` is still those words.
            let (items, star) = match val {
                PVal::List(items, star) => (items, star),
                PVal::One(v) => (v.into_iter().collect(), name == b"*"),
            };
            if items.is_empty() {
                return Some(PVal::List(Vec::new(), star));
            }
            let mut words = vec![b"set".to_vec(), b"--".to_vec()];
            words.extend(items.iter().map(|v| q(v)));
            return Some(PVal::List(words, star));
        }
        if !is_name(name) {
            return None;
        }
        let resolved = self.vars.resolve(name).to_vec();
        let var = self.vars.var(&resolved)?.clone();
        let flags = var.flags();
        let is_array = matches!(
            var.value,
            Some(crate::vars::Value::Indexed(_) | crate::vars::Value::Assoc(_))
        );
        if let (Some(Sel::At | Sel::Star), PVal::List(_, star), true) = (&t.index, &val, is_array) {
            let mut last = resolved.clone();
            if let (false, Some(v)) = (var.empty_decl, &var.value) {
                last.push(b'=');
                last.extend_from_slice(&crate::params::array_literal(v));
            }
            let words = vec![b"declare".to_vec(), format!("-{flags}").into_bytes(), last];
            return Some(PVal::List(words, *star));
        }
        let value = match val {
            PVal::One(v) => v,
            PVal::List(items, _) => items.into_iter().next(),
        };
        let mut out = Vec::new();
        if !flags.is_empty() {
            out.extend_from_slice(format!("declare -{flags} ").as_bytes());
        }
        out.extend_from_slice(&resolved);
        match value {
            Some(v) => {
                out.push(b'=');
                out.extend_from_slice(&q(&v));
            }
            None if flags.is_empty() => return None,
            None => {}
        }
        Some(PVal::One(Some(out)))
    }

    /// Prompt expansion for `${v@P}`: as `PS1` is expanded.
    pub fn prompt_expand(&mut self, raw: &[u8]) -> Vec<u8> {
        // The `\[ \]` markers stay, as bash leaves them (when the line
        // editor is on); a literal \001 too.
        crate::edit::prompt::expand(self, raw)
    }

    fn unset_error(&self, name: &[u8], bare: bool) -> Flow {
        // A positional parameter written `$1` is named with its `$`, as in
        // bash (`${1}` is not).
        let dollar = if bare && name.iter().all(u8::is_ascii_digit) {
            "$"
        } else {
            ""
        };
        self.error(format!("{dollar}{}: unbound variable", lossy(name)));
        self.fatal()
    }

    /// Bash warns once per substitution. Remove NULs before deciding
    /// which newlines trail the output.
    fn substitution_output(&self, mut out: Vec<u8>) -> Vec<u8> {
        if out.contains(&0) {
            self.error("warning: command substitution: ignored null byte in input");
            out.retain(|&b| b != 0);
        }
        while out.last() == Some(&b'\n') {
            out.pop();
        }
        out
    }

    /// Run a brace substitution in this shell. It has a scope for
    /// `local` and `return`, but shares positional parameters, function
    /// names, directory and loop control with the caller.
    fn function_substitution(&mut self, prog: &Program, reply: bool) -> Result<Vec<u8>, Flow> {
        let io_error = |sh: &Shell, e| {
            sh.error(format!("command substitution: {}", sys::strerror(e)));
            Flow::Error(1)
        };
        let capture = if reply {
            None
        } else {
            Some(Capture::start().map_err(|e| io_error(self, e))?)
        };

        let lineno = self.specials.lineno;
        let errexit = self.opts.errexit;
        if !self.shopt.inherit_errexit {
            self.opts.errexit = false;
        }
        let getopts = (self.misc.getopts_char, self.misc.getopts_optind);
        self.vars.push_scope();
        self.func_depth += 1;
        self.trace_level += 1;
        if reply {
            if self.vars.var(b"REPLY").is_some_and(|v| v.readonly) {
                self.error("REPLY: readonly variable");
            } else {
                self.vars
                    .make_local_with(b"REPLY", self.shopt.localvar_inherit);
            }
        }
        let result = if prog.is_empty() {
            Ok(0)
        } else {
            self.run_program(prog)
        };
        let output = if reply {
            self.vars.get(b"REPLY").unwrap_or_default().to_vec()
        } else {
            Vec::new()
        };
        if self.vars.is_local(b"OPTIND") {
            (self.misc.getopts_char, self.misc.getopts_optind) = getopts;
        }
        self.trace_level -= 1;
        self.func_depth -= 1;
        if self.vars.is_local(b"PATH") {
            self.resolver.clear();
        }
        self.vars.pop_scope();
        self.opts.errexit = errexit;
        self.specials.lineno = lineno;
        self.status = match result {
            Ok(status) | Err(Flow::Return(status)) => status,
            Err(Flow::Discard(_)) => 1,
            Err(flow) => return Err(flow),
        };
        self.substs_run += 1;
        match capture {
            Some(c) => c
                .output()
                .map(|out| self.substitution_output(out))
                .map_err(|e| io_error(self, e)),
            None => Ok(output),
        }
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
                self.in_comsub = true;
                self.under_comsub = true;
                self.trace_level += 1;
                // POSIX mode enables inherit_errexit by default. A script
                // can still explicitly turn the option off.
                if !self.shopt.inherit_errexit {
                    self.opts.errexit = false;
                }
                sys::close(r);
                let _ = sys::dup2(w, 1);
                if w != 1 {
                    sys::close(w);
                }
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
                self.substitution_output(out)
            }
        }
    }
}

/// Save stdout and redirect it to an anonymous file. A pipe would block
/// on long output because the shell itself is both writer and reader.
struct Capture {
    saved: Option<i32>,
    fd: i32,
}

impl Capture {
    fn start() -> sys::Result<Self> {
        let fd = sys::capture_file()?;
        let saved = if sys::is_open(1) {
            match sys::dup_above(1, sys::SAVE_FD_BASE) {
                Ok(copy) => Some(copy),
                Err(e) => {
                    sys::close(fd);
                    return Err(e);
                }
            }
        } else {
            None
        };
        let capture = Self { saved, fd };
        sys::dup2(fd, 1)?;
        Ok(capture)
    }

    fn output(self) -> sys::Result<Vec<u8>> {
        let mut out = Vec::new();
        sys::rewind(self.fd)?;
        sys::read_to_end(self.fd, &mut out)?;
        Ok(out)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some(saved) = self.saved {
            let _ = sys::dup2(saved, 1);
            sys::close(saved);
        } else {
            sys::close(1);
        }
        sys::close(self.fd);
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
        self.substitution_output(out)
    }
}

impl Shell {
    /// The file name generation options from `shopt` and `GLOBIGNORE`.
    pub(crate) fn glob_opts(&self) -> glob::GlobOpts {
        let o = &self.shopt;
        let ignore = self
            .vars
            .get(b"GLOBIGNORE")
            .map(glob::split_ignore)
            .unwrap_or_default();
        glob::GlobOpts {
            extglob: o.extglob,
            nocase: o.nocaseglob,
            dotglob: o.dotglob,
            globstar: o.globstar,
            no_skipdots: !o.globskipdots,
            ignore,
            sort: self
                .vars
                .get(b"GLOBSORT")
                .map(glob::GlobSort::parse)
                .unwrap_or_default(),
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
            // An empty value is replaced when the pattern matches it.
            if v.is_empty() && p.find(v, true, false, false).is_some() {
                render(&mut out, b"");
            }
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
                    let step = char_bounds(&v[pos + s..], true)
                        .get(1)
                        .copied()
                        .unwrap_or(1);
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
fn char_bounds(v: &[u8], utf8: bool) -> Vec<usize> {
    if !utf8 {
        return (0..=v.len()).collect();
    }
    let mut b = Vec::with_capacity(v.len() + 1);
    let mut i = 0;
    for chunk in v.utf8_chunks() {
        b.extend(chunk.valid().char_indices().map(|(offset, _)| i + offset));
        i += chunk.valid().len();
        b.extend(i..i + chunk.invalid().len());
        i += chunk.invalid().len();
    }
    b.push(v.len());
    b
}

/// `${v^pat}`, `${v^^pat}`, `${v,pat}`, `${v~pat}`... on one value: the
/// characters matching `pat` (any, when empty) change case; only the
/// first character unless `all`.
fn map_case(v: &[u8], op: CaseOp, all: bool, pat: &[u8], utf8: bool) -> Vec<u8> {
    let bounds = char_bounds(v, utf8);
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

/// A word that reads as an assignment, `name=~/bin:~/sbin`, has its
/// tildes after `=` and `:` expanded even as an argument (bash, outside
/// posix mode): the word with those `Tilde` parts, `None` if it is not one.
fn assignment_tildes(w: &Word) -> Option<Word> {
    let Some(WordPart::Lit(first)) = w.first() else {
        return None;
    };
    let eq = first.iter().position(|&b| b == b'=')?;
    let mut name = &first[..eq];
    name = name.strip_suffix(b"+").unwrap_or(name);
    if let Some(open) = name.iter().position(|&b| b == b'[') {
        if !name.ends_with(b"]") {
            return None;
        }
        name = &name[..open];
    }
    let rest = &first[eq + 1..];
    if !is_name(name) || !(rest.starts_with(b"~") || rest.windows(2).any(|p| p == b":~")) {
        return None;
    }
    let mut tail = vec![WordPart::Lit(rest.to_vec())];
    tail.extend_from_slice(&w[1..]);
    let mut out = vec![WordPart::Lit(first[..=eq].to_vec())];
    out.extend(crate::parser::colon_tildes(tail));
    Some(out)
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
