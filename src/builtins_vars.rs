//! Builtins about variables: `declare`/`typeset`, `local`, `export`,
//! `readonly`, `unset`, `let`, `mapfile`/`readarray`.

use crate::params::{array_literal, quote_dq, single_quote};
use crate::parser::is_name;
use crate::shell::{Exec, Flow, Shell, lossy};
use crate::sys;
use crate::vars::{Assoc, Value, Var, split_subscript};

fn out(s: &[u8]) -> i32 {
    match sys::write_all(1, s) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

/// Which builtin `declare_impl` runs as.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Declare,
    Local,
    Export,
    Readonly,
}

impl Mode {
    fn name(self, argv0: &[u8]) -> String {
        match self {
            Mode::Declare => lossy(argv0).into_owned(),
            Mode::Local => "local".into(),
            Mode::Export => "export".into(),
            Mode::Readonly => "readonly".into(),
        }
    }
}

/// Attribute changes asked for with `-x`/`+x`...
#[derive(Default, Clone, Copy)]
struct Attrs {
    indexed: bool,
    assoc: bool,
    integer: Option<bool>,
    lower: Option<bool>,
    upper: Option<bool>,
    cap: Option<bool>,
    nameref: Option<bool>,
    readonly: Option<bool>,
    exported: Option<bool>,
    trace: Option<bool>,
    /// `-I`: a new local starts with what it hides (`localvar_inherit`).
    inherit: bool,
}

impl Attrs {
    /// Whether `v` has every attribute asked for (`declare -p -x`).
    fn filter(&self, v: &Var) -> bool {
        (!self.indexed || v.is_indexed())
            && (!self.assoc || v.is_assoc())
            && (self.integer != Some(true) || v.integer)
            && (self.lower != Some(true) || v.lower)
            && (self.upper != Some(true) || v.upper)
            && (self.cap != Some(true) || v.cap)
            && (self.nameref != Some(true) || v.nameref)
            && (self.readonly != Some(true) || v.readonly)
            && (self.exported != Some(true) || v.exported)
            && (self.trace != Some(true) || v.trace)
    }

    fn any(&self) -> bool {
        self.indexed
            || self.assoc
            || self.integer.is_some()
            || self.lower.is_some()
            || self.upper.is_some()
            || self.cap.is_some()
            || self.nameref.is_some()
            || self.readonly.is_some()
            || self.exported.is_some()
            || self.trace.is_some()
    }
}

/// `declare` / `typeset`.
pub fn declare(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    declare_impl(sh, a, Mode::Declare)
}

/// `local`.
pub fn local(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    if sh.func_depth == 0 {
        sh.error("local: can only be used in a function");
        return Ok(1);
    }
    declare_impl(sh, a, Mode::Local)
}

/// `export`.
pub fn export(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    declare_impl(sh, a, Mode::Export)
}

/// `readonly`.
pub fn readonly(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    declare_impl(sh, a, Mode::Readonly)
}

/// The `declare -p` line of a variable (without the newline).
pub fn declare_line(sh: &Shell, name: &[u8], var: &Var) -> Vec<u8> {
    let mut flags = var.flags();
    let value = if var.dynamic {
        sh.with_value(name, |v| v.cloned())
    } else {
        var.value.clone()
    };
    if var.dynamic {
        let arr = matches!(value, Some(Value::Indexed(_)))
            || matches!(
                name,
                b"FUNCNAME" | b"BASH_SOURCE" | b"BASH_LINENO" | b"PIPESTATUS" | b"DIRSTACK"
            );
        if arr && !flags.contains('a') {
            flags.insert(0, 'a');
        }
    }
    if flags.is_empty() {
        flags.push('-');
    }
    let mut line = format!("declare -{flags} ").into_bytes();
    line.extend_from_slice(name);
    match &value {
        None => {}
        Some(v) if var.empty_decl && v.is_empty() => {}
        Some(Value::Str(s)) => {
            line.push(b'=');
            line.extend_from_slice(&quote_dq(s));
        }
        Some(v) => {
            line.push(b'=');
            line.extend_from_slice(&array_literal(v));
        }
    }
    line
}

/// In POSIX mode, `export` and `readonly` show their variables as
/// `export -a name=...` rather than `declare -ax name=...`.
fn posix_line(sh: &Shell, mode: Mode, line: Vec<u8>) -> Vec<u8> {
    let (word, letter) = match mode {
        Mode::Export => ("export", b'x'),
        Mode::Readonly => ("readonly", b'r'),
        _ => return line,
    };
    if !sh.opts.posix || !line.starts_with(b"declare -") {
        return line;
    }
    let end = line[9..]
        .iter()
        .position(|&b| b == b' ')
        .map_or(line.len(), |i| i + 9);
    let flags: Vec<u8> = line[9..end]
        .iter()
        .copied()
        .filter(|&c| c != letter && c != b'-')
        .collect();
    let mut out = word.as_bytes().to_vec();
    if !flags.is_empty() {
        out.extend_from_slice(b" -");
        out.extend_from_slice(&flags);
    }
    out.extend_from_slice(&line[end..]);
    out
}

