//! The shell's side of variables: the special variables it computes
//! (`$RANDOM`, `$SECONDS`, `$LINENO`, `$FUNCNAME`, `$PIPESTATUS`...),
//! the attributes applied on assignment (`-i`, `-l`, `-u`), subscripts,
//! and the execution of assignments (`a=1`, `a[i]=1`, `a+=(x y)`).
//!
//! The storage itself is [`crate::vars`].
//!
//! # API
//!
//! - [`Shell::set_var`]: assigns a string, applying attributes.
//! - [`Shell::set_array_var`]: makes a variable an indexed array.
//! - [`Shell::var_scalar`], [`Shell::var_values`], [`Shell::var_keys`]:
//!   read, with the computed specials.
//! - [`Shell::pipestatus`] is what `$PIPESTATUS` shows.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::arith::{Error as ArithError, Subscript};
use crate::ast::{ArrayItem, Assign, AssignValue, Word};
use crate::shell::{Flow, Shell, lossy};
use crate::sys;
use crate::vars::{Assoc, Value, Var, VarError, split_subscript};

/// An element of `name=(...)`, expanded: its key or index text (if
/// written), its value, and whether it was `[k]+=v`.
pub type ArrayElem = (Option<Vec<u8>>, Vec<u8>, bool);

/// Array name and subscript after expanding an element reference.
type ElementTarget = (Vec<u8>, Vec<u8>);

/// One function call, for `$FUNCNAME`, `$BASH_SOURCE`, `$BASH_LINENO`.
#[derive(Clone, Debug, Default)]
pub struct Frame {
    /// The function.
    pub func: Vec<u8>,
    /// The file it was called from.
    pub source: Vec<u8>,
    /// The line it was called from.
    pub line: usize,
    /// A `source`d file rather than a function call.
    pub sourced: bool,
    /// `local -`: the `set -o` options to restore on return.
    pub saved_options: Option<Vec<bool>>,
}

/// State behind the special variables.
#[derive(Debug)]
pub struct Specials {
    rand_seed: Cell<u32>,
    last_random: Cell<u32>,
    /// The process that seeded the generator: a subshell reseeds.
    rand_pid: Cell<u32>,
    /// `SECONDS` was assigned this...
    seconds_base: i64,
    /// ...at this time (seconds since the epoch).
    seconds_at: i64,
    /// The line of the command running, for `$LINENO`.
    pub lineno: usize,
    /// Function calls, innermost last.
    pub frames: Vec<Frame>,
    /// The file being read (script or `source`d), for `$BASH_SOURCE`.
    pub source: Vec<u8>,
    /// Arguments of declaration builtins that were written as array
    /// assignments (`declare a=(...)`), as passed to the builtin.
    pub compound_args: Vec<Vec<u8>>,
    /// Builtin operands whose subscript was written directly and has
    /// already been expanded by the command's word expander.
    pub(crate) expanded_subscripts: Vec<Vec<u8>>,
    /// The shell's own name (its `argv[0]`): an interactive shell's
    /// messages start with it.
    pub shell_name: Vec<u8>,
    /// The shell is interactive (still set in its subshells, unlike
    /// [`crate::shell::Options::interactive`]): messages carry no line
    /// number, and errors that end a script return to the prompt.
    pub interactive_shell: bool,
    /// What the parser reads, for syntax errors: `-c`, `eval`...; `None`
    /// when it is the name messages start with (a script, standard
    /// input).
    pub input_name: Option<Vec<u8>>,
    /// The file each function was defined in (`$BASH_SOURCE` while it
    /// runs).
    pub func_source: std::collections::HashMap<Vec<u8>, Vec<u8>>,
    /// Attributes of functions (`export -f`, `readonly -f`,
    /// `declare -ft`).
    pub func_attrs: std::collections::HashMap<Vec<u8>, FuncAttrs>,
    /// Insertion order breaks ties within a BASH_ALIASES hash bucket.
    pub(crate) alias_order: Vec<Vec<u8>>,
    /// How deep arithmetic evaluation is (see [`crate::arith::Env::depth`]).
    pub arith_depth: usize,
    /// Namerefs whose stored array subscripts are currently being expanded.
    active_refs: Vec<Vec<u8>>,
    /// Local bindings temporarily hidden by the destination of `declare -g`.
    hidden_locals: Vec<Vec<u8>>,
    /// Diagnostic prefix while a builtin assigns an integer variable.
    integer_prefix: String,
}

/// The attributes a function can have.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct FuncAttrs {
    /// `export -f`: passed to child processes as `BASH_FUNC_name%%`.
    pub exported: bool,
    /// `readonly -f`: cannot be redefined or unset.
    pub readonly: bool,
    /// `declare -ft`: traced.
    pub trace: bool,
}

impl FuncAttrs {
    /// The letters `declare -F` shows after `f`, as bash orders them.
    pub fn flags(&self) -> String {
        let mut s = String::from("f");
        for (on, c) in [
            (self.readonly, 'r'),
            (self.trace, 't'),
            (self.exported, 'x'),
        ] {
            if on {
                s.push(c);
            }
        }
        s
    }

    /// No attribute set.
    pub fn is_empty(&self) -> bool {
        *self == FuncAttrs::default()
    }
}

impl Default for Specials {
    fn default() -> Self {
        Specials {
            rand_seed: Cell::new(random_u32()),
            last_random: Cell::new(0),
            rand_pid: Cell::new(sys::getpid()),
            seconds_base: 0,
            seconds_at: now().0,
            lineno: 0,
            frames: Vec::new(),
            source: Vec::new(),
            compound_args: Vec::new(),
            expanded_subscripts: Vec::new(),
            shell_name: b"azsh".to_vec(),
            interactive_shell: false,
            input_name: None,
            func_source: std::collections::HashMap::new(),
            func_attrs: std::collections::HashMap::new(),
            alias_order: Vec::new(),
            arith_depth: 0,
            active_refs: Vec::new(),
            hidden_locals: Vec::new(),
            integer_prefix: String::new(),
        }
    }
}

/// Seconds and microseconds since the epoch.
fn now() -> (i64, u32) {
    match oscall::time::now().ok().and_then(|t| t.to_unix()) {
        Some(d) => (d.as_secs() as i64, d.subsec_micros()),
        None => (0, 0),
    }
}

/// 32 random bits from the kernel.
fn random_u32() -> u32 {
    let mut b = [0u8; 4];
    if oscall::rand::fill(&mut b).is_err() {
        let (s, us) = now();
        return (s as u32) ^ us.rotate_left(16) ^ sys::getpid();
    }
    u32::from_ne_bytes(b)
}

/// bash's generator for `$RANDOM` (Park-Miller "minimal standard").
fn intrand32(last: u32) -> u32 {
    let last = if last == 0 {
        123459876
    } else {
        i64::from(last)
    };
    let h = last / 127773;
    let l = last - 127773 * h;
    let mut t = 16807 * l - 2836 * h;
    if t < 0 {
        t += 0x7fffffff;
    }
    t as u32
}

/// Variables the shell computes on every read.
const DYNAMIC: &[&[u8]] = &[
    b"RANDOM",
    b"SRANDOM",
    b"SECONDS",
    b"EPOCHSECONDS",
    b"EPOCHREALTIME",
    b"BASHPID",
    b"BASH_SUBSHELL",
    b"LINENO",
    b"FUNCNAME",
    b"BASH_SOURCE",
    b"BASH_LINENO",
    b"PIPESTATUS",
    b"DIRSTACK",
    b"BASH_COMMAND",
    b"BASH_SUBSHELL",
    b"SHELLOPTS",
    b"BASHOPTS",
    b"BASH_ARGV0",
];

/// The login shell of user `uid`, from `/etc/passwd`.
fn login_shell(uid: u32) -> Option<Vec<u8>> {
    let passwd = std::fs::read("/etc/passwd").ok()?;
    let uid = uid.to_string();
    passwd.split(|&b| b == b'\n').find_map(|line| {
        let f: Vec<&[u8]> = line.split(|&b| b == b':').collect();
        (f.len() >= 7 && f[2] == uid.as_bytes() && !f[6].is_empty()).then(|| f[6].to_vec())
    })
}

/// The version of bash azsh presents itself as.
pub const BASH_COMPAT_VERSION: &str = "5.3.0(1)-release";

/// Arithmetic that only reads (a nameref's subscript, evaluated where
/// nothing may be assigned).
struct ReadArith<'a>(&'a Shell, usize);

impl crate::arith::Env for ReadArith<'_> {
    fn associative(&self, name: &[u8]) -> bool {
        self.0.is_assoc(name)
    }

    fn element_reference<'a>(&'a self, name: &'a [u8]) -> Option<(&'a [u8], &'a [u8])> {
        split_subscript(self.0.vars.resolve(name))
    }

    fn get(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        self.0.var_scalar(name)
    }

    fn set(&mut self, name: &[u8], _: i64) -> Result<(), ArithError> {
        Err(ArithError::raw(format!(
            "{}: cannot assign here",
            lossy(name)
        )))
    }

    fn subscript(&mut self, name: &[u8], sub: &[u8], _: bool) -> Result<Subscript, ArithError> {
        Ok(if self.0.is_assoc(name) {
            Subscript::Key(arith_key(sub))
        } else {
            Subscript::Index(sub.to_vec())
        })
    }

    fn get_index(&mut self, name: &[u8], index: i64) -> Result<Option<Vec<u8>>, ArithError> {
        Ok(self.0.var_index(name, index))
    }

    fn get_elem(
        &mut self,
        name: &[u8],
        sub: &[u8],
    ) -> Result<(Option<Vec<u8>>, Option<i64>), ArithError> {
        Ok((self.0.elem_by_text(name, sub), None))
    }

    fn depth(&mut self) -> &mut usize {
        &mut self.1
    }
}

/// What arithmetic reads and assigns in a shell.
struct ShellArith<'a>(&'a mut Shell, &'a str);

