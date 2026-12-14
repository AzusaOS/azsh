//! Builtins about variables: `declare`/`typeset`, `local`, `export`,
//! `readonly`, `unset`, `let`, `mapfile`/`readarray`.

use crate::params::{array_literal, quote_dq, single_quote};
use crate::parser::is_name;
use crate::shell::{Exec, Flow, Shell, TempAssignments, lossy};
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
    inherit: bool,
    indexed: bool,
    assoc: bool,
    remove_indexed: bool,
    remove_assoc: bool,
    integer: Option<bool>,
    lower: Option<bool>,
    upper: Option<bool>,
    cap: Option<bool>,
    nameref: Option<bool>,
    readonly: Option<bool>,
    exported: Option<bool>,
    trace: Option<bool>,
}

impl Attrs {
    /// Whether `v` has every attribute asked for (`declare -p -x`).
    fn filter(&self, sh: &Shell, name: &[u8], v: &Var) -> bool {
        (!self.indexed || v.is_indexed() || (v.dynamic && !v.is_assoc() && sh.is_array(name)))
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
    declare_impl(sh, a, Mode::Declare, None)
}

/// `local`.
pub fn local(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    declare_impl(sh, a, Mode::Local, None)
}

/// Declarations can adopt a temporary assignment for the name declared.
pub(crate) fn declare_prefixed(sh: &mut Shell, a: &[Vec<u8>], saved: &mut TempAssignments) -> Exec {
    let mode = if a[0] == b"local" {
        Mode::Local
    } else {
        Mode::Declare
    };
    declare_impl(sh, a, mode, Some(saved))
}

/// `export`.
pub fn export(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    declare_impl(sh, a, Mode::Export, None)
}

/// `readonly`.
pub fn readonly(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    declare_impl(sh, a, Mode::Readonly, None)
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
        b"SHELLOPTS" | b"BASHOPTS" | b"PIPESTATUS" | b"BASH_CMDS" | b"BASH_ALIASES" => {
            Listed::Value
        }
        // Real arrays in bash, empty in `-c`.
        b"BASH_SOURCE" | b"BASH_LINENO" if sh.with_value(name, |v| v.is_some()) => Listed::Value,
        b"DIRSTACK" | b"GROUPS" | b"BASH_SOURCE" | b"BASH_LINENO" => Listed::EmptyArray,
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
            buf.extend_from_slice(crate::print::function_in(&f, body, sh.opts.posix).as_bytes());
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

fn declare_impl(
    sh: &mut Shell,
    a: &[Vec<u8>],
    mode: Mode,
    mut saved: Option<&mut TempAssignments>,
) -> Exec {
    if mode == Mode::Local && sh.func_depth == 0 {
        sh.error("local: can only be used in a function");
        return Ok(1);
    }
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
                (Mode::Readonly, b'n') => attrs.readonly = Some(!on),
                // `+f` does not select functions.
                (_, b'f') => funcs |= on,
                (Mode::Declare | Mode::Local, b'F') => {
                    funcs = true;
                    func_names_only = true;
                }
                (Mode::Declare, b'g') => global = true,
                (_, b'a') => {
                    attrs.indexed = on;
                    attrs.remove_indexed = !on;
                }
                (_, b'A') => {
                    attrs.assoc = on;
                    attrs.remove_assoc = !on;
                }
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
                    sh.error(format!("{bname}: -{}: invalid option", c as char));
                    crate::builtins::usage(&match mode {
                        Mode::Declare => format!(
                            "{bname}: usage: {bname} [-aAfFgiIlnrtux] {} or {bname} -p [-aAfFilnrtux] [name ...]",
                            if bname == "typeset" {
                                "name[=value] ..."
                            } else {
                                "[name[=value] ...]"
                            }
                        ),
                        Mode::Local => "local: usage: local [option] name[=value] ...".into(),
                        Mode::Export => {
                            "export: usage: export [-fn] [name[=value] ...] or export -p [-f]"
                                .into()
                        }
                        Mode::Readonly => {
                            "readonly: usage: readonly [-aAf] [name[=value] ...] or readonly -p"
                                .into()
                        }
                    });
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
    if funcs && matches!(mode, Mode::Declare | Mode::Local) {
        for (flag, enabled) in [
            ('a', attrs.indexed),
            ('A', attrs.assoc),
            ('i', attrs.integer == Some(true)),
            ('n', attrs.nameref == Some(true)),
        ] {
            if enabled {
                sh.error(format!("{bname}: -{flag}: invalid option"));
                return Ok(1);
            }
        }
        if args
            .iter()
            .any(|arg| arg.contains(&b'=') && !sh.funcs.contains_key(arg))
        {
            sh.error(format!("{bname}: cannot use `-f' to make functions"));
            return Ok(1);
        }
    }
    // Array declarations take precedence over the nameref attribute.
    if attrs.indexed || attrs.assoc {
        attrs.nameref = None;
    }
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
                if !attrs.filter(sh, &k, &v) {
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
                        buf.extend_from_slice(&declare_line(sh, &k, &plain));
                        buf.push(b'\n');
                        continue;
                    }
                }
                let line = declare_line(sh, &k, &v);
                if sh.opts.posix && matches!(mode, Mode::Export | Mode::Readonly) {
                    buf.extend_from_slice(bname.as_bytes());
                    buf.extend_from_slice(if v.is_indexed() {
                        b" -a "
                    } else if v.is_assoc() {
                        b" -A "
                    } else {
                        b" "
                    });
                    let mut parts = line.splitn(3, |&c| c == b' ');
                    if let Some(assignment) = parts.nth(2) {
                        buf.extend_from_slice(assignment);
                    }
                } else {
                    buf.extend_from_slice(&line);
                }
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
            match sh
                .vars
                .var(name)
                .filter(|_| mode != Mode::Local || sh.vars.is_local(name))
            {
                Some(v) => {
                    // Written at once: errors come in order.
                    let v = v.clone();
                    let mut line = declare_line(sh, name, &v);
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
        // Expose the global binding even if the local is a nameref.
        // The regular declaration path applies array and integer attributes.
        let name = arg
            .split(|&c| matches!(c, b'[' | b'+' | b'='))
            .next()
            .unwrap_or_default();
        if let Some(saved) = saved.as_deref_mut() {
            let persist = attrs.readonly == Some(true) || attrs.exported == Some(true);
            sh.prepare_declaration_prefix(saved, name, global, persist);
        }
        let declare =
            |sh: &mut Shell| declare_one(sh, arg, &attrs, mode, global, &compound, &bname);
        let result = if global {
            let targets = sh.vars.global_targets(name, attrs.nameref != Some(true));
            sh.declaration_scope(targets, declare)
        } else {
            declare(sh)
        };
        match result {
            Ok(()) => {}
            Err(Flow::Error(n)) if sh.posix_special() && sh.no_errexit == 0 => {
                return Err(Flow::Exit(n));
            }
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
            if mode == Mode::Export
                && attrs.exported == Some(true)
                && (name.contains(&b'=') || name.contains(&b'/'))
            {
                sh.error(format!("{bname}: {}: cannot export", lossy(name)));
                status = 1;
                continue;
            }
            let fa = sh.specials.func_attrs.entry(name.clone()).or_default();
            if mode != Mode::Readonly && attrs.readonly == Some(false) && fa.readonly {
                sh.error(format!("{bname}: {}: readonly function", lossy(name)));
                status = 1;
                continue;
            }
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
    // Declarations re-read the expanded operand as an assignment.
    // With assoc_expand_once the first closing bracket ends the key.
    if let Some(key) = sub
        && (attrs.assoc || sh.is_assoc(name))
        && if sh.shopt.assoc_expand_once {
            key.contains(&b']')
        } else {
            crate::parser::parse_subscript(key).is_none()
        }
    {
        sh.error(format!("{bname}: `{}': not a valid identifier", lossy(arg)));
        return Err(Flow::Error(1));
    }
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
    // `export -n name` does not create it.
    if mode == Mode::Export && attrs.exported == Some(false) && value.is_none() {
        if let Some(v) = sh.vars.var_mut(sh.vars.resolve(name).to_vec().as_slice()) {
            v.exported = false;
        }
        return Ok(());
    }
    if mode == Mode::Readonly && attrs.readonly == Some(false) && value.is_none() {
        return Ok(());
    }
    let in_func = sh.func_depth > 0;
    let make_local = match mode {
        Mode::Local => true,
        Mode::Declare => in_func && !global,
        _ => false,
    };
    let localize = |sh: &mut Shell, name: &[u8]| {
        // A global readonly binding cannot be shadowed. A caller's local
        // binding, even one marked readonly, belongs to a different scope.
        if !sh.vars.is_shadowed(name) && sh.vars.var(name).is_some_and(|v| v.readonly) {
            // A compound has already tried to create the array before
            // the builtin tries to apply its attributes.
            if compound.iter().any(|c| c == arg) {
                sh.error(format!("{}: readonly variable", lossy(name)));
            }
            sh.error(format!("{bname}: {}: readonly variable", lossy(name)));
            return Err(Flow::Error(1));
        }
        // A prefix assignment belongs to this call. A local declaration
        // starts with that value even without localvar_inherit.
        sh.make_local_binding(name, attrs.inherit || sh.shopt.localvar_inherit);
        Ok(())
    };
    if make_local && !sh.vars.is_local(name) {
        localize(sh, name)?;
    }
    if sub.is_some() && attrs.nameref != Some(true) {
        sh.remove_nameref_for_array(name)?;
    }
    if make_local && attrs.nameref.is_none() && sh.vars.is_local(name) {
        let target = sh.vars.resolve(name);
        if target != name && is_name(target) && !sh.vars.is_local(target) {
            // A declaration through a reference already local to this
            // function makes its target local too.
            let target = target.to_vec();
            localize(sh, &target)?;
        }
    }

    // -n assigns a reference itself. +n keeps the reference active
    // while applying the other attributes and assigning the target.
    let (resolved, last_ref) = sh.vars.resolve_ref(name);
    if matches!(mode, Mode::Readonly | Mode::Export) && split_subscript(resolved).is_some() {
        sh.error(format!(
            "{bname}: `{}': not a valid identifier",
            lossy(resolved)
        ));
        return Err(Flow::Error(1));
    }
    let clear_ref = last_ref
        .filter(|_| attrs.nameref == Some(false))
        .map(<[u8]>::to_vec);
    if let Some(reference) = &clear_ref {
        if sh
            .vars
            .var(reference)
            .is_some_and(|v| v.readonly && v.scalar().is_some())
        {
            sh.error(format!("{bname}: {}: readonly variable", lossy(name)));
            return Err(Flow::Error(1));
        }
        if value.is_none()
            && !(Attrs {
                nameref: None,
                ..*attrs
            })
            .any()
        {
            sh.vars.entry(reference).nameref = false;
            return Ok(());
        }
    }
    if attrs.readonly == Some(false)
        && value.is_none()
        && attrs.nameref.is_none()
        && sh
            .vars
            .var(resolved)
            .is_some_and(|v| v.nameref && v.scalar().is_none())
    {
        // +r follows an unbound reference to no target.
        return Ok(());
    }
    let target = if attrs.nameref == Some(true) {
        name.to_vec()
    } else {
        resolved.to_vec()
    };
    let target = split_subscript(&target).map_or(target.clone(), |(b, _)| b.to_vec());
    {
        let readonly = sh.vars.var(&target).is_some_and(|v| v.readonly);
        if readonly
            && (value.is_some()
                || attrs.readonly == Some(false)
                || attrs.nameref.is_some()
                || attrs.integer.is_some()
                || attrs.indexed
                || attrs.assoc
                || attrs.remove_indexed
                || attrs.remove_assoc)
        {
            // An unquoted compound assignment is performed before the
            // attribute builtin runs. With -a/-A, its caller reports it.
            let prefix = match mode {
                Mode::Export | Mode::Readonly if !(attrs.indexed || attrs.assoc) => String::new(),
                _ if compound.iter().any(|c| c == arg) => sh
                    .specials
                    .frames
                    .iter()
                    .rev()
                    .find(|f| !f.sourced)
                    .map(|frame| format!("{}: ", lossy(&frame.func)))
                    .unwrap_or_default(),
                _ => format!("{bname}: "),
            };
            let shown = if clear_ref.is_some() { name } else { &target };
            sh.error(format!("{prefix}{}: readonly variable", lossy(shown)));
            return Err(Flow::Error(1));
        }
    }
    if let Some(v) = sh.vars.var(&target)
        && ((attrs.remove_indexed && v.is_indexed()) || (attrs.remove_assoc && v.is_assoc()))
    {
        sh.error(format!(
            "{bname}: {}: cannot destroy array variables in this way",
            lossy(name)
        ));
        return Err(Flow::Error(1));
    }
    let mut ref_value = None;
    if attrs.nameref == Some(true) {
        let array_word = compound.iter().any(|c| c == arg);
        if array_word && let Some(list) = value {
            // The list is assigned before the attribute is applied.
            sh.assign_array(name, parse_compound(list), append)?;
        }
        let old = sh.vars.var(name);
        if value.is_some() && attrs.integer == Some(true) {
            // Integer conversion cannot produce an identifier. Existing
            // namerefs retain their value when acquiring the attribute.
            if let Some(v) = sh.vars.var_mut(name).filter(|v| v.nameref) {
                v.integer = true;
            }
            return Err(Flow::Error(1));
        }
        if let Some(text) = value
            && !array_word
            && !append
            && !text.is_empty()
            && !crate::params::valid_ref_target(text)
        {
            sh.error(format!(
                "{bname}: `{}': invalid variable name for name reference",
                lossy(text)
            ));
            return Err(Flow::Error(1));
        }
        if sub.is_some() || old.is_some_and(|v| v.is_indexed() || v.is_assoc()) {
            sh.error(format!(
                "{bname}: {}: reference variable cannot be an array",
                lossy(lhs)
            ));
            return Err(Flow::Error(1));
        }
        let current = old.and_then(Var::scalar);
        ref_value = value.map(|val| {
            let mut text = if append {
                current.unwrap_or_default().to_vec()
            } else {
                Vec::new()
            };
            text.extend_from_slice(val);
            text
        });
        if let Some(val) = ref_value.as_deref().or(current) {
            if val.is_empty() && value.is_some() {
                sh.error(format!("{bname}: `': not a valid identifier"));
                return Err(Flow::Error(1));
            }
            if !crate::params::valid_ref_target(val) {
                sh.error(format!(
                    "{bname}: `{}': invalid variable name for name reference",
                    lossy(val)
                ));
                return Err(Flow::Error(1));
            }
            if split_subscript(val).map_or(val, |(base, _)| base) == name {
                if !make_local {
                    let prefix = if append {
                        String::new()
                    } else {
                        format!("{bname}: ")
                    };
                    sh.error(format!(
                        "{prefix}{}: nameref variable self references not allowed",
                        lossy(name)
                    ));
                    return Err(Flow::Error(1));
                }
                let warning = format!("warning: {}: circular name reference", lossy(name));
                sh.error(format!("{bname}: {warning}"));
                sh.error(warning);
            }
        }
    }

    // Attributes that shape the value go first, so that `declare -i
    // x=1+1` stores 2. `export -a name` and `readonly -a name` (no value)
    // do not make arrays.
    let explicit_array = attrs.indexed || attrs.assoc;
    let array_word = compound.iter().any(|c| c == arg);
    if !explicit_array
        && sub.is_some()
        && !sh.is_array(&target)
        && value.is_some_and(|val| val.starts_with(b"(") && val.ends_with(b")"))
    {
        sh.error(format!(
            "warning: {}: quoted compound array assignment deprecated",
            lossy(arg)
        ));
    }
    let mut attrs = *attrs;
    if sub.is_some() && !attrs.assoc && !sh.is_assoc(&target) {
        attrs.indexed = true;
    }
    if matches!(mode, Mode::Export | Mode::Readonly) && value.is_none() {
        attrs.indexed = false;
        attrs.assoc = false;
    }
    let attrs = &attrs;
    if let Some(var) = sh.vars.var(&target) {
        let conversion = if attrs.assoc && var.is_indexed() {
            Some("indexed to associative")
        } else if attrs.indexed && var.is_assoc() {
            Some("associative to indexed")
        } else {
            None
        };
        if let Some(kind) = conversion {
            let error = format!("{}: cannot convert {kind} array", lossy(&target));
            if array_word {
                let caller = sh
                    .specials
                    .frames
                    .last()
                    .filter(|f| !f.sourced)
                    .map(|f| format!("{}: ", lossy(&f.func)))
                    .unwrap_or_default();
                sh.error(format!("{caller}{error}"));
                if !in_func {
                    return Err(sh.discard(false));
                }
            }
            sh.error(format!("{bname}: {error}"));
            return Err(Flow::Error(1));
        }
    }
    {
        let converting = attrs.assoc && !make_local && sh.vars.var(&target).is_some();
        let v = sh.vars.entry(&target);
        if attrs.assoc || attrs.indexed {
            v.nameref = false;
        }
        if v.value.is_none() && value.is_none() && (attrs.assoc || attrs.indexed) {
            v.empty_decl = true;
        }
        if attrs.assoc && !v.is_assoc() {
            // Conversion of a scalar uses the smaller hash table, which
            // affects key order even after a compound replaces its values.
            let mut a = if converting {
                Assoc::for_table(128)
            } else {
                Assoc::default()
            };
            if let Some(Value::Str(s)) = v.value.take() {
                a.insert(b"0".to_vec(), s);
            }
            v.value = Some(Value::Assoc(a));
        } else if attrs.indexed && !v.is_indexed() {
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

    if attrs.nameref == Some(true) {
        let v = sh.vars.entry(name);
        if !v.nameref {
            v.integer = attrs.integer == Some(true);
            v.upper = attrs.upper == Some(true);
            v.lower = attrs.lower == Some(true);
            v.cap = attrs.cap == Some(true);
        }
        v.nameref = true;
        if let Some(val) = ref_value {
            v.value = Some(Value::Str(val));
        }
    } else if let Some(val) = value {
        if sub.is_none()
            && sh
                .vars
                .var(name)
                .is_some_and(|v| v.nameref && v.scalar().is_none_or(<[u8]>::is_empty))
            && !crate::params::valid_ref_target(val)
        {
            if make_local {
                sh.error(format!(
                    "{bname}: `{}': invalid variable name for name reference",
                    lossy(val)
                ));
                return Err(Flow::Error(1));
            }
            sh.error(format!("{bname}: `{}': not a valid identifier", lossy(val)));
            let _ = sh.vars.unset_raw(name);
            return Err(Flow::Error(1));
        }
        let is_compound = val.first() == Some(&b'(')
            && val.last() == Some(&b')')
            && (explicit_array
                || (sub.is_none()
                    && ((matches!(mode, Mode::Declare | Mode::Local) && sh.is_array(name))
                        || array_word)));
        sh.assigning_builtin(bname, |sh| {
            if is_compound {
                // A compound word was expanded while building argv. A
                // quoted list still needs word expansion, including
                // splitting, substitutions and array splicing.
                let items =
                    if !array_word && let Some(items) = crate::parser::parse_array_literal(val) {
                        let associative = sh.is_assoc(name);
                        sh.declaration_input(|sh| sh.expand_array_items(&items, associative))?
                    } else {
                        parse_compound(val)
                    };
                sh.assign_array(name, items, append)
            } else if let Some(sub) = sub {
                if sub.is_empty() {
                    sh.error(format!("{}[]: bad array subscript", lossy(name)));
                    return Err(Flow::Error(1));
                }
                // For an explicit element, -g applies the declaration
                // attributes globally, then assigns the visible element.
                sh.declaration_input(|sh| {
                    if sh
                        .specials
                        .expanded_subscripts
                        .iter()
                        .any(|word| word == arg)
                    {
                        sh.assign_element(name, sub, val.to_vec(), append)
                    } else {
                        let sub = sh.expand_element_subscript(name, sub)?;
                        sh.assign_element(name, &sub, val.to_vec(), append)
                    }
                })
            } else {
                sh.assign_scalar(name, val.to_vec(), append)
            }
        })?;
    }

    if let Some(reference) = clear_ref {
        sh.vars.entry(&reference).nameref = false;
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
                    sh.error(format!("unset: -{}: invalid option", c as char));
                    crate::builtins::usage("unset: usage: unset [-f] [-v] [-n] [name ...]");
                    return Ok(2);
                }
            }
        }
        i += 1;
    }
    if funcs && vars_only {
        sh.error("unset: cannot simultaneously unset a function and a variable");
        return Ok(1);
    }
    let mut status = 0;
    for name in &a[i..] {
        let subscript = split_subscript(name);
        let base = subscript.map_or(name.as_slice(), |(b, _)| b);
        let valid = is_name(base) && !subscript.is_some_and(|(_, sub)| sub.is_empty());
        // Without -v a non-identifier can still name a function.
        if funcs
            || (!vars_only
                && !nameref
                && (!valid
                    || (subscript.is_none()
                        && !sh.vars.exists(name)
                        && sh.funcs.contains_key(name))))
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
        if !valid {
            if vars_only {
                sh.error(format!("unset: `{}': not a valid identifier", lossy(name)));
                if sh.posix_special() && sh.no_errexit == 0 {
                    return Err(Flow::Exit(1));
                }
                status = 1;
            }
            continue;
        }
        if nameref && !sh.vars.var(name).is_some_and(|v| v.nameref) {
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
        match sh.unset_var(name) {
            Ok(()) => {}
            Err(Flow::Error(n)) if sh.posix_special() && sh.no_errexit == 0 => {
                return Err(Flow::Exit(n));
            }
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
        match sh.arith_raw(e, "let: ") {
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
                sh.error(format!("{bname}: -{}: invalid option", opt as char));
                return Ok(2);
            }
        }
        i += 1;
    }
    let name = a.get(i).cloned().unwrap_or_else(|| b"MAPFILE".to_vec());
    if name.is_empty() {
        sh.error(format!("{bname}: empty array variable name"));
        return Ok(2);
    }
    sh.assigning_builtin(&bname, |sh| sh.array_target(&name).map(|_| ()))?;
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