/// A value as `set` shows it: bare when safe, else quoted.
fn set_quote(v: &[u8], posix: bool) -> Vec<u8> {
    // An empty value shows as `name=`; in POSIX mode control characters
    // stay raw, in single quotes.
    if v.is_empty() {
        return Vec::new();
    }
    if !posix && crate::params::needs_ansi_c(v) {
        return crate::params::ansi_c_quote(v);
    }
    // bash's `sh_contains_shell_metas`: `~` matters at the start or
    // after `=` or `:`, `#` at the start.
    let meta = v.iter().enumerate().any(|(i, &c)| match c {
        b'~' => i == 0 || matches!(v[i - 1], b'=' | b':'),
        b'#' => i == 0,
        _ => b" \t\n'\"\\|&;()<>!{}*[?]^$`".contains(&c),
    });
    if !meta {
        v.to_vec()
    } else if v == b"'" {
        // bash's sh_single_quote of a lone quote.
        b"\\'".to_vec()
    } else {
        single_quote(v)
    }
}

/// The `name=value` line `set` and `declare` (no arguments) print, if the
/// variable has a value.
pub fn set_line(sh: &Shell, name: &[u8], var: &Var) -> Option<Vec<u8>> {
    let value = if var.dynamic {
        sh.with_value(name, |v| v.cloned())
    } else {
        var.value.clone()
    }?;
    let mut line = name.to_vec();
    line.push(b'=');
    match &value {
        Value::Str(s) => line.extend_from_slice(&set_quote(s, sh.opts.posix)),
        v => line.extend_from_slice(&array_literal(v)),
    }
    Some(line)
}

/// How a listing (`set`, `declare -p`) shows a variable.
enum Listed {
    Value,
    /// A computed array, as empty.
    EmptyArray,
    /// A computed variable, without a value (`declare -p`) or not at all
    /// (`set`).
    NoValue,
}

/// bash lists its computed variables without computing them.
fn listed_as(sh: &Shell, name: &[u8], v: &Var) -> Listed {
    if !(v.dynamic || name == b"COMP_WORDBREAKS") {
        return Listed::Value;
    }
    match name {
        b"SHELLOPTS" | b"BASHOPTS" | b"PIPESTATUS" => Listed::Value,
        // Real arrays in bash, empty in `-c`.
        b"BASH_SOURCE" | b"BASH_LINENO" if sh.with_value(name, |v| v.is_some()) => Listed::Value,
        // Shown once read (or set by `extdebug`).
        b"BASH_ARGC" | b"BASH_ARGV"
            if v.value.is_some() || sh.specials.argv_frozen.borrow().is_some() =>
        {
            Listed::Value
        }
        b"DIRSTACK" | b"GROUPS" | b"BASH_SOURCE" | b"BASH_LINENO" | b"BASH_ARGC" | b"BASH_ARGV" => {
            Listed::EmptyArray
        }
        _ => Listed::NoValue,
    }
}

/// A variable's line in the listing of `set` (and `declare` without
/// arguments), if it has one.
fn set_listing_line(sh: &Shell, name: &[u8], v: &Var) -> Option<Vec<u8>> {
    match listed_as(sh, name, v) {
        Listed::Value => set_line(sh, name, v),
        Listed::EmptyArray => Some([name, b"=()"].concat()),
        Listed::NoValue => None,
    }
}