/// Remove quoting from an already expanded associative key without
/// interpreting any dollar signs or command substitutions again.
fn arith_key(sub: &[u8]) -> Vec<u8> {
    let mut key = Vec::with_capacity(sub.len());
    let mut quote = None;
    let mut iter = sub.iter().copied();
    while let Some(c) = iter.next() {
        if quote == Some(c) {
            quote = None;
        } else if quote.is_none() && (c == b'"' || (c == b'\'' && key.is_empty())) {
            quote = Some(c);
        } else if c == b'\\' && quote != Some(b'\'') {
            key.push(iter.next().unwrap_or(c));
        } else {
            key.push(c);
        }
    }
    key
}

/// Expansion itself already printed the diagnostic.
fn reported_arith_error(flow: Flow) -> ArithError {
    let mut error = ArithError::raw("");
    error.fatal = matches!(flow, Flow::Exit(_));
    error.discard = matches!(flow, Flow::Discard(_));
    error
}

impl crate::arith::Env for ShellArith<'_> {
    fn associative(&self, name: &[u8]) -> bool {
        self.0.is_assoc(name)
    }

    fn element_reference<'a>(&'a self, name: &'a [u8]) -> Option<(&'a [u8], &'a [u8])> {
        split_subscript(self.0.vars.resolve(name))
    }

    fn get(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        self.0.var_scalar(name)
    }

    fn set(&mut self, name: &[u8], value: i64) -> Result<(), ArithError> {
        let resolved = self.0.vars.resolve(name).to_vec();
        if self.0.vars.var(&resolved).is_some_and(|v| v.nameref) {
            // An unbound reference needs a name, which an integer cannot
            // supply. The arithmetic expression still yields the integer.
            self.0
                .error(format!("{}`{value}': not a valid identifier", self.1));
            return Ok(());
        }
        if self.0.is_dynamic(&resolved) {
            return self
                .0
                .set_var(name, value.to_string())
                .map_err(reported_arith_error);
        }
        self.0
            .store_scalar(name, &resolved, value.to_string().into_bytes())
            .map_err(|_| ArithError::raw(format!("{}: readonly variable", lossy(&resolved))))
    }

    fn subscript(
        &mut self,
        name: &[u8],
        sub: &[u8],
        expanded: bool,
    ) -> Result<Subscript, ArithError> {
        if sub.is_empty() || matches!(sub, b"@" | b"*") {
            return Ok(Subscript::Key(sub.to_vec()));
        }
        let assoc = self.0.is_assoc(name);
        if !expanded && self.0.shopt.assoc_expand_once {
            return Ok(if assoc {
                Subscript::Key(sub.to_vec())
            } else {
                Subscript::Index(sub.to_vec())
            });
        }
        if expanded {
            return Ok(if assoc {
                Subscript::Key(arith_key(sub))
            } else {
                Subscript::Index(sub.iter().copied().filter(|&c| c != b'"').collect())
            });
        }
        let text = self
            .0
            .expand_element_subscript(name, sub)
            .map_err(reported_arith_error)?;
        Ok(if assoc {
            Subscript::Key(text)
        } else {
            Subscript::Index(text)
        })
    }

    fn get_index(&mut self, name: &[u8], i: i64) -> Result<Option<Vec<u8>>, ArithError> {
        if i < 0 && self.0.absolute_index(name, i) < 0 {
            self.0
                .error(format!("{}: bad array subscript", lossy(name)));
        }
        Ok(self.0.var_index(name, i))
    }

    fn get_elem(
        &mut self,
        name: &[u8],
        sub: &[u8],
    ) -> Result<(Option<Vec<u8>>, Option<i64>), ArithError> {
        if !sub.is_empty() && self.0.is_assoc(name) {
            return Ok((self.0.var_key(name, sub), None));
        }
        let msg = format!("{}[{}]: bad array subscript", lossy(name), lossy(sub));
        self.0.error(&msg);
        if sub.is_empty() {
            self.0.error(&msg);
        }
        Ok((None, None))
    }

    fn set_elem(
        &mut self,
        name: &[u8],
        sub: &[u8],
        index: Option<i64>,
        value: i64,
    ) -> Result<(), ArithError> {
        let v = value.to_string().into_bytes();
        let r = if let Some(i) = index {
            self.0.vars.set_index(name, i, v)
        } else if sub.is_empty() {
            self.0.error(format!(
                "{}`{}[]': not a valid identifier",
                self.1,
                lossy(name)
            ));
            return Ok(());
        } else if self.0.is_assoc(name) {
            if self.0.is_dynamic(self.0.vars.resolve(name)) {
                return self
                    .0
                    .assign_element(name, sub, v, false)
                    .map_err(reported_arith_error);
            }
            self.0.vars.set_key(name, sub.to_vec(), v)
        } else {
            Err(VarError::BadSubscript)
        };
        match r {
            Ok(()) => Ok(()),
            Err(VarError::ReadOnly) => Err(ArithError::raw(format!(
                "{}: readonly variable",
                lossy(self.0.vars.resolve(name))
            ))),
            Err(VarError::BadSubscript) => {
                self.0.error(format!(
                    "{}[{}]: bad array subscript",
                    lossy(name),
                    lossy(sub)
                ));
                Ok(())
            }
        }
    }

    fn is_set(&mut self, name: &[u8]) -> bool {
        let n = self.0.vars.resolve(name).to_vec();
        let n = split_subscript(&n).map_or(n.clone(), |(b, _)| b.to_vec());
        self.0.vars.var(&n).is_some_and(|v| {
            v.dynamic
                || v.value
                    .as_ref()
                    .is_some_and(|x| !(v.empty_decl && x.is_empty()))
        })
    }

    fn nounset(&self) -> bool {
        self.0.opts.nounset
    }

    fn depth(&mut self) -> &mut usize {
        &mut self.0.specials.arith_depth
    }
}

/// Whether `v` can be what a nameref names: a variable or an element.
pub(crate) fn valid_ref_target(v: &[u8]) -> bool {
    crate::parser::is_name(v)
        || split_subscript(v).is_some_and(|(b, sub)| crate::parser::is_name(b) && !sub.is_empty())
}

/// The body of `items` if it is exactly the definition of function
/// `name`, alone.
fn lone_funcdef(items: &[crate::ast::ListItem], name: &[u8]) -> Option<Rc<crate::ast::Command>> {
    let [item] = items else { return None };
    if item.background || !item.and_or.rest.is_empty() || item.and_or.first.negate {
        return None;
    }
    match item.and_or.first.commands.as_slice() {
        [crate::ast::Command::FuncDef(n, body, ..)] if n == name => Some(body.clone()),
        _ => None,
    }
}

impl Shell {
    /// For a bad substitution `text` that is an unknown `@` operator
    /// (`${x@Z}`): whether the parameter is set. bash expands an unset
    /// one to nothing, and a set one is a fatal error. `None` for other
    /// bad substitutions.
    pub(crate) fn bad_transform_is_set(&self, text: &[u8]) -> Option<bool> {
        let inner = text.strip_prefix(b"${")?;
        let name_len = match inner.first()? {
            c if c.is_ascii_alphabetic() || *c == b'_' => inner
                .iter()
                .position(|&c| !(c.is_ascii_alphanumeric() || c == b'_'))
                .unwrap_or(inner.len()),
            c if c.is_ascii_digit() => inner
                .iter()
                .position(|c| !c.is_ascii_digit())
                .unwrap_or(inner.len()),
            b'@' | b'*' | b'#' | b'?' | b'-' | b'$' | b'!' => 1,
            _ => return None,
        };
        let name = &inner[..name_len];
        let mut rest = &inner[name_len..];
        let mut sub: Option<&[u8]> = None;
        if rest.first() == Some(&b'[') {
            let close = rest.iter().position(|&c| c == b']')?;
            sub = Some(&rest[1..close]);
            rest = &rest[close + 1..];
        }
        if rest.first() != Some(&b'@') {
            return None;
        }
        let set = match name {
            b"@" | b"*" => !self.positional.is_empty(),
            n if n[0].is_ascii_digit() => {
                let i: usize = std::str::from_utf8(n).ok()?.parse().ok()?;
                i == 0 || i <= self.positional.len()
            }
            n if !n[0].is_ascii_alphabetic() && n[0] != b'_' => true,
            n => self.with_value(n, |v| match (v, sub) {
                (None, _) => false,
                (Some(v), Some(b"@" | b"*")) => !v.is_empty(),
                (Some(Value::Str(_)), Some(s)) => s.trim_ascii() == b"0",
                (Some(Value::Indexed(m)), Some(s)) => std::str::from_utf8(s)
                    .ok()
                    .and_then(|s| s.trim().parse::<i64>().ok())
                    .is_some_and(|i| m.contains_key(&i)),
                (Some(Value::Assoc(a)), Some(s)) => a.get(s).is_some(),
                (Some(v), None) => match v {
                    Value::Str(_) => true,
                    Value::Indexed(m) => m.contains_key(&0),
                    Value::Assoc(a) => a.get(b"0").is_some(),
                },
            }),
        };
        Some(set)
    }

    /// Evaluates an arithmetic expression.
    pub fn arith(&mut self, expr: &[u8]) -> Result<i64, ArithError> {
        self.arith_context(expr, "")
    }

    /// The context is used for non-fatal warnings during assignment.
    pub(crate) fn arith_context(&mut self, expr: &[u8], prefix: &str) -> Result<i64, ArithError> {
        crate::arith::eval(expr, &mut ShellArith(self, prefix))
    }

    pub(crate) fn arith_raw(&mut self, expr: &[u8], prefix: &str) -> Result<i64, ArithError> {
        crate::arith::eval_raw(expr, &mut ShellArith(self, prefix))
    }

    /// Names the builtin in integer assignment errors, for just the
    /// duration of its assignments.
    pub(crate) fn assigning_builtin<T>(&mut self, name: &str, f: impl FnOnce(&mut Self) -> T) -> T {
        let saved = std::mem::replace(&mut self.specials.integer_prefix, format!("{name}: "));
        let result = f(self);
        self.specials.integer_prefix = saved;
        result
    }

    /// Expose global destinations while applying declaration attributes.
    /// The enclosing scope is restored even if an assignment reports an error.
    pub(crate) fn declaration_scope<T>(
        &mut self,
        mut globals: Vec<Vec<u8>>,
        f: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let switch = |sh: &mut Self, names: &mut Vec<Vec<u8>>| {
            for name in names.iter().chain(&sh.specials.hidden_locals) {
                sh.vars.swap_global(name);
            }
            std::mem::swap(names, &mut sh.specials.hidden_locals);
        };
        switch(self, &mut globals);
        let result = f(self);
        switch(self, &mut globals);
        result
    }

    /// Expressions supplying a value or index see the caller's locals
    /// even when the result is to be stored in a global variable.
    pub(crate) fn declaration_input<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        if self.specials.hidden_locals.is_empty() {
            f(self)
        } else {
            self.declaration_scope(Vec::new(), f)
        }
    }

    /// Reports an arithmetic error as bash: `prefix` (`((: `, `let: `...)
    /// and the expression it is in, then the message. An unset variable
    /// under `set -u` ends the shell: the flow to return then.
    pub fn arith_error(&self, prefix: &str, e: &ArithError) -> Option<Flow> {
        if e.expr.is_some() && !e.discard {
            self.error(format!("{prefix}{e}"));
        } else if !e.msg.is_empty() {
            self.error(e.to_string());
        }
        if e.fatal {
            return Some(self.fatal());
        }
        e.discard.then(|| self.discard(true))
    }

    /// Defines the functions a parent shell exported, from environment
    /// variables `BASH_FUNC_name%%=() { body }`, as bash does: not in
    /// privileged mode, nor (in POSIX mode) when the name is not an
    /// identifier. A variable that does not hold one function definition
    /// is passed on as is.
    pub fn import_functions(&mut self) {
        if self.opts.privileged {
            return;
        }
        let mut keys: Vec<Vec<u8>> = self
            .vars
            .iter()
            .filter(|(k, v)| {
                v.exported && k.len() > 12 && k.starts_with(b"BASH_FUNC_") && k.ends_with(b"%%")
            })
            .map(|(k, _)| k.clone())
            .collect();
        keys.sort();
        let shell = lossy(&self.specials.shell_name).into_owned();
        for key in keys {
            let Some(val) = self.vars.get(&key).map(<[u8]>::to_vec) else {
                continue;
            };
            if !val.starts_with(b"() {") {
                continue;
            }
            let name = key[10..key.len() - 2].to_vec();
            let allowed =
                !name.contains(&b'/') && (!self.opts.posix || crate::parser::is_name(&name));
            if allowed {
                let mut text = name.clone();
                text.push(b' ');
                text.extend_from_slice(&val);
                match crate::parser::Parser::new(&text).next_command() {
                    Ok(Some(items)) => match lone_funcdef(&items, &name) {
                        Some(body) => {
                            self.funcs.insert(name.clone(), body);
                            self.specials.func_attrs.entry(name).or_default().exported = true;
                            let _ = self.vars.unset_raw(&key);
                            continue;
                        }
                        None => {
                            let msg = format!(
                                "{shell}: warning: {}: ignoring function definition attempt\n",
                                lossy(&name)
                            );
                            let _ = sys::write_all(2, msg.as_bytes());
                        }
                    },
                    Ok(None) => {}
                    Err(e) => {
                        let msg =
                            format!("{shell}: {}: line {}: {}\n", lossy(&name), e.line, e.msg);
                        let _ = sys::write_all(2, msg.as_bytes());
                    }
                }
            }
            self.status = 1;
            let msg = format!(
                "{shell}: error importing function definition for `{}'\n",
                lossy(&name)
            );
            let _ = sys::write_all(2, msg.as_bytes());
        }
    }

    /// Exported computed variables, and the exported functions as
    /// environment entries
    /// (`BASH_FUNC_name%%=() { ... }\0`), added to `env`.
    pub fn function_environ(&self, env: &mut Vec<Vec<u8>>) {
        // Exported computed variables (`export SHELLOPTS`): their value
        // now.
        for (k, v) in self.vars.iter() {
            if !(v.dynamic && v.exported) {
                continue;
            }
            if let Some(Value::Str(val)) = self.dynamic_value(k) {
                env.retain(|e| !(e.starts_with(k) && e.get(k.len()) == Some(&b'=')));
                let mut e = k.clone();
                e.push(b'=');
                e.extend_from_slice(&val);
                e.push(0);
                env.push(e);
            }
        }
        let mut names: Vec<&Vec<u8>> = self
            .specials
            .func_attrs
            .iter()
            .filter(|(_, a)| a.exported)
            .map(|(k, _)| k)
            .collect();
        names.sort();
        for name in names {
            let Some(body) = self.funcs.get(name) else {
                continue;
            };
            let mut e = b"BASH_FUNC_".to_vec();
            e.extend_from_slice(name);
            e.extend_from_slice(b"%%=");
            e.extend_from_slice(crate::print::function_export_in(body, self.opts.posix).as_bytes());
            e.push(0);
            env.push(e);
        }
    }
}

impl Shell {
    /// Sets the variables a shell starts with: `BASH_VERSION`, `UID`,
    /// `HOSTNAME`, `SHLVL`... and the dynamic ones.
    pub(crate) fn init_vars(&mut self) {
        // Options from the environment (`export SHELLOPTS`) apply.
        let env_opts: Vec<(bool, Vec<u8>)> = [(true, &b"SHELLOPTS"[..]), (false, b"BASHOPTS")]
            .iter()
            .filter_map(|&(o, n)| Some((o, self.vars.var(n)?.scalar()?.to_vec())))
            .collect();
        for name in DYNAMIC {
            let v = self.vars.entry(name);
            v.dynamic = true;
            v.integer = matches!(*name, b"RANDOM" | b"SRANDOM" | b"BASHPID");
            if matches!(*name, b"SHELLOPTS" | b"BASHOPTS") {
                v.readonly = true;
            }
        }
        // The hash table and the aliases, as arrays.
        for name in [&b"BASH_CMDS"[..], b"BASH_ALIASES"] {
            let _ = self.vars.set_value(name, Value::Assoc(Default::default()));
            self.vars.entry(name).dynamic = true;
        }
        for name in [&b"BASH_ARGC"[..], b"BASH_ARGV"] {
            let _ = self.vars.set_array(name, Vec::new());
        }
        for (set_o, list) in env_opts {
            for name in list.split(|&c| c == b':') {
                if set_o {
                    crate::builtins::enable_option(self, name);
                } else {
                    self.shopt.set(name, true);
                }
            }
        }
        let arch = machine();
        let machtype = format!("{arch}-pc-linux-gnu");
        let set = |sh: &mut Shell, k: &[u8], v: &[u8]| {
            let _ = sh.vars.set(k, v);
        };
        set(self, b"BASH_VERSION", BASH_COMPAT_VERSION.as_bytes());
        set(self, b"AZSH_VERSION", crate::VERSION.as_bytes());
        set(self, b"HOSTTYPE", arch.as_bytes());
        set(self, b"OSTYPE", b"linux-gnu");
        if self.vars.get(b"COMP_WORDBREAKS").is_none() {
            set(self, b"COMP_WORDBREAKS", b" \t\n\"'@><=;|&(:");
        }
        set(self, b"MACHTYPE", machtype.as_bytes());
        let host = oscall::process::linux::system_name()
            .map(|n| n.host_name().to_vec())
            .unwrap_or_default();
        set(self, b"HOSTNAME", &host);
        let bash = std::fs::read_link("/proc/self/exe")
            .map(|p| {
                use std::os::unix::ffi::OsStringExt;
                p.into_os_string().into_vec()
            })
            .unwrap_or_else(|_| self.arg0.clone());
        set(self, b"BASH", &bash);
        let _ = self.vars.set_array(
            b"BASH_VERSINFO",
            ["5", "3", "0", "1", "release", machtype.as_str()]
                .iter()
                .map(|s| s.as_bytes().to_vec())
                .collect(),
        );
        self.vars.set_readonly(b"BASH_VERSINFO");
        let uid = oscall::process::linux::user_id();
        let euid = oscall::process::linux::effective_user_id();
        for (k, v) in [(&b"UID"[..], uid), (b"EUID", euid)] {
            if self.vars.var(k).is_some_and(|v| v.readonly) {
                continue;
            }
            set(self, k, v.to_string().as_bytes());
            let var = self.vars.entry(k);
            var.integer = true;
            var.readonly = true;
        }
        // As bash: `SHELL`, when unset, is the user's login shell.
        if self.vars.get(b"SHELL").is_none() {
            let shell = login_shell(uid).unwrap_or_else(|| b"/bin/sh".to_vec());
            set(self, b"SHELL", &shell);
        }
        let gid = oscall::process::linux::group_id();
        let mut groups = vec![gid];
        for g in oscall::process::linux::groups_vec().unwrap_or_default() {
            if !groups.contains(&g) {
                groups.push(g);
            }
        }
        let _ = self.vars.set_array(
            b"GROUPS",
            groups.iter().map(|g| g.to_string().into_bytes()).collect(),
        );
        // Assignments to `GROUPS` are ignored until it is unset.
        self.vars.entry(b"GROUPS").dynamic = true;
        let ppid = self.vars.entry(b"PPID");
        ppid.integer = true;
        ppid.readonly = true;
        if self.vars.get(b"OPTERR").is_none() {
            set(self, b"OPTERR", b"1");
        }
        self.vars.entry(b"OPTIND").integer = true;
        if self.vars.get(b"TERM").is_none() {
            set(self, b"TERM", b"dumb");
        }
        // `OLDPWD` starts unset (unless the environment names a
        // directory), but exported.
        let oldpwd_dir = self
            .vars
            .get(b"OLDPWD")
            .is_some_and(|d| sys::open_handle(d, true).is_ok());
        if !oldpwd_dir {
            let _ = self.vars.unset_raw(b"OLDPWD");
            self.vars.export(b"OLDPWD", true);
        }
        let lvl = self
            .vars
            .get(b"SHLVL")
            .and_then(|v| std::str::from_utf8(v).ok()?.trim().parse::<i64>().ok())
            .unwrap_or(0);
        set(self, b"SHLVL", (lvl + 1).max(0).to_string().as_bytes());
        self.vars.export(b"SHLVL", true);
        // `$_` from the environment is not passed on as is.
        if let Some(v) = self.vars.var_mut(b"_") {
            v.exported = false;
        }
    }