/// Every variable, sorted by name.
fn sorted_vars(sh: &Shell) -> Vec<(Vec<u8>, Var)> {
    let mut list: Vec<_> = sh
        .vars
        .iter()
        // Environment entries whose names are not identifiers are passed
        // on, never shown.
        .filter(|(k, _)| is_name(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    list.sort_by(|a, b| a.0.cmp(&b.0));
    list
}

/// `set` with no arguments: every variable.
pub fn print_set(sh: &Shell) -> i32 {
    let mut buf = Vec::new();
    for (k, v) in sorted_vars(sh) {
        if let Some(l) = set_listing_line(sh, &k, &v) {
            buf.extend_from_slice(&l);
            buf.push(b'\n');
        }
    }
    all_functions(sh, &mut buf);
    out(&buf)
}

/// Every function's definition, as `set` and `declare` with no
/// arguments end with them (not in POSIX mode).
fn all_functions(sh: &Shell, buf: &mut Vec<u8>) {
    if sh.opts.posix {
        return;
    }
    for f in func_names(sh) {
        if let Some(body) = sh.funcs.get(&f) {
            buf.extend_from_slice(crate::print::function(&f, body).as_bytes());
        }
    }
}

/// Function names, sorted.
fn func_names(sh: &Shell) -> Vec<Vec<u8>> {
    let mut names: Vec<_> = sh.funcs.keys().cloned().collect();
    names.sort();
    names
}

/// Splits the text of `name=(...)` into its elements: quote removal,
/// no expansion. Each element: key, value, `[k]+=`.
fn parse_compound(text: &[u8]) -> Vec<crate::params::ArrayElem> {
    let inner = &text[1..text.len().saturating_sub(1).max(1)];
    let mut items = Vec::new();
    let mut i = 0;
    while i < inner.len() {
        while i < inner.len() && inner[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= inner.len() {
            break;
        }
        // One word, with its quotes removed, remembering where an
        // unquoted `]=` is.
        let mut word = Vec::new();
        let mut key_end: Option<(usize, bool)> = None;
        let starts_bracket = inner[i] == b'[';
        let mut depth = 0;
        while i < inner.len() && !inner[i].is_ascii_whitespace() {
            match inner[i] {
                b'\'' => {
                    i += 1;
                    while i < inner.len() && inner[i] != b'\'' {
                        word.push(inner[i]);
                        i += 1;
                    }
                    i += 1;
                }
                b'"' => {
                    i += 1;
                    while i < inner.len() && inner[i] != b'"' {
                        if inner[i] == b'\\'
                            && i + 1 < inner.len()
                            && matches!(inner[i + 1], b'"' | b'\\' | b'$' | b'`')
                        {
                            i += 1;
                        }
                        word.push(inner[i]);
                        i += 1;
                    }
                    i += 1;
                }
                b'\\' if i + 1 < inner.len() => {
                    word.push(inner[i + 1]);
                    i += 2;
                }
                c => {
                    if starts_bracket && key_end.is_none() {
                        if c == b'[' {
                            depth += 1;
                        } else if c == b']' {
                            depth -= 1;
                            if depth == 0 {
                                if inner.get(i + 1) == Some(&b'=') {
                                    key_end = Some((word.len(), false));
                                } else if inner[i + 1..].starts_with(b"+=") {
                                    key_end = Some((word.len(), true));
                                }
                            }
                        }
                    }
                    word.push(c);
                    i += 1;
                }
            }
        }
        match key_end {
            Some((end, append)) => {
                let key = word[1..end].to_vec();
                let skip = end + if append { 3 } else { 2 };
                items.push((Some(key), word[skip.min(word.len())..].to_vec(), append));
            }
            None => items.push((None, word, false)),
        }
    }
    items
}

fn declare_impl(sh: &mut Shell, a: &[Vec<u8>], mode: Mode) -> Exec {
    let bname = mode.name(&a[0]);
    let mut attrs = Attrs::default();
    match mode {
        Mode::Export => attrs.exported = Some(true),
        Mode::Readonly => attrs.readonly = Some(true),
        _ => {}
    }
    let mut print = false;
    let mut funcs = false;
    let mut func_names_only = false;
    let mut global = false;
    let mut saved_dash = false;
    let mut i = 1;
    while let Some(arg) = a.get(i) {
        if arg == b"--" {
            i += 1;
            break;
        }
        if mode == Mode::Local && arg == b"-" {
            // `local -`: the options are set back when the function
            // returns.
            saved_dash = true;
            let saved = crate::builtins::save_options(sh);
            if let Some(f) = sh.specials.frames.iter_mut().rev().find(|f| !f.sourced) {
                f.saved_options.get_or_insert(saved);
            }
            i += 1;
            continue;
        }
        if arg.len() < 2 || !(arg[0] == b'-' || arg[0] == b'+') {
            break;
        }
        let on = arg[0] == b'-';
        for &c in &arg[1..] {
            match (mode, c) {
                (_, b'p') => print = true,
                (Mode::Export, b'n') => attrs.exported = Some(!on),
                // `+f` does not select functions.
                (_, b'f') => funcs |= on,
                (Mode::Declare | Mode::Local, b'F') => {
                    funcs = true;
                    func_names_only = true;
                }
                (Mode::Declare, b'g') => global = true,
                (_, b'a') => attrs.indexed = true,
                (_, b'A') => attrs.assoc = true,
                (Mode::Declare | Mode::Local, b'i') => attrs.integer = Some(on),
                (Mode::Declare | Mode::Local, b'l') => attrs.lower = Some(on),
                (Mode::Declare | Mode::Local, b'u') => attrs.upper = Some(on),
                (Mode::Declare | Mode::Local, b'c') => attrs.cap = Some(on),
                (Mode::Declare | Mode::Local, b'n') => attrs.nameref = Some(on),
                (Mode::Declare | Mode::Local, b'r') => attrs.readonly = Some(on),
                (Mode::Declare | Mode::Local, b'x') => attrs.exported = Some(on),
                (Mode::Declare | Mode::Local, b't') => attrs.trace = Some(on),
                (Mode::Declare | Mode::Local, b'I') => attrs.inherit = on,
                _ => {
                    let opt = format!("{}{}", arg[0] as char, c as char);
                    crate::builtins::invalid_option(sh, &bname, &opt);
                    return Ok(2);
                }
            }
        }
        i += 1;
    }
    // -l, -u and -c exclude each other: one turns the others off; two
    // or more together are all ignored (as bash).
    let cases = [&mut attrs.lower, &mut attrs.upper, &mut attrs.cap];
    match cases.iter().filter(|c| ***c == Some(true)).count() {
        0 => {}
        1 => {
            for c in cases {
                if c.is_none() {
                    *c = Some(false);
                }
            }
        }
        _ => {
            for c in cases {
                if *c == Some(true) {
                    *c = None;
                }
            }
        }
    }
    let args = &a[i..];
    let compound = std::mem::take(&mut sh.specials.compound_args);

    if funcs {
        return Ok(funcs_impl(
            sh,
            args,
            func_names_only,
            print,
            &attrs,
            mode,
            &bname,
        ));
    }

    if args.is_empty() {
        let mut buf = Vec::new();
        let listing = print || attrs.any();
        if mode == Mode::Local && saved_dash {
            return Ok(0);
        }
        if mode == Mode::Local {
            // The current function's locals, as `declare -p` shows them
            // (and `local -`), whatever the attributes asked for.
            if sh
                .specials
                .frames
                .iter()
                .rev()
                .find(|f| !f.sourced)
                .is_some_and(|f| f.saved_options.is_some())
            {
                buf.extend_from_slice(b"local -\n");
            }
            let mut names = sh.vars.locals();
            names.sort();
            for k in names {
                if let Some(v) = sh.vars.var(&k).cloned() {
                    buf.extend_from_slice(&declare_line(sh, &k, &v));
                    buf.push(b'\n');
                }
            }
            return Ok(out(&buf));
        }
        for (k, v) in sorted_vars(sh) {
            if listing {
                // The computed arrays are arrays for `declare -a`.
                let arrayish = v.dynamic
                    && matches!(
                        &k[..],
                        b"BASH_ARGC"
                            | b"BASH_ARGV"
                            | b"BASH_LINENO"
                            | b"BASH_SOURCE"
                            | b"DIRSTACK"
                            | b"FUNCNAME"
                            | b"GROUPS"
                            | b"PIPESTATUS"
                    );
                let shown = Var {
                    value: Some(Value::Indexed(Default::default())),
                    ..v.clone()
                };
                if !attrs.filter(if arrayish { &shown } else { &v }) {
                    continue;
                }
                match listed_as(sh, &k, &v) {
                    Listed::Value => {}
                    Listed::EmptyArray => {
                        buf.extend_from_slice(format!("declare -a {}=()\n", lossy(&k)).as_bytes());
                        continue;
                    }
                    Listed::NoValue => {
                        let plain = Var {
                            dynamic: false,
                            // `declare -a FUNCNAME`.
                            value: (k == b"FUNCNAME").then(|| Value::Indexed(Default::default())),
                            empty_decl: true,
                            ..v.clone()
                        };
                        buf.extend_from_slice(&posix_line(sh, mode, declare_line(sh, &k, &plain)));
                        buf.push(b'\n');
                        continue;
                    }
                }
                buf.extend_from_slice(&posix_line(sh, mode, declare_line(sh, &k, &v)));
                buf.push(b'\n');
            } else if let Some(l) = set_listing_line(sh, &k, &v) {
                buf.extend_from_slice(&l);
                buf.push(b'\n');
            }
        }
        if !listing {
            all_functions(sh, &mut buf);
        }
        return Ok(out(&buf));
    }

    // `export -p name` and `readonly -p name` export and set readonly.
    if print && matches!(mode, Mode::Declare | Mode::Local) {
        let mut status = 0;
        let buf = Vec::new();
        for name in args {
            match sh.vars.var(name) {
                Some(v) => {
                    // Written at once: errors come in order.
                    let v = v.clone();
                    let mut line = posix_line(sh, mode, declare_line(sh, name, &v));
                    line.push(b'\n');
                    out(&line);
                }
                None => {
                    sh.error(format!("{bname}: {}: not found", lossy(name)));
                    status = 1;
                }
            }
        }
        out(&buf);
        return Ok(status);
    }

    let mut status = 0;
    for arg in args {
        match declare_one(sh, arg, &attrs, mode, global, &compound, &bname) {
            Ok(()) => {}
            Err(Flow::Error(n)) => status = n,
            Err(f) => return Err(f),
        }
    }
    Ok(status)
}

/// `declare -f`/`-F`, `export -f`, `readonly -f`: sets the attributes
/// asked for on the functions named, or prints them.
fn funcs_impl(
    sh: &mut Shell,
    args: &[Vec<u8>],
    names_only: bool,
    print: bool,
    attrs: &Attrs,
    mode: Mode,
    bname: &str,
) -> i32 {
    let setting = attrs.exported.is_some() || attrs.readonly.is_some() || attrs.trace.is_some();
    if setting && !print && !args.is_empty() {
        let mut status = 0;
        for name in args {
            if !sh.funcs.contains_key(name) {
                if mode != Mode::Declare && mode != Mode::Local {
                    sh.error(format!("{bname}: {}: not a function", lossy(name)));
                }
                status = 1;
                continue;
            }
            let fa = sh.specials.func_attrs.entry(name.clone()).or_default();
            if let Some(on) = attrs.exported {
                fa.exported = on;
            }
            if attrs.readonly == Some(true) {
                fa.readonly = true;
            }
            if let Some(on) = attrs.trace {
                fa.trace = on;
            }
        }
        return status;
    }
    print_funcs(sh, args, names_only, attrs)
}

fn print_funcs(sh: &Shell, args: &[Vec<u8>], names_only: bool, attrs: &Attrs) -> i32 {
    let mut buf = Vec::new();
    let mut status = 0;
    let list: Vec<Vec<u8>> = if args.is_empty() {
        func_names(sh)
    } else {
        args.to_vec()
    };
    for name in list {
        let Some(body) = sh.funcs.get(&name) else {
            status = 1;
            continue;
        };
        let fa = sh
            .specials
            .func_attrs
            .get(&name)
            .copied()
            .unwrap_or_default();
        if args.is_empty()
            && (attrs.exported == Some(true) && !fa.exported
                || attrs.readonly == Some(true) && !fa.readonly
                || attrs.trace == Some(true) && !fa.trace)
        {
            continue;
        }
        if !names_only {
            buf.extend_from_slice(crate::print::function_in(&name, body, sh.opts.posix).as_bytes());
            // A listing says which have attributes.
            if args.is_empty() && !fa.is_empty() {
                buf.extend_from_slice(format!("declare -{} ", fa.flags()).as_bytes());
                buf.extend_from_slice(&name);
                buf.push(b'\n');
            }
            continue;
        }
        if args.is_empty() {
            buf.extend_from_slice(format!("declare -{} ", fa.flags()).as_bytes());
        }
        buf.extend_from_slice(&name);
        // extdebug: where it was defined.
        if !args.is_empty()
            && sh.shopt.extdebug
            && let Some((line, file)) = sh.function_definition(&name)
        {
            buf.extend_from_slice(format!(" {line} ").as_bytes());
            buf.extend_from_slice(&file);
        }
        buf.push(b'\n');
    }
    out(&buf);
    status
}

/// One argument of `declare`: `name`, `name=value`, `name[sub]=value`,
/// `name+=value`, `name=(...)`.
fn declare_one(
    sh: &mut Shell,
    arg: &[u8],
    attrs: &Attrs,
    mode: Mode,
    global: bool,
    compound: &[Vec<u8>],
    bname: &str,
) -> Result<(), Flow> {
    let (lhs, value) = match arg.iter().position(|&b| b == b'=') {
        Some(i) => (&arg[..i], Some(&arg[i + 1..])),
        None => (arg, None),
    };
    let (lhs, append) = match lhs.strip_suffix(b"+") {
        Some(l) if value.is_some() => (l, true),
        _ => (lhs, false),
    };
    let (name, sub) = match split_subscript(lhs) {
        Some((n, s)) => (n, Some(s)),
        None => (lhs, None),
    };
    // export and readonly take no subscripts.
    if !is_name(name) || (sub.is_some() && matches!(mode, Mode::Export | Mode::Readonly)) {
        let shown = if sub.is_some() && value.is_some() {
            lhs
        } else {
            arg
        };
        sh.error(format!(
            "{bname}: `{}': not a valid identifier",
            lossy(shown)
        ));
        return Err(Flow::Error(1));
    }
    if global && sh.func_depth > 0 && sh.vars.is_shadowed(name) && !sh.vars.global_swapped {
        // `declare -g` under a local of the same name: the global is
        // swapped in for the time of the declaration.
        sh.vars.swap_global(name);
        sh.vars.global_swapped = true;
        let r = declare_one(sh, arg, attrs, mode, global, compound, bname);
        sh.vars.global_swapped = false;
        sh.vars.swap_global(name);
        return r;
    }
    // `declare a=(...)`: bash makes the variable with an internal
    // `declare` (with -a, -A, -i, -l, -u, -c) before the builtin runs,
    // then assigns. When that fails, the error is named after the
    // command that ran last if it is still running (a function whose
    // body this is), and the command line is abandoned, except for a
    // declaration in a function, which goes on without the value.
    if sub.is_none() && value.is_some() && compound.iter().any(|c| c == arg) {
        let base = sh.vars.resolve(name).to_vec();
        let in_func = sh.func_depth > 0;
        let localvar = matches!(mode, Mode::Declare | Mode::Local);
        let new_local = localvar && in_func && !global && !sh.vars.is_local(name);
        let var = sh.vars.var(&base);
        // A new local may hide a read-only local of a calling function.
        let readonly = var.is_some_and(|v| v.readonly) && !(new_local && sh.vars.is_shadowed(name));
        let internal_error = if readonly
            && (new_local
                || attrs.indexed
                || attrs.assoc
                || attrs.integer.is_some()
                || attrs.lower.is_some()
                || attrs.upper.is_some()
                || attrs.cap.is_some())
        {
            Some("readonly variable")
        } else if new_local && !sh.shopt.localvar_inherit && !attrs.inherit {
            None
        } else if attrs.assoc && var.is_some_and(Var::is_indexed) {
            Some("cannot convert indexed to associative array")
        } else if attrs.indexed && var.is_some_and(Var::is_assoc) {
            Some("cannot convert associative to indexed array")
        } else {
            None
        };
        if let Some(msg) = internal_error {
            let prefix = sh
                .specials
                .expanded_under
                .as_ref()
                .map(|c| format!("{}: ", lossy(c)))
                .unwrap_or_default();
            sh.error(format!("{prefix}{}: {msg}", lossy(&base)));
            if localvar && in_func {
                return declare_one(sh, name, attrs, mode, global, &[], bname);
            }
            return Err(Flow::Discard(false));
        }
        if readonly {
            sh.error(format!("{}: readonly variable", lossy(&base)));
            return Err(Flow::Discard(false));
        }
    }
    // `export -n name` does not create it.
    if mode == Mode::Export && attrs.exported == Some(false) && value.is_none() {
        if let Some(v) = sh.vars.var_mut(sh.vars.resolve(name).to_vec().as_slice()) {
            v.exported = false;
        }
        return Ok(());
    }
    let in_func = sh.func_depth > 0;
    let make_local = match mode {
        Mode::Local => true,
        Mode::Declare => in_func && !global,
        _ => false,
    };
    if make_local && !sh.vars.is_local(name) {
        // A read-only local of a calling function may be hidden.
        if sh.vars.var(name).is_some_and(|v| v.readonly) && !sh.vars.is_shadowed(name) {
            sh.error(format!("{bname}: {}: readonly variable", lossy(name)));
            return Err(Flow::Error(1));
        }
        let inherit = sh.shopt.localvar_inherit || attrs.inherit;
        sh.vars.make_local_with(name, inherit);
    }

    // The variable the attributes apply to: a nameref's own variable
    // with -n, its target otherwise.
    let target = if attrs.nameref.is_some() {
        name.to_vec()
    } else {
        sh.vars.resolve(name).to_vec()
    };
    let target = split_subscript(&target).map_or(target.clone(), |(b, _)| b.to_vec());
    {
        let readonly = sh.vars.var(&target).is_some_and(|v| v.readonly);
        let decl = matches!(mode, Mode::Declare | Mode::Local);
        // Only -x, -r, -t and -n (which is checked on its own) may be
        // given to a read-only variable.
        let bad_attr = attrs.integer.is_some()
            || attrs.lower.is_some()
            || attrs.upper.is_some()
            || attrs.cap.is_some()
            || (decl && attrs.nameref == Some(true))
            || ((attrs.indexed || attrs.assoc) && (decl || value.is_some()));
        if readonly && (value.is_some() || attrs.readonly == Some(false) || bad_attr) {
            // export and readonly do not name themselves here, but with
            // -a or -A (bash runs `declare` for those).
            let prefix = match mode {
                Mode::Export | Mode::Readonly if !(attrs.indexed || attrs.assoc) => String::new(),
                _ => format!("{bname}: "),
            };
            sh.error(format!("{prefix}{}: readonly variable", lossy(&target)));
            return Err(Flow::Error(1));
        }
    }

    // Attributes that shape the value go first, so that `declare -i
    // x=1+1` stores 2. `export -a name` and `readonly -a name` (no value)
    // do not make arrays.
    let mut attrs = *attrs;
    if matches!(mode, Mode::Export | Mode::Readonly) && value.is_none() {
        attrs.indexed = false;
        attrs.assoc = false;
    }
    let attrs = &attrs;
    {
        let v = sh.vars.entry(&target);
        if v.value.is_none() && value.is_none() && (attrs.assoc || attrs.indexed) {
            v.empty_decl = true;
        }
        if attrs.assoc && !v.is_assoc() {
            if v.is_indexed() {
                sh.error(format!(
                    "{bname}: {}: cannot convert indexed to associative array",
                    lossy(&target)
                ));
                return Err(Flow::Error(1));
            }
            // A string becomes element "0" (in a smaller table: bash).
            v.value = Some(Value::Assoc(match v.value.take() {
                Some(Value::Str(s)) => {
                    let mut a = Assoc::converted();
                    a.insert(b"0".to_vec(), s);
                    a
                }
                _ => Assoc::default(),
            }));
        } else if attrs.indexed && !v.is_indexed() {
            if v.is_assoc() {
                sh.error(format!(
                    "{bname}: {}: cannot convert associative to indexed array",
                    lossy(&target)
                ));
                return Err(Flow::Error(1));
            }
            let mut m = std::collections::BTreeMap::new();
            if let Some(Value::Str(s)) = v.value.take() {
                m.insert(0, s);
            }
            v.value = Some(Value::Indexed(m));
        }
        if let Some(on) = attrs.integer {
            v.integer = on;
        }
        if let Some(on) = attrs.lower {
            v.lower = on;
        }
        if let Some(on) = attrs.upper {
            v.upper = on;
        }
        if let Some(on) = attrs.cap {
            v.cap = on;
        }
        if let Some(on) = attrs.trace {
            v.trace = on;
        }
        if let Some(on) = attrs.exported {
            v.exported = on;
        }
    }

    if let Some(on) = attrs.nameref {
        if on {
            if let Some(val) = value
                && !(is_name(val) || split_subscript(val).is_some_and(|(b, _)| is_name(b)))
            {
                sh.error(format!(
                    "{bname}: `{}': invalid variable name for name reference",
                    lossy(val)
                ));
                return Err(Flow::Error(1));
            }
            if value == Some(name) {
                sh.error(format!(
                    "{bname}: {}: nameref variable self references not allowed",
                    lossy(name)
                ));
                return Err(Flow::Error(1));
            }
            let v = sh.vars.entry(name);
            v.nameref = true;
            if let Some(val) = value {
                v.value = Some(Value::Str(val.to_vec()));
            }
        } else {
            sh.vars.entry(name).nameref = false;
        }
    } else if let Some(val) = value {
        if sub.is_none()
            && sh
                .vars
                .var(name)
                .is_some_and(|v| v.nameref && v.scalar().is_none_or(<[u8]>::is_empty))
            && !crate::params::valid_ref_target(val)
        {
            sh.error(format!("{bname}: `{}': not a valid identifier", lossy(val)));
            return Err(Flow::Error(1));
        }
        let is_compound = val.first() == Some(&b'(')
            && val.last() == Some(&b')')
            && sub.is_none()
            && (attrs.indexed || attrs.assoc || compound.iter().any(|c| c == arg));
        if is_compound {
            sh.assign_array(name, parse_compound(val), append)?;
        } else if let Some(sub) = sub {
            // An index is expanded once more (its quotes removed).
            let sub = if sh.is_assoc(name) {
                sub.into()
            } else {
                crate::params::dequote_subscript(sub)
            };
            sh.assign_element(name, &sub, val.to_vec(), append)?;
        } else {
            sh.assign_scalar(name, val.to_vec(), append)?;
        }
    }

    if attrs.readonly == Some(true) {
        sh.vars.entry(&target).readonly = true;
    }
    if target == b"PATH" {
        sh.resolver.clear();
    }
    Ok(())
}

/// `unset [-fvn] name...`
pub fn unset(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut funcs = false;
    let mut vars_only = false;
    let mut nameref = false;
    let mut i = 1;
    while let Some(arg) = a.get(i) {
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' {
            break;
        }
        for &c in &arg[1..] {
            match c {
                b'f' => funcs = true,
                b'v' => vars_only = true,
                b'n' => nameref = true,
                _ => {
                    crate::builtins::invalid_option(sh, "unset", &format!("-{}", c as char));
                    return Ok(2);
                }
            }
        }
        i += 1;
    }
    let mut status = 0;
    for name in &a[i..] {
        if funcs && !vars_only {
            if sh.specials.func_attrs.get(name).is_some_and(|a| a.readonly) {
                sh.error(format!(
                    "unset: {}: cannot unset: readonly function",
                    lossy(name)
                ));
                status = 1;
                continue;
            }
            sh.funcs.remove(name.as_slice());
            sh.specials.func_attrs.remove(name.as_slice());
            continue;
        }
        let base = split_subscript(name).map_or(name.as_slice(), |(b, _)| b);
        // `x[` (no `]`): ignored, as bash.
        if let Some(open) = name.iter().position(|&c| c == b'[')
            && split_subscript(name).is_none()
            && is_name(&name[..open])
        {
            continue;
        }
        if !is_name(base) && !vars_only && !nameref {
            // As bash: without -v, a name that cannot be a variable's is
            // a function's.
            sh.funcs.remove(name.as_slice());
            continue;
        }
        if !is_name(base) {
            sh.error(format!("unset: `{}': not a valid identifier", lossy(name)));
            status = 1;
            continue;
        }
        // Namerefs in a circle: bash warns (twice) and unsets the name.
        if !nameref && sh.vars.is_circular(name) {
            for _ in 0..2 {
                sh.error(format!("warning: {}: circular name reference", lossy(name)));
            }
            let _ = sh.vars.unset_raw(name);
            continue;
        }
        if nameref && sh.vars.var(name).is_some_and(|v| v.nameref) {
            if sh.vars.unset_raw(name).is_err() {
                sh.error(format!(
                    "unset: {}: cannot unset: readonly variable",
                    lossy(name)
                ));
                status = 1;
            }
            continue;
        }
        if !vars_only
            && base == name.as_slice()
            && !sh.vars.exists(name)
            && sh.funcs.contains_key(name.as_slice())
        {
            if sh.specials.func_attrs.get(name).is_some_and(|a| a.readonly) {
                sh.error(format!(
                    "unset: {}: cannot unset: readonly function",
                    lossy(name)
                ));
                status = 1;
                continue;
            }
            sh.funcs.remove(name.as_slice());
            sh.specials.func_attrs.remove(name.as_slice());
            continue;
        }
        match sh.unset_var(name) {
            Ok(()) => {}
            Err(Flow::Error(n)) => status = n,
            Err(f) => return Err(f),
        }
    }
    Ok(status)
}

/// `let expr...`
pub fn let_(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    // `let -- expr`
    let a = if a.get(1).is_some_and(|x| x == b"--") {
        &a[1..]
    } else {
        a
    };
    if a.len() < 2 {
        sh.error("let: expression expected");
        return Ok(1);
    }
    let mut last = 0;
    for e in &a[1..] {
        sh.specials.in_let = true;
        let r = sh.arith(e);
        sh.specials.in_let = false;
        match r {
            Ok(v) => last = v,
            Err(e) => {
                if let Some(f) = sh.arith_error("let: ", &e) {
                    return Err(f);
                }
                return Ok(1);
            }
        }
    }
    Ok((last == 0) as i32)
}

/// `mapfile` / `readarray`.
pub fn mapfile(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let bname = lossy(&a[0]).into_owned();
    let mut delim = b'\n';
    let mut count: Option<usize> = None;
    let mut origin: Option<i64> = None;
    let mut skip = 0usize;
    let mut strip = false;
    let mut fd = 0;
    let mut callback: Option<Vec<u8>> = None;
    let mut quantum = 5000usize;
    let mut i = 1;
    let num = |sh: &Shell, s: Option<&Vec<u8>>, what: &str| -> Result<i64, i32> {
        s.and_then(|s| std::str::from_utf8(s).ok()?.trim().parse().ok())
            .ok_or_else(|| {
                sh.error(format!(
                    "{bname}: {}: invalid {what}",
                    s.map_or("".into(), |s| lossy(s))
                ));
                1
            })
    };
    while let Some(arg) = a.get(i) {
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' {
            break;
        }
        let opt = arg[1];
        // The option's argument: the rest of this word, or the next one.
        let val = if arg.len() > 2 {
            Some(arg[2..].to_vec())
        } else if matches!(opt, b'd' | b'n' | b'O' | b's' | b'u' | b'C' | b'c') {
            i += 1;
            a.get(i).cloned()
        } else {
            None
        };
        match opt {
            b't' => strip = true,
            b'd' => delim = val.as_ref().and_then(|v| v.first().copied()).unwrap_or(0),
            b'n' => match num(sh, val.as_ref(), "line count") {
                Ok(n) if n >= 0 => count = (n > 0).then_some(n as usize),
                Ok(_) | Err(_) => return Ok(1),
            },
            b'O' => match num(sh, val.as_ref(), "array origin") {
                Ok(n) if n >= 0 => origin = Some(n),
                Ok(_) | Err(_) => return Ok(1),
            },
            b's' => match num(sh, val.as_ref(), "line count") {
                Ok(n) if n >= 0 => skip = n as usize,
                Ok(_) | Err(_) => return Ok(1),
            },
            b'u' => match num(sh, val.as_ref(), "file descriptor specification") {
                Ok(n) if n >= 0 => fd = n as i32,
                Ok(_) | Err(_) => return Ok(1),
            },
            b'C' => callback = val,
            b'c' => match num(sh, val.as_ref(), "callback quantum") {
                Ok(n) if n > 0 => quantum = n as usize,
                Ok(_) | Err(_) => return Ok(1),
            },
            _ => {
                crate::builtins::invalid_option(sh, &bname, &format!("-{}", opt as char));
                return Ok(2);
            }
        }
        i += 1;
    }
    let name = a.get(i).cloned().unwrap_or_else(|| b"MAPFILE".to_vec());
    if !is_name(&name) {
        sh.error(format!(
            "{bname}: `{}': not a valid identifier",
            lossy(&name)
        ));
        return Ok(1);
    }
    if !sys::is_open(fd) {
        sh.error(format!(
            "{bname}: {fd}: invalid file descriptor: Bad file descriptor"
        ));
        return Ok(1);
    }
    if sh.vars.var(&name).is_some_and(|v| v.readonly) {
        sh.error(format!("{bname}: {}: readonly variable", lossy(&name)));
        return Ok(1);
    }
    let mut index = match origin {
        Some(o) => o,
        None => {
            if sh.is_assoc(&name) {
                sh.error(format!("{bname}: {}: not an indexed array", lossy(&name)));
                return Ok(1);
            }
            sh.set_array_var(&name, Vec::new())?;
            0
        }
    };
    if origin.is_some() && !sh.is_array(&name) {
        let cur = sh.var_scalar(&name);
        sh.set_array_var(&name, cur.into_iter().collect())?;
    }
    // Byte at a time when a count is given, so that what follows stays
    // in the input; in blocks otherwise.
    let mut pending: Vec<u8> = Vec::new();
    let mut eof = false;
    let mut taken = 0usize;
    let mut seen = 0usize;
    loop {
        if count.is_some_and(|c| taken >= c) {
            break;
        }
        // Find a whole line in what was read.
        let line = match pending.iter().position(|&b| b == delim) {
            Some(p) => {
                let rest = pending.split_off(p + 1);
                std::mem::replace(&mut pending, rest)
            }
            None if eof => {
                if pending.is_empty() {
                    break;
                }
                std::mem::take(&mut pending)
            }
            None => {
                let mut buf = [0u8; 4096];
                let want = if count.is_some() { 1 } else { buf.len() };
                match sys::read(fd, &mut buf[..want]) {
                    Ok(0) | Err(_) => eof = true,
                    Ok(n) => pending.extend_from_slice(&buf[..n]),
                }
                continue;
            }
        };
        seen += 1;
        if seen <= skip {
            continue;
        }
        let mut line = line;
        // A NUL delimiter never stays: bash's strings end at it.
        if (strip || delim == 0) && line.last() == Some(&delim) {
            line.pop();
        }
        if let Some(cb) = &callback
            && taken % quantum == quantum - 1
        {
            let mut cmd = cb.clone();
            cmd.push(b' ');
            cmd.extend_from_slice(index.to_string().as_bytes());
            cmd.push(b' ');
            cmd.extend_from_slice(&single_quote(&line));
            sh.run_source(&cmd)?;
        }
        if let Err(f) = sh.assign_element(&name, index.to_string().as_bytes(), line, false) {
            return crate::shell::flow_status(f);
        }
        index += 1;
        taken += 1;
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compound_text() {
        let items = parse_compound(b"(a 'b c' [k]=\"v w\" [x]+=y \\])");
        assert_eq!(
            items,
            vec![
                (None, b"a".to_vec(), false),
                (None, b"b c".to_vec(), false),
                (Some(b"k".to_vec()), b"v w".to_vec(), false),
                (Some(b"x".to_vec()), b"y".to_vec(), true),
                (None, b"]".to_vec(), false),
            ]
        );
    }
}