    /// Whether `name` is one of the computed variables (and was not
    /// unset).
    fn is_dynamic(&self, name: &[u8]) -> bool {
        self.vars.var(name).is_some_and(|v| v.dynamic)
    }

    /// The value of a computed variable.
    fn dynamic_value(&self, name: &[u8]) -> Option<Value> {
        let s = |x: String| Some(Value::Str(x.into_bytes()));
        let list = |v: Vec<Vec<u8>>| {
            Some(Value::Indexed(
                v.into_iter()
                    .enumerate()
                    .map(|(i, x)| (i as i64, x))
                    .collect(),
            ))
        };
        let sp = &self.specials;
        match name {
            b"RANDOM" => {
                let pid = sys::getpid();
                if sp.rand_pid.get() != pid {
                    sp.rand_pid.set(pid);
                    sp.rand_seed.set(random_u32());
                }
                let mut rv;
                loop {
                    let seed = intrand32(sp.rand_seed.get());
                    sp.rand_seed.set(seed);
                    rv = ((seed >> 16) ^ (seed & 65535)) & 0x7fff;
                    if rv != sp.last_random.get() {
                        break;
                    }
                }
                sp.last_random.set(rv);
                s(rv.to_string())
            }
            b"SRANDOM" => s(random_u32().to_string()),
            b"SECONDS" => s((sp.seconds_base + now().0 - sp.seconds_at).to_string()),
            b"EPOCHSECONDS" => s(now().0.to_string()),
            b"EPOCHREALTIME" => {
                let (sec, us) = now();
                s(format!("{sec}.{us:06}"))
            }
            b"BASHPID" => s(sys::getpid().to_string()),
            b"LINENO" => s(sp.lineno.to_string()),
            b"BASH_COMMAND" => s(self.bash_command.clone()),
            b"BASH_CMDS" => {
                let mut table = Assoc::for_table(256);
                for (key, value) in self.resolver.entries() {
                    table.insert(key.clone(), value.clone());
                }
                Some(Value::Assoc(table))
            }
            b"BASH_ALIASES" => {
                let mut table = Assoc::for_table(64);
                for key in sp.alias_order.iter().rev() {
                    if let Some(value) = self.misc.aliases.get(key) {
                        table.insert(key.clone(), value.clone());
                    }
                }
                // Embedders can also install aliases through the public map.
                if table.len() != self.misc.aliases.len() {
                    for (key, value) in &self.misc.aliases {
                        table.insert(key.clone(), value.clone());
                    }
                }
                Some(Value::Assoc(table))
            }
            b"BASH_SUBSHELL" => s(self.subshell_level.to_string()),
            b"PIPESTATUS" => list(
                self.pipestatus
                    .iter()
                    .map(|n| n.to_string().into_bytes())
                    .collect(),
            ),
            b"DIRSTACK" => {
                let mut v = vec![crate::builtins_misc::current_dir(self)];
                v.extend(self.misc.dirstack.iter().cloned());
                list(v)
            }
            b"GROUPS" => self.vars.var(name).and_then(|v| v.value.clone()),
            b"SHELLOPTS" => s(crate::builtins::shellopts(self)),
            b"BASHOPTS" => {
                let on: Vec<&str> = crate::shopt::ShoptOptions::NAMES
                    .iter()
                    .copied()
                    .filter(|n| self.shopt.get(n.as_bytes()) == Some(true))
                    .collect();
                s(on.join(":"))
            }
            b"BASH_ARGV0" => Some(Value::Str(self.arg0.clone())),
            b"FUNCNAME" | b"BASH_SOURCE" | b"BASH_LINENO" => {
                // As bash, `FUNCNAME` exists only while a function runs.
                if name == b"FUNCNAME" && sp.frames.iter().all(|f| f.sourced) {
                    return None;
                }
                let v = self.call_stack(name);
                list(v)
            }
            _ => None,
        }
    }

    /// One of `FUNCNAME`, `BASH_SOURCE`, `BASH_LINENO` as the call stack
    /// holds it, innermost first, `main` included (a script, not `-c`).
    pub(crate) fn call_stack(&self, name: &[u8]) -> Vec<Vec<u8>> {
        let sp = &self.specials;
        let mut v: Vec<Vec<u8>> = Vec::new();
        for (i, f) in sp.frames.iter().enumerate().rev() {
            v.push(match name {
                b"FUNCNAME" => f.func.clone(),
                b"BASH_SOURCE" => sp
                    .frames
                    .get(i + 1)
                    .map_or_else(|| sp.source.clone(), |n| n.source.clone()),
                _ => f.line.to_string().into_bytes(),
            });
        }
        if !self.opts_command_string() {
            v.push(match name {
                b"FUNCNAME" => b"main".to_vec(),
                b"BASH_SOURCE" => sp
                    .frames
                    .first()
                    .map_or_else(|| sp.source.clone(), |f| f.source.clone()),
                _ => b"0".to_vec(),
            });
        }
        v
    }

    /// Running `-c`: bash then has no `main` frame.
    fn opts_command_string(&self) -> bool {
        self.specials
            .frames
            .first()
            .map_or(&self.specials.source, |f| &f.source)
            .is_empty()
    }

    /// Enters a function call (for `$FUNCNAME`...): `$BASH_SOURCE` is
    /// then the file the function was defined in.
    pub(crate) fn push_frame(&mut self, func: &[u8]) {
        let f = Frame {
            func: func.to_vec(),
            source: self.specials.source.clone(),
            line: self.specials.lineno,
            sourced: false,
            saved_options: None,
        };
        self.specials.frames.push(f);
        if let Some(src) = self.specials.func_source.get(func) {
            self.specials.source = src.clone();
        }
    }

    /// Enters a `source`d file (a `source` frame, as bash).
    pub(crate) fn push_source_frame(&mut self, path: &[u8]) {
        let f = Frame {
            func: b"source".to_vec(),
            source: std::mem::replace(&mut self.specials.source, path.to_vec()),
            line: self.specials.lineno,
            sourced: true,
            saved_options: None,
        };
        self.specials.frames.push(f);
    }

    /// Leaves a function call or `source`d file.
    pub(crate) fn pop_frame(&mut self) {
        if let Some(f) = self.specials.frames.pop() {
            self.specials.lineno = f.line;
            self.specials.source = f.source;
            if let Some(saved) = f.saved_options {
                crate::builtins::restore_options(self, &saved);
            }
        }
    }

    /// Runs `f` on the whole value of variable `name` (after namerefs),
    /// computed for the special variables. An element reference
    /// (`declare -n r=a[1]`) is a one-element value.
    pub fn with_value<R>(&self, name: &[u8], f: impl FnOnce(Option<&Value>) -> R) -> R {
        if self.vars.local_self_ref(name) {
            self.error(format!("warning: {}: circular name reference", lossy(name)));
            return f(self.vars.global_var(name).and_then(|v| v.value.as_ref()));
        }
        if self.vars.is_circular(name) {
            self.error(format!("warning: {}: circular name reference", lossy(name)));
            return f(None);
        }
        let n = self.vars.resolve(name);
        if let Some((base, sub)) = split_subscript(n) {
            let elem = self.elem_by_text(base, sub).map(Value::Str);
            return f(elem.as_ref());
        }
        if self.is_dynamic(n) {
            let v = self.dynamic_value(n);
            return f(v.as_ref());
        }
        f(self.vars.value(n))
    }

    fn elem_by_text(&self, base: &[u8], sub: &[u8]) -> Option<Vec<u8>> {
        let is_assoc = self.vars.var(base).is_some_and(Var::is_assoc);
        if is_assoc {
            return self.var_key(base, sub);
        }
        let i = match std::str::from_utf8(sub).ok()?.trim().parse() {
            Ok(i) => i,
            // `declare -n r='a[i]'`: the index is evaluated when used.
            Err(_) => crate::arith::eval(sub, &mut ReadArith(self, 0)).ok()?,
        };
        self.var_index(base, i)
    }

    /// The scalar value of variable `name`: a string, or element 0 of
    /// an array.
    pub fn var_scalar(&self, name: &[u8]) -> Option<Vec<u8>> {
        self.with_value(name, |v| v.and_then(Value::scalar).map(<[u8]>::to_vec))
    }

    /// Every element of variable `name`, in order.
    pub fn var_values(&self, name: &[u8]) -> Option<Vec<Vec<u8>>> {
        self.with_value(name, |v| v.map(Value::values))
    }

    /// The keys of variable `name` (`${!a[@]}`).
    pub fn var_keys(&self, name: &[u8]) -> Vec<Vec<u8>> {
        self.with_value(name, |v| v.map(Value::keys).unwrap_or_default())
    }

    /// Element `i` of an indexed array (negative: from the end).
    pub fn var_index(&self, name: &[u8], i: i64) -> Option<Vec<u8>> {
        self.with_value(name, |v| match v? {
            Value::Str(s) => (i == 0 || i == -1).then(|| s.clone()),
            Value::Indexed(m) => m.get(&crate::vars::array_index(m, i)).cloned(),
            Value::Assoc(a) => a.get(i.to_string().as_bytes()).map(<[u8]>::to_vec),
        })
    }

    /// Read one key directly, even for tables computed on demand.
    pub(crate) fn var_key(&self, name: &[u8], key: &[u8]) -> Option<Vec<u8>> {
        let resolved = self.vars.resolve(name);
        if self.is_dynamic(resolved) {
            match resolved {
                b"BASH_CMDS" => return self.resolver.get(key),
                b"BASH_ALIASES" => return self.misc.aliases.get(key).cloned(),
                _ => {}
            }
        }
        self.vars.get_key(resolved, key).map(<[u8]>::to_vec)
    }

    /// Whether `name` (after namerefs) is an associative array.
    pub fn is_assoc(&self, name: &[u8]) -> bool {
        let n = self.vars.resolve(name);
        self.vars.var(n).is_some_and(Var::is_assoc)
    }

    /// Whether `name` (after namerefs) is an array.
    pub fn is_array(&self, name: &[u8]) -> bool {
        let n = self.vars.resolve(name);
        self.vars
            .var(n)
            .is_some_and(|v| v.is_assoc() || v.is_indexed())
            || (self.is_dynamic(n)
                && matches!(
                    n,
                    b"PIPESTATUS" | b"FUNCNAME" | b"BASH_SOURCE" | b"BASH_LINENO" | b"DIRSTACK"
                ))
    }

    /// An index counted from the end of an array or scalar.
    fn absolute_index(&self, name: &[u8], i: i64) -> i64 {
        self.with_value(name, |v| match v {
            Some(Value::Indexed(m)) => crate::vars::array_index(m, i),
            Some(Value::Str(_)) if i < 0 => i + 1,
            _ => i,
        })
    }

    /// Resolve the stored subscript text only when a nameref is used.
    pub(crate) fn expand_nameref_target(
        &mut self,
        name: &[u8],
    ) -> Result<Option<ElementTarget>, Flow> {
        if !self.vars.var(name).is_some_and(|v| v.nameref) {
            return Ok(None);
        }
        let target = self.vars.resolve(name).to_vec();
        let Some((base, sub)) = split_subscript(&target) else {
            return Ok(None);
        };
        // A stored subscript can itself contain $ref. Detect cycles before
        // re-entering the word expander.
        let active = &mut self.specials.active_refs;
        if active.len() >= crate::vars::NAMEREF_DEPTH || active.iter().any(|n| n == name) {
            self.error(format!("{}: circular name reference", lossy(name)));
            return Err(Flow::Error(1));
        }
        active.push(name.to_vec());
        let text = self.expand_element_subscript(base, sub);
        self.specials.active_refs.pop();
        Ok(Some((base.to_vec(), text?)))
    }

    pub(crate) fn expand_element_subscript(
        &mut self,
        base: &[u8],
        sub: &[u8],
    ) -> Result<Vec<u8>, Flow> {
        let word = if self.is_assoc(base) {
            crate::parser::parse_subscript(sub)
        } else {
            crate::parser::parse_arith_subscript(sub)
        };
        match word {
            Some(w) => self.expand_string(&w),
            None => Ok(sub.to_vec()),
        }
    }

    /// Evaluates a subscript of an indexed array.
    pub fn eval_subscript(&mut self, w: &Word) -> Result<i64, Flow> {
        let text = self.expand_string(w)?;
        self.arith_subscript(&text)
    }

    fn arith_subscript(&mut self, text: &[u8]) -> Result<i64, Flow> {
        match self.declaration_input(|sh| sh.arith(text)) {
            Ok(v) => Ok(v),
            // As bash: this one also abandons an `eval` or `-c` text.
            Err(e) => Err(self.arith_error("", &e).unwrap_or(self.discard(true))),
        }
    }

    fn readonly_error(&self, name: &[u8]) -> Flow {
        self.report_error(format!("{}: readonly variable", lossy(name)))
            .unwrap_or(Flow::Error(1))
    }

    fn var_error(&self, name: &[u8], e: VarError, sub: &[u8]) -> Flow {
        match e {
            VarError::ReadOnly => self.readonly_error(name),
            VarError::BadSubscript => self
                .report_error(format!(
                    "{}[{}]: bad array subscript",
                    lossy(name),
                    lossy(sub)
                ))
                .unwrap_or(Flow::Error(1)),
        }
    }

    /// Applies the attributes of `name` to a value being assigned:
    /// integer evaluation (adding to `cur` for `+=`), case conversion.
    /// Without `-i`, `+=` appends to `cur`.
    pub(crate) fn convert_value(
        &mut self,
        name: &[u8],
        value: Vec<u8>,
        cur: Option<Vec<u8>>,
    ) -> Result<Vec<u8>, Flow> {
        let n = self.vars.resolve(name);
        let n = split_subscript(n).map_or(n, |(b, _)| b);
        let (integer, lower, upper, cap) = match self.vars.var(n) {
            Some(v) => (v.integer, v.lower, v.upper, v.cap),
            None => (false, false, false, false),
        };
        let mut value = if integer {
            let prefix = self.specials.integer_prefix.clone();
            let mut integer_value = |text: &[u8]| {
                self.declaration_input(|sh| sh.arith_raw(text, &prefix))
                    .map_err(|e| self.arith_error(&prefix, &e).unwrap_or(self.discard(true)))
            };
            let mut v = integer_value(&value)?;
            if let Some(c) = cur {
                let c = integer_value(&c)?;
                v = c.wrapping_add(v);
            }
            v.to_string().into_bytes()
        } else if let Some(mut c) = cur {
            c.extend_from_slice(&value);
            c
        } else {
            value
        };
        if upper {
            value = self.case_map(&value, crate::ast::CaseOp::Upper, true, &[]);
        } else if lower {
            value = self.case_map(&value, crate::ast::CaseOp::Lower, true, &[]);
        } else if cap {
            value = self.case_map(&value, crate::ast::CaseOp::Lower, true, &[]);
            value = self.case_map(&value, crate::ast::CaseOp::Upper, false, &[]);
        }
        Ok(value)
    }

    /// Sets a variable, applying its attributes (`-i`, `-l`, `-u`) and
    /// namerefs; reports a read-only one.
    pub fn set_var(&mut self, name: &[u8], value: impl Into<Vec<u8>>) -> Result<(), Flow> {
        self.assign_scalar(name, value.into(), false)
    }

    /// Each word in a `for` loop rebinds a nameref to that word. The
    /// previous target, even a read-only variable, is left alone.
    pub(crate) fn assign_loop_variable(&mut self, name: &[u8], value: Vec<u8>) -> Result<(), Flow> {
        let Some(reference) = self.vars.resolve_ref(name).1 else {
            return self.set_var(name, value);
        };
        if self.vars.var(reference).is_some_and(|v| v.readonly) {
            return Err(self.readonly_error(reference));
        }
        if !valid_ref_target(&value) {
            return Err(self
                .report_error(format!("`{}': not a valid identifier", lossy(&value)))
                .unwrap_or(Flow::Error(1)));
        }
        let reference = reference.to_vec();
        self.vars.entry(&reference).value = Some(Value::Str(value));
        Ok(())
    }

    /// `name=value` or `name+=value`.
    pub fn assign_scalar(&mut self, name: &[u8], value: Vec<u8>, append: bool) -> Result<(), Flow> {
        if self.vars.local_self_ref(name) {
            self.error(format!(
                "warning: {}: maximum nameref depth ({}) exceeded",
                lossy(name),
                crate::vars::NAMEREF_DEPTH
            ));
            self.vars.swap_global(name);
            // The hidden global can itself be an unbound reference
            // subsequently assigned its own name.
            if let Some(v) = self.vars.var_mut(name)
                && v.nameref
                && !v.readonly
                && v.scalar() == Some(name)
            {
                v.nameref = false;
                v.value = None;
            }
            let result = self.assign_resolved_scalar(name, value, append);
            self.vars.swap_global(name);
            return result;
        }
        self.assign_resolved_scalar(name, value, append)
    }

    fn assign_resolved_scalar(
        &mut self,
        name: &[u8],
        value: Vec<u8>,
        append: bool,
    ) -> Result<(), Flow> {
        if self.vars.is_circular(name) {
            return Err(self
                .report_error(format!("warning: {}: circular name reference", lossy(name)))
                .unwrap_or(Flow::Error(1)));
        }
        if let Some((base, sub)) = self.expand_nameref_target(name)? {
            if base == name {
                if self
                    .vars
                    .var(name)
                    .and_then(Var::scalar)
                    .is_some_and(|v| split_subscript(v).is_some())
                {
                    self.error(format!(
                        "`{}': not a valid identifier",
                        lossy(self.vars.resolve(name))
                    ));
                    return Err(self.discard(false));
                }
                // A chain terminating at a subscript on its starting
                // name becomes an array on assignment.
                self.remove_nameref_for_array(name)?;
            }
            return self.assign_element(&base, &sub, value, append);
        }
        let resolved = self.vars.resolve(name).to_vec();
        if self.is_dynamic(&resolved) {
            if self.vars.var(&resolved).is_some_and(|v| v.readonly) {
                return Err(self.readonly_error(&resolved));
            }
            match resolved.as_slice() {
                b"RANDOM" => {
                    let seed = std::str::from_utf8(&value)
                        .ok()
                        .and_then(|s| s.trim().parse::<u64>().ok())
                        .unwrap_or(0);
                    self.specials.rand_seed.set(seed as u32);
                    self.specials.last_random.set(0);
                    self.specials.rand_pid.set(sys::getpid());
                    return Ok(());
                }
                b"SECONDS" => {
                    let v = self.arith(&value).unwrap_or(0);
                    self.specials.seconds_base = v;
                    self.specials.seconds_at = now().0;
                    return Ok(());
                }
                // Element 0 of these: ignored.
                b"GROUPS" | b"DIRSTACK" => return Ok(()),
                b"BASH_CMDS" | b"BASH_ALIASES" => {
                    return self.assign_element(&resolved, b"0", value, append);
                }
                b"BASH_ARGV0" => {
                    self.arg0 = value;
                    return Ok(());
                }
                b"BASH_SUBSHELL" => {
                    let v = self.arith(&value).unwrap_or(0);
                    self.subshell_level = v.clamp(0, u32::MAX as i64) as u32;
                    return Ok(());
                }
                _ => {}
            }
        }
        // A nameref without a target: the value names one.
        if self
            .vars
            .var(&resolved)
            .is_some_and(|v| v.nameref && v.scalar().is_none_or(<[u8]>::is_empty))
            && !valid_ref_target(&value)
        {
            return Err(self
                .report_error(format!(
                    "{}`{}': not a valid identifier",
                    self.specials.integer_prefix,
                    lossy(&value)
                ))
                .unwrap_or(Flow::Error(1)));
        }
        let cur = if append {
            Some(self.var_scalar(name).unwrap_or_default())
        } else {
            None
        };
        let value = self.convert_value(name, value, cur)?;
        self.store_scalar(name, &resolved, value)
            .map_err(|_| self.readonly_error(&resolved))
    }

    /// Store a converted value. An arithmetic result is already decimal
    /// and must not recursively pass through integer conversion.
    fn store_scalar(
        &mut self,
        name: &[u8],
        resolved: &[u8],
        value: Vec<u8>,
    ) -> Result<(), crate::vars::ReadOnly> {
        self.vars.set(name, value)?;
        if resolved == b"POSIXLY_CORRECT" {
            crate::builtins::set_posix(self, true);
        } else if resolved == b"IGNOREEOF" {
            self.opts.ignoreeof = true;
        } else if resolved == b"BASH_XTRACEFD" {
            let value = self.vars.get(resolved).map(<[u8]>::to_vec);
            self.set_xtrace_fd(value.as_deref());
        }
        if resolved == b"PATH" {
            self.resolver.clear();
        }
        // An assignment to OPTIND restarts `getopts` (bash).
        if resolved == b"OPTIND" {
            self.misc.getopts_char = 0;
        }
        if self.opts.allexport {
            self.vars.export(resolved, true);
        }
        Ok(())
    }

    pub(crate) fn remove_nameref_for_array(&mut self, name: &[u8]) -> Result<(), Flow> {
        if let Some(var) = self.vars.var_mut(name)
            && var.nameref
        {
            if var.readonly {
                return Err(self.readonly_error(name));
            }
            var.nameref = false;
            var.value = None;
            self.error(format!(
                "warning: {}: removing nameref attribute",
                lossy(name)
            ));
        }
        Ok(())
    }

    /// A nameref to one element may be a scalar destination, but cannot
    /// serve as a whole array or carry a second subscript.
    pub(crate) fn array_target<'a>(&'a self, name: &'a [u8]) -> Result<&'a [u8], Flow> {
        let resolved = self.vars.resolve(name);
        if !crate::parser::is_name(resolved) {
            self.error(format!(
                "{}`{}': not a valid identifier",
                self.specials.integer_prefix,
                lossy(resolved)
            ));
            return Err(Flow::Error(1));
        }
        Ok(resolved)
    }

    /// `name[sub]=value` (`+=` with `append`): `sub` is a key for an
    /// associative array, else an arithmetic index.
    pub fn assign_element(
        &mut self,
        name: &[u8],
        sub: &[u8],
        value: Vec<u8>,
        append: bool,
    ) -> Result<(), Flow> {
        let resolved = self.array_target(name)?.to_vec();
        if self.vars.var(&resolved).is_some_and(|v| v.nameref) {
            return Err(self
                .report_error("`': not a valid identifier")
                .unwrap_or(Flow::Error(1)));
        }
        if !self.is_assoc(name) && matches!(sub, b"*" | b"@") {
            return Err(self.var_error(&resolved, VarError::BadSubscript, sub));
        }
        let readonly = self.vars.var(&resolved).is_some_and(|v| v.readonly);
        if self.is_dynamic(&resolved) && matches!(&resolved[..], b"GROUPS" | b"DIRSTACK") {
            if readonly {
                return Err(self.readonly_error(&resolved));
            }
            let i = self.arith_subscript(sub)?;
            if resolved == b"DIRSTACK" {
                self.set_dirstack(i, value, append);
            }
            return Ok(());
        }
        if self.is_assoc(name) {
            if sub.is_empty() {
                return Err(self.var_error(&resolved, VarError::BadSubscript, sub));
            }
            if readonly {
                return Err(self.readonly_error(&resolved));
            }
            let cur = if append {
                Some(self.var_key(name, sub).unwrap_or_default())
            } else {
                None
            };
            let value = self.convert_value(name, value, cur)?;
            if self.is_dynamic(&resolved) && matches!(&resolved[..], b"BASH_CMDS" | b"BASH_ALIASES")
            {
                crate::builtins::table_assign(self, &resolved, sub, &value);
                return Ok(());
            }
            return self
                .vars
                .set_key(name, sub.to_vec(), value)
                .map_err(|e| self.var_error(&resolved, e, sub));
        }
        let i = self.arith_subscript(sub)?;
        if i < 0 && self.absolute_index(name, i) < 0 {
            return Err(self.var_error(&resolved, VarError::BadSubscript, sub));
        }
        if readonly {
            return Err(self.readonly_error(&resolved));
        }
        let cur = if append {
            Some(self.var_index(name, i).unwrap_or_default())
        } else {
            None
        };
        let value = self.convert_value(name, value, cur)?;
        self.vars
            .set_index(name, i, value)
            .map_err(|e| self.var_error(&resolved, e, sub))
    }

    /// `DIRSTACK[i]=value` (`+=` with `append`): changes entry `i` of
    /// the directory stack. As bash, entry 0 (the current directory) and
    /// indices past the end are left alone.
    fn set_dirstack(&mut self, i: i64, value: Vec<u8>, append: bool) {
        let len = self.misc.dirstack.len() as i64 + 1;
        let i = if i < 0 { len + i } else { i };
        if i >= 1
            && let Some(slot) = self.misc.dirstack.get_mut(i as usize - 1)
        {
            if append {
                slot.extend_from_slice(&value);
            } else {
                *slot = value;
            }
        }
    }

    /// Makes `name` an indexed array of `values` (attributes applied).
    pub fn set_array_var(&mut self, name: &[u8], values: Vec<Vec<u8>>) -> Result<(), Flow> {
        let items = values.into_iter().map(|v| (None, v, false)).collect();
        self.assign_array(name, items, false)
    }

    /// `name=(...)`, `name+=(...)`: each item is an optional key or index
    /// text, a value, and whether it is `[k]+=v`.
    pub fn assign_array(
        &mut self,
        name: &[u8],
        items: Vec<ArrayElem>,
        append: bool,
    ) -> Result<(), Flow> {
        let resolved = self.array_target(name)?.to_vec();
        if self.vars.var(&resolved).is_some_and(|v| v.readonly) {
            return Err(self.readonly_error(&resolved));
        }
        if let Some(v) = self.vars.var_mut(&resolved) {
            v.empty_decl = false;
            if v.nameref {
                v.nameref = false;
                self.error(format!(
                    "warning: {}: removing nameref attribute",
                    lossy(&resolved)
                ));
            }
        }
        if self.is_dynamic(&resolved) && matches!(&resolved[..], b"GROUPS" | b"DIRSTACK") {
            if resolved == b"DIRSTACK" {
                let mut next = if append {
                    self.misc.dirstack.len() as i64 + 1
                } else {
                    0
                };
                for (key, value, app) in items {
                    let i = match key {
                        Some(k) => self.arith_subscript(&k)?,
                        None => next,
                    };
                    next = i.saturating_add(1);
                    self.set_dirstack(i, value, app);
                }
            }
            return Ok(());
        }
        if self.is_assoc(name) {
            if !append
                && let Some(Value::Assoc(a)) =
                    self.vars.var_mut(&resolved).and_then(|v| v.value.as_mut())
            {
                a.clear();
            }
            let has_keys = items.iter().any(|i| i.0.is_some());
            let mut pending_key: Option<Vec<u8>> = None;
            for (key, value, app) in items {
                let (key, value) = match key {
                    Some(k) => (k, value),
                    None if has_keys => {
                        self.error(format!(
                            "{}: {}: must use subscript when assigning associative array",
                            lossy(&resolved),
                            lossy(&value)
                        ));
                        continue;
                    }
                    // `m=(k1 v1 k2 v2)`
                    None => match pending_key.take() {
                        None => {
                            pending_key = Some(value);
                            continue;
                        }
                        Some(k) => (k, value),
                    },
                };
                if has_keys || !key.is_empty() {
                    self.assign_element(name, &key, value, app)?;
                }
            }
            if let Some(k) = pending_key.filter(|k| !k.is_empty()) {
                self.assign_element(name, &k, Vec::new(), false)?;
            }
            return Ok(());
        }
        let mut next = if append {
            self.absolute_index(name, -1).checked_add(1)
        } else {
            let _ = self.vars.set_value(name, Value::Indexed(BTreeMap::new()));
            Some(0)
        };
        if append && self.vars.var(&resolved).is_none_or(|v| v.value.is_none()) {
            let _ = self.vars.set_value(name, Value::Indexed(BTreeMap::new()));
        }
        for (key, value, app) in items {
            let bad = |sh: &Shell, sub: &[u8], reason: &str| {
                sh.error(format!("[{}]={}: {reason}", lossy(sub), lossy(&value)));
                Flow::Error(1)
            };
            let i = match key.as_deref() {
                Some(b"") => return Err(bad(self, b"", "bad array subscript")),
                Some(k @ (b"*" | b"@")) => {
                    return Err(bad(self, k, "cannot assign to non-numeric index"));
                }
                Some(k) => self.arith_subscript(k)?,
                None => next.ok_or_else(|| {
                    self.var_error(
                        &resolved,
                        VarError::BadSubscript,
                        i64::MIN.to_string().as_bytes(),
                    )
                })?,
            };
            let i = if i < 0 {
                let absolute = self.absolute_index(name, i);
                if absolute < 0 {
                    return Err(bad(
                        self,
                        key.as_deref().unwrap_or_default(),
                        "bad array subscript",
                    ));
                }
                absolute
            } else {
                i
            };
            let cur = if app { self.var_index(name, i) } else { None };
            let value = self.convert_value(name, value, cur)?;
            if let Err(e) = self.vars.set_index(name, i, value) {
                return Err(self.var_error(&resolved, e, i.to_string().as_bytes()));
            }
            next = i.checked_add(1);
        }
        Ok(())
    }

    /// Expands the elements of `name=(...)`.
    pub(crate) fn expand_array_items(
        &mut self,
        items: &[ArrayItem],
        associative: bool,
    ) -> Result<Vec<ArrayElem>, Flow> {
        let mut out = Vec::new();
        // The first word selects alternating key/value or [key]=value
        // syntax for the entire associative assignment. Neither form
        // performs field splitting or pathname expansion.
        let pairs = associative && items.first().is_some_and(|it| it.key.is_none());
        for it in items {
            if pairs {
                let mut word = Vec::new();
                if let Some(k) = &it.key {
                    word.push(b'[');
                    word.extend(self.expand_string(k)?);
                    word.extend_from_slice(if it.append { b"]+=" } else { b"]=" });
                }
                word.extend(self.expand_assignment(&it.value)?);
                if out.len().is_multiple_of(2) && word.is_empty() {
                    self.error(format!(
                        "{}: bad array subscript",
                        crate::print::word(&it.value)
                    ));
                }
                out.push((None, word, false));
                continue;
            }
            match &it.key {
                Some(k) => {
                    let mut key = self.expand_string(k)?;
                    if !associative && key.contains(&1) {
                        // An indexed key loses escapes on control bytes
                        // before the arithmetic expression is dequoted.
                        let mut bytes = key.into_iter().peekable();
                        key = std::iter::from_fn(|| {
                            let b = bytes.next()?;
                            if b == 1 && matches!(bytes.peek(), Some(1 | 127)) {
                                bytes.next()
                            } else {
                                Some(b)
                            }
                        })
                        .collect();
                        crate::expand::dequote_controls(&mut key, false);
                    }
                    let v = self.expand_assignment(&it.value)?;
                    out.push((Some(key), v, it.append));
                }
                None => {
                    for v in self.expand_words(std::slice::from_ref(&it.value))? {
                        out.push((None, v, false));
                    }
                }
            }
        }
        Ok(out)
    }

    /// Performs an assignment. Returns how `set -x` shows it
    /// (`name=value`, `a[1]=x`, `a=(x y)`).
    pub fn run_assignment(&mut self, a: &Assign) -> Result<Vec<u8>, Flow> {
        use crate::shell::quote_for_trace;
        // An empty value shows as `name=`.
        let q = |v: &[u8]| {
            if v.is_empty() {
                Vec::new()
            } else {
                quote_for_trace(v)
            }
        };
        let mut shown = a.name.clone();
        match (&a.value, &a.index) {
            (AssignValue::Scalar(w), None) => {
                let v = self.expand_assignment(w)?;
                shown.extend_from_slice(if a.append { b"+=" } else { b"=" });
                shown.extend_from_slice(&q(&v));
                self.assign_scalar(&a.name, v, a.append)?;
            }
            (AssignValue::Scalar(w), Some(idx)) => {
                let sub = self.expand_string(idx)?;
                let v = self.expand_assignment(w)?;
                if idx.is_empty() {
                    return Err(self.var_error(&a.name, VarError::BadSubscript, b""));
                }
                shown.push(b'[');
                shown.extend_from_slice(&sub);
                shown.extend_from_slice(if a.append { b"]+=" } else { b"]=" });
                shown.extend_from_slice(&q(&v));
                self.assign_element(&a.name, &sub, v, a.append)?;
            }
            (AssignValue::Array(_), Some(idx)) => {
                self.error(format!(
                    "{}[{}]: cannot assign list to array member",
                    lossy(&a.name),
                    crate::print::word(idx)
                ));
                return Err(Flow::Error(1));
            }
            (AssignValue::Array(source), None) => {
                let items = self.expand_array_items(source, self.is_assoc(&a.name))?;
                // `set -x` shows the elements as written, as bash does.
                shown.extend_from_slice(if a.append { b"+=(" } else { b"=(" });
                for (i, it) in source.iter().enumerate() {
                    if i > 0 {
                        shown.push(b' ');
                    }
                    if let Some(k) = &it.key {
                        shown.push(b'[');
                        shown.extend_from_slice(crate::print::word(k).as_bytes());
                        shown.extend_from_slice(if it.append { b"]+=" } else { b"]=" });
                    }
                    shown.extend_from_slice(crate::print::word(&it.value).as_bytes());
                }
                shown.push(b')');
                self.assign_array(&a.name, items, a.append)?;
            }
        }
        Ok(shown)
    }

    /// The text a declaration builtin gets for an argument written as an
    /// assignment: `name=value`, `name[sub]+=value`, or for an array
    /// `name=(...)` with each element quoted (and recorded in
    /// [`Specials::compound_args`]).
    pub(crate) fn decl_assign_text(&mut self, a: &Assign) -> Result<Vec<u8>, Flow> {
        self.decl_assign_text_with_args(a, &[])
    }

    /// A declaration's option words specify how to expand a compound
    /// assignment even when it creates the array for the first time.
    pub(crate) fn decl_assign_text_with_args(
        &mut self,
        a: &Assign,
        args: &[Vec<u8>],
    ) -> Result<Vec<u8>, Flow> {
        let mut out = a.name.clone();
        if let Some(idx) = &a.index {
            out.push(b'[');
            out.extend_from_slice(&self.expand_string(idx)?);
            out.push(b']');
        }
        if a.append {
            out.push(b'+');
        }
        out.push(b'=');
        match &a.value {
            AssignValue::Scalar(w) => {
                let v = self.expand_assignment(w)?;
                out.extend_from_slice(&v);
            }
            AssignValue::Array(items) => {
                let associative = args
                    .iter()
                    .take_while(|arg| arg.as_slice() != b"--")
                    .any(|arg| arg.starts_with(b"-") && arg.contains(&b'A'));
                let items = self.expand_array_items(items, associative)?;
                out.push(b'(');
                for (i, (k, v, app)) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(b' ');
                    }
                    if let Some(k) = k {
                        out.push(b'[');
                        out.extend_from_slice(&single_quote(k));
                        out.push(b']');
                        if *app {
                            out.push(b'+');
                        }
                        out.push(b'=');
                    }
                    out.extend_from_slice(&single_quote(v));
                }
                out.push(b')');
                self.specials.compound_args.push(out.clone());
            }
        }
        Ok(out)
    }

    /// `test -v`: whether `name`, `name[sub]` (an element) or `name[@]`
    /// (any element) is set. An index that is not a number is read as a
    /// variable holding one.
    pub fn var_is_set(&self, arg: &[u8]) -> bool {
        let Some((base, sub)) = split_subscript(arg) else {
            if arg.iter().all(u8::is_ascii_digit) && !arg.is_empty() {
                return self.param_value(arg).is_some();
            }
            return self.var_scalar(arg).is_some();
        };
        if sub == b"@" || sub == b"*" {
            return self.var_values(base).is_some_and(|v| !v.is_empty());
        }
        if self.is_assoc(base) {
            return self.var_key(base, sub).is_some();
        }
        let sub = sub.trim_ascii();
        let i = std::str::from_utf8(sub)
            .ok()
            .and_then(|s| s.parse().ok())
            .or_else(|| {
                let v = self.var_scalar(sub)?;
                std::str::from_utf8(&v).ok()?.trim().parse().ok()
            })
            .unwrap_or(0);
        self.var_index(base, i).is_some()
    }

    /// Unsets `name`, `name[sub]` or `name[@]` (`unset` without `-f`).
    pub fn unset_var(&mut self, arg: &[u8]) -> Result<(), Flow> {
        let indirect = self.expand_nameref_target(arg)?;
        let element = indirect
            .as_ref()
            .map(|(n, s)| (n.as_slice(), s.as_slice()))
            .or_else(|| split_subscript(arg));
        let resolved = self
            .vars
            .resolve(element.map_or(arg, |(base, _)| base))
            .to_vec();
        if matches!(
            resolved.as_slice(),
            b"BASH_SOURCE" | b"BASH_LINENO" | b"BASH_ARGC" | b"BASH_ARGV"
        ) {
            self.error(format!("unset: {}: cannot unset", lossy(&resolved)));
            return Err(Flow::Error(1));
        }
        if let Some((base, raw)) = element {
            if self.vars.var(&resolved).is_none() {
                return Ok(());
            }
            if self.vars.var(&resolved).is_some_and(|v| v.readonly) {
                self.error(format!(
                    "unset: {}: cannot unset: readonly variable",
                    lossy(&resolved)
                ));
                return Err(Flow::Error(1));
            }
            // @ and * are regular keys in an associative array.
            if !self.is_assoc(base) && matches!(raw, b"@" | b"*") {
                // The elements go; the (now empty) array stays.
                let empty = match self.vars.value(base) {
                    Some(Value::Indexed(_)) => Value::Indexed(BTreeMap::new()),
                    _ => {
                        return self
                            .vars
                            .unset(base)
                            .map_err(|_| self.readonly_error(&resolved));
                    }
                };
                return self
                    .vars
                    .set_value(base, empty)
                    .map_err(|_| self.readonly_error(&resolved));
            }
            let text;
            let sub = if indirect.is_some() || self.shopt.assoc_expand_once {
                raw
            } else {
                text = self.expand_element_subscript(base, raw)?;
                &text
            };
            let invalid = |sh: &Shell| {
                sh.error(format!("unset: [{}]: bad array subscript", lossy(raw)));
                Flow::Error(1)
            };
            if self.is_assoc(base) {
                if sub.is_empty() {
                    return Err(invalid(self));
                }
                return self
                    .vars
                    .unset_key(base, sub)
                    .map_err(|e| self.var_error(&resolved, e, sub));
            }
            let i = self.arith_subscript(sub)?;
            if i != 0 && matches!(self.vars.value(&resolved), Some(Value::Str(_))) {
                if indirect.is_some() {
                    return Ok(());
                }
                self.error(format!(
                    "unset: {}: not an array variable",
                    lossy(&resolved)
                ));
                return Err(Flow::Error(1));
            }
            return self.vars.unset_index(base, i).map_err(|_| invalid(self));
        }
        if self.unset_binding(&resolved).is_err() {
            self.error(format!(
                "unset: {}: cannot unset: readonly variable",
                lossy(&resolved)
            ));
            return Err(Flow::Error(1));
        }
        if resolved == b"POSIXLY_CORRECT" {
            crate::builtins::set_posix(self, false);
        } else if resolved == b"IGNOREEOF" {
            self.opts.ignoreeof = false;
        } else if resolved == b"BASH_XTRACEFD" {
            self.set_xtrace_fd(None);
        }
        if resolved == b"PATH" {
            self.resolver.clear();
        }
        Ok(())
    }
}

/// The machine name, as bash's `HOSTTYPE`.
fn machine() -> String {
    oscall::process::linux::system_name()
        .ok()
        .map(|n| String::from_utf8_lossy(n.machine()).into_owned())
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| std::env::consts::ARCH.to_string())
}

/// `'text'`, with `'\''` for quotes.
pub fn single_quote(v: &[u8]) -> Vec<u8> {
    let mut q = vec![b'\''];
    for &c in v {
        if c == b'\'' {
            q.extend_from_slice(b"'\\''");
        } else {
            q.push(c);
        }
    }
    q.push(b'\'');
    q
}

/// Whether bash would show `v` in `$'...'` form: it has control
/// characters.
pub(crate) fn needs_ansi_c(v: &[u8]) -> bool {
    v.iter().any(|&c| c < 0x20 || c == 0x7f) || (!v.is_ascii() && std::str::from_utf8(v).is_err())
}

/// The bytes of `v` that are not part of a valid UTF-8 character.
fn invalid_utf8(v: &[u8]) -> Vec<bool> {
    let mut bad = vec![false; v.len()];
    let mut i = 0;
    while i < v.len() {
        match std::str::from_utf8(&v[i..]) {
            Ok(_) => break,
            Err(e) => {
                let at = i + e.valid_up_to();
                let n = e.error_len().unwrap_or(v.len() - at);
                for b in &mut bad[at..at + n] {
                    *b = true;
                }
                i = at + n;
            }
        }
    }
    bad
}

/// Decodes the backslash escapes of `$'...'` (and `${v@E}`) as bash's
/// `ansicstr`: `\n`..., octal, `\xHH`, `\uHHHH`/`\UHHHHHHHH` (UTF-8,
/// even for values that are not characters), `\cX`. The result stops at
/// the first NUL byte, as bash's C strings do.
pub fn ansi_c_decode(s: &[u8]) -> Vec<u8> {
    decode_escapes(s, false, crate::encoding::Encoding::Utf8)
}

/// Inside a dollar-single-quoted literal, Bash additionally accepts
/// braced hexadecimal escapes. `${v@E}` only accepts `\xHH`.
pub(crate) fn decode_escapes(
    s: &[u8],
    literal: bool,
    encoding: crate::encoding::Encoding,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    let digits = |i: &mut usize, max: usize, radix: u32| -> Option<u32> {
        let mut v = 0u32;
        let mut n = 0;
        while n < max
            && *i < s.len()
            && let Some(d) = (s[*i] as char).to_digit(radix)
        {
            v = v.wrapping_mul(radix).wrapping_add(d);
            *i += 1;
            n += 1;
        }
        (n > 0).then_some(v)
    };
    while i < s.len() {
        if encoding.big5_pair(&s[i..]) {
            out.extend_from_slice(&s[i..i + 2]);
            i += 2;
            continue;
        }
        let c = s[i];
        i += 1;
        if c != b'\\' || i >= s.len() {
            out.push(c);
            continue;
        }
        let e = s[i];
        i += 1;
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
            b'x' if literal && s.get(i) == Some(&b'{') => {
                i += 1;
                let value = digits(&mut i, usize::MAX, 16).unwrap_or(0);
                if s.get(i) == Some(&b'}') {
                    i += 1;
                }
                out.push(value as u8);
            }
            b'x' => match digits(&mut i, 2, 16) {
                Some(v) => out.push(v as u8),
                None => out.extend_from_slice(b"\\x"),
            },
            b'u' | b'U' => {
                let max = if e == b'u' { 4 } else { 8 };
                match digits(&mut i, max, 16) {
                    Some(v) => encoding.push_escape(v, &mut out),
                    None => {
                        out.push(b'\\');
                        out.push(e);
                    }
                }
            }
            b'c' if i < s.len() => {
                let mut x = s[i];
                i += 1;
                if x == b'\\' && s.get(i) == Some(&b'\\') {
                    i += 1;
                }
                if x == b'?' {
                    x = 0x7f;
                } else {
                    x = x.to_ascii_uppercase() & 0x1f;
                }
                out.push(x);
            }
            _ => {
                out.push(b'\\');
                out.push(e);
            }
        }
    }
    if let Some(nul) = out.iter().position(|&b| b == 0) {
        out.truncate(nul);
    }
    out
}

/// `v` in UTF-8, the original (up to 6 bytes) encoding: values that are
/// not characters (surrogates, past U+10FFFF) too, as bash.
pub(crate) fn utf8_encode(v: u32, out: &mut Vec<u8>) {
    if v > 0x7fff_ffff {
        return;
    }
    if v < 0x80 {
        out.push(v as u8);
        return;
    }
    let (len, first) = match v {
        0..0x800 => (2, 0xc0),
        0x800..0x10000 => (3, 0xe0),
        0x10000..0x20_0000 => (4, 0xf0),
        0x20_0000..0x400_0000 => (5, 0xf8),
        _ => (6, 0xfc),
    };
    let mut bytes = [0u8; 6];
    let mut x = v;
    for k in (1..len).rev() {
        bytes[k] = 0x80 | (x & 0x3f) as u8;
        x >>= 6;
    }
    bytes[0] = first | x as u8;
    out.extend_from_slice(&bytes[..len]);
}

/// `$'...'` quoting, as bash's `ansic_quote`.
pub fn ansi_c_quote(v: &[u8]) -> Vec<u8> {
    let mut q = b"$'".to_vec();
    let bad = invalid_utf8(v);
    for (&c, &bad) in v.iter().zip(&bad) {
        match c {
            c if bad => q.extend_from_slice(format!("\\{c:03o}").as_bytes()),
            7 => q.extend_from_slice(b"\\a"),
            8 => q.extend_from_slice(b"\\b"),
            9 => q.extend_from_slice(b"\\t"),
            10 => q.extend_from_slice(b"\\n"),
            11 => q.extend_from_slice(b"\\v"),
            12 => q.extend_from_slice(b"\\f"),
            13 => q.extend_from_slice(b"\\r"),
            27 => q.extend_from_slice(b"\\E"),
            b'\\' => q.extend_from_slice(b"\\\\"),
            b'\'' => q.extend_from_slice(b"\\'"),
            c if c < 0x20 || c == 0x7f => q.extend_from_slice(format!("\\{c:03o}").as_bytes()),
            c => q.push(c),
        }
    }
    q.push(b'\'');
    q
}

/// A value as `${v@Q}` shows it.
pub fn quote_q(v: &[u8]) -> Vec<u8> {
    if needs_ansi_c(v) {
        ansi_c_quote(v)
    } else {
        single_quote(v)
    }
}

/// A value as `declare -p` shows it: `"..."`, or `$'...'`.
pub fn quote_dq(v: &[u8]) -> Vec<u8> {
    if needs_ansi_c(v) {
        return ansi_c_quote(v);
    }
    let mut q = vec![b'"'];
    for &c in v {
        if matches!(c, b'"' | b'\\' | b'$' | b'`') {
            q.push(b'\\');
        }
        q.push(c);
    }
    q.push(b'"');
    q
}

/// An associative array key as `declare -p` shows it.
pub fn quote_key(k: &[u8]) -> Vec<u8> {
    if !k.is_empty()
        && k != b"@"
        && !matches!(k[0], b'#' | b'~')
        && !k.windows(2).any(|pair| matches!(pair, b":~" | b"=~"))
        && !needs_ansi_c(k)
        && k.iter()
            .all(|&c| c >= 0x80 || c.is_ascii_alphanumeric() || b"_-.,:+@%/=#~".contains(&c))
    {
        k.to_vec()
    } else {
        quote_dq(k)
    }
}

/// The `([k]="v" ...)` text of an array, as `declare -p` shows it.
pub fn array_literal(v: &Value) -> Vec<u8> {
    let mut out = b"(".to_vec();
    match v {
        Value::Indexed(m) => {
            for (i, (k, val)) in m.iter().enumerate() {
                if i > 0 {
                    out.push(b' ');
                }
                out.extend_from_slice(format!("[{k}]=").as_bytes());
                out.extend_from_slice(&quote_dq(val));
            }
        }
        Value::Assoc(a) => {
            for (k, val) in a.iter() {
                out.push(b'[');
                out.extend_from_slice(&quote_key(k));
                out.extend_from_slice(b"]=");
                out.extend_from_slice(&quote_dq(val));
                out.push(b' ');
            }
        }
        Value::Str(s) => {
            out.extend_from_slice(b"[0]=");
            out.extend_from_slice(&quote_dq(s));
        }
    }
    out.push(b')');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bash_random_sequence() {
        // RANDOM=42; echo $RANDOM $RANDOM $RANDOM (bash 5.1+)
        let mut seed = 42;
        let mut got = Vec::new();
        for _ in 0..3 {
            seed = intrand32(seed);
            got.push(((seed >> 16) ^ (seed & 65535)) & 0x7fff);
        }
        assert_eq!(got, [17772, 26794, 1435]);
    }

    #[test]
    fn quoting() {
        assert_eq!(quote_q(b"it's"), b"'it'\\''s'");
        assert_eq!(quote_q(b"a\nb"), b"$'a\\nb'");
        assert_eq!(quote_dq(b"a\"$`\\"), b"\"a\\\"\\$\\`\\\\\"");
        assert_eq!(quote_key(b"x y"), b"\"x y\"");
        assert_eq!(quote_key(b"@"), b"\"@\"");
        assert_eq!(quote_key(b"a@b"), b"a@b");
        assert_eq!(quote_key(b"~home"), b"\"~home\"");
        assert_eq!(quote_key(b"a=~"), b"\"a=~\"");
        assert_eq!(quote_key(b"a=b"), b"a=b");
        assert_eq!(quote_key(b"!"), b"\"!\"");
    }
}
