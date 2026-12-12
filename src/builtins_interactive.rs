//! Builtins of interactive use: `history`, `fc`, `complete`, `compgen`,
//! `compopt`.

use crate::edit::complete::{self, Action, CompOpts, CompSpec, Context};
use crate::edit::history::{self, Expanded};
use crate::edit::{self as ed};
use crate::shell::{Exec, Shell, lossy};
use crate::sys;

fn out(s: &[u8]) -> i32 {
    match sys::write_all(1, s) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

fn err(msg: String) {
    let _ = sys::write_all(2, format!("azsh: {msg}\n").as_bytes());
}

fn os(p: &[u8]) -> &std::ffi::OsStr {
    <std::ffi::OsStr as crate::shell::FromBytesCompat>::from_bytes_compat(p)
}

fn parse_i64(s: &[u8]) -> Option<i64> {
    std::str::from_utf8(s).ok()?.parse().ok()
}

// ---- history ------------------------------------------------------------------

/// `history [n]`, `history -c`, `-d offset`, `-anrw [file]`, `-p args`,
/// `-s args`.
pub fn history(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut i = 1;
    let mut flags = Vec::new();
    let mut delete: Option<Vec<u8>> = None;
    while i < a.len() {
        let arg = &a[i];
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' || parse_i64(arg).is_some() {
            break;
        }
        for &c in &arg[1..] {
            match c {
                b'c' | b'a' | b'n' | b'r' | b'w' | b'p' | b's' => flags.push(c),
                b'd' => {
                    i += 1;
                    match a.get(i) {
                        Some(v) => delete = Some(v.clone()),
                        None => {
                            sh.error("history: -d: option requires an argument");
                            return Ok(2);
                        }
                    }
                }
                _ => {
                    sh.error(format!("history: -{}: invalid option", c as char));
                    crate::builtins::usage(
                        "history: usage: history [-c] [-d offset] [n] or history -anrw [filename] or history -ps arg [arg...]",
                    );
                    return Ok(2);
                }
            }
        }
        i += 1;
    }
    let rest = &a[i.min(a.len())..];
    let h = &mut sh.edit.history;
    if flags.contains(&b'c') {
        h.clear();
        return Ok(0);
    }
    if let Some(d) = delete {
        return Ok(history_delete(sh, &d));
    }
    if flags.contains(&b'p') {
        let mut st = sh.edit.hist_exp.clone();
        let mut status = 0;
        for arg in rest {
            match history::expand(arg, &sh.edit.history.entries, sh.edit.history.base, &mut st) {
                Ok(Expanded::Unchanged) => {
                    out(arg);
                    out(b"\n");
                }
                Ok(Expanded::Changed(l) | Expanded::Print(l)) => {
                    out(&l);
                    out(b"\n");
                }
                Err(e) => {
                    sh.error(format!("history: {e}"));
                    status = 1;
                }
            }
        }
        sh.edit.hist_exp = st;
        return Ok(status);
    }
    if flags.contains(&b's') {
        // The `history -s` line itself is replaced.
        if sh.edit.history_on {
            sh.edit.history.pop();
        }
        let line = rest.join(&b' ');
        if !line.is_empty() {
            sh.edit.history.push(line, crate::tz::now());
        }
        return Ok(0);
    }
    if let Some(&f) = flags.iter().find(|f| b"anrw".contains(f)) {
        let file = match rest.first() {
            Some(f) => f.clone(),
            None => match ed::hist_file(sh) {
                Some(f) => f,
                None => return Ok(1),
            },
        };
        let r = match f {
            b'a' => ed::append_history(sh, &file),
            b'w' => ed::write_history(sh, &file),
            b'r' | b'n' => match std::fs::read(os(&file)) {
                Ok(data) => {
                    let mut extra = history::History::default();
                    let n = extra.read(&data, sh.shopt.lithist);
                    let h = &mut sh.edit.history;
                    // `-n`: only the entries added to the file since this
                    // shell last read or wrote it.
                    let skip = if f == b'n' { h.file_lines.min(n) } else { 0 };
                    for (k, e) in extra.entries.into_iter().enumerate().skip(skip) {
                        h.push(e, extra.times.get(k).copied().unwrap_or(0));
                    }
                    if f == b'n' {
                        h.file_lines = n;
                    } else {
                        h.file_lines = h.file_lines.max(n);
                    }
                    if let Some(size) =
                        history::Filter::new(None, None, sh.vars.get(b"HISTSIZE")).size
                    {
                        sh.edit.history.trim(size);
                    }
                    Ok(())
                }
                Err(e) => Err(e),
            },
            _ => Ok(()),
        };
        return Ok(match r {
            Ok(()) => 0,
            Err(e) => {
                sh.error(format!("history: {}: {e}", lossy(&file)));
                1
            }
        });
    }
    let h = &sh.edit.history;
    let count = match rest.first() {
        Some(n) => match parse_i64(n) {
            Some(n) if n >= 0 => n as usize,
            _ => {
                sh.error(format!("history: {}: numeric argument required", lossy(n)));
                return Ok(2);
            }
        },
        None => h.entries.len(),
    };
    let start = h.entries.len().saturating_sub(count);
    let fmt = sh.vars.get(b"HISTTIMEFORMAT").map(<[u8]>::to_vec);
    let tz = sh.vars.get(b"TZ").map(<[u8]>::to_vec);
    let mut text = Vec::new();
    for (k, e) in h.entries.iter().enumerate().skip(start) {
        text.extend_from_slice(format!("{:5}  ", h.number(k)).as_bytes());
        if let Some(f) = &fmt {
            let t = h.time(k);
            if t == 0 {
                text.extend_from_slice(b"?? ");
            } else {
                let tm = crate::tz::localtime(t, tz.as_deref());
                text.extend_from_slice(&crate::tz::strftime(f, &tm));
            }
        }
        text.extend_from_slice(e);
        text.push(b'\n');
    }
    Ok(out(&text))
}

fn history_delete(sh: &mut Shell, spec: &[u8]) -> i32 {
    let h = &mut sh.edit.history;
    let len = h.entries.len() as i64;
    let to_index = |n: i64| -> Option<usize> {
        if n < 0 {
            let i = len + n;
            (i >= 0).then_some(i as usize)
        } else {
            h.index(n as usize)
        }
    };
    // `start-end` ranges.
    let (lo, hi) = match spec[1..].iter().position(|&c| c == b'-') {
        Some(p) => {
            let (a, b) = spec.split_at(p + 1);
            (parse_i64(a), parse_i64(&b[1..]))
        }
        None => {
            let n = parse_i64(spec);
            (n, n)
        }
    };
    let range = match (lo.and_then(to_index), hi.and_then(to_index)) {
        (Some(a), Some(b)) if a <= b => a..=b,
        _ => {
            sh.error(format!(
                "history: {}: history position out of range",
                lossy(spec)
            ));
            return 1;
        }
    };
    for k in range.rev() {
        h.delete(k);
    }
    0
}

// ---- fc -------------------------------------------------------------------------

/// Finds the history entry a `fc` operand names: a number, a negative
/// offset, or the start of a command.
fn fc_find(h: &history::History, spec: &[u8], skip_last: bool) -> Option<usize> {
    let len = h.entries.len() - usize::from(skip_last && !h.entries.is_empty());
    if len == 0 {
        return None;
    }
    if let Some(n) = parse_i64(spec) {
        if n < 0 {
            return Some(len.saturating_sub(n.unsigned_abs() as usize));
        }
        let n = n as usize;
        return Some(match h.index(n) {
            Some(i) => i.min(len - 1),
            None if n < h.base => 0,
            None => len - 1,
        });
    }
    (0..len).rev().find(|&i| h.entries[i].starts_with(spec))
}

/// `fc -l [-nr] [first [last]]`, `fc -s [old=new] [command]`,
/// `fc [-e editor] [-r] [first [last]]`.
pub fn fc(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut list = false;
    let mut numbers = true;
    let mut reverse = false;
    let mut redo = false;
    let mut editor: Option<Vec<u8>> = None;
    let mut i = 1;
    while i < a.len() {
        let arg = &a[i];
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' || parse_i64(arg).is_some() {
            break;
        }
        for &c in &arg[1..] {
            match c {
                b'l' => list = true,
                b'n' => numbers = false,
                b'r' => reverse = true,
                b's' => redo = true,
                b'e' => {
                    i += 1;
                    match a.get(i) {
                        Some(e) => editor = Some(e.clone()),
                        None => {
                            sh.error("fc: -e: option requires an argument");
                            return Ok(2);
                        }
                    }
                }
                _ => {
                    sh.error(format!("fc: -{}: invalid option", c as char));
                    crate::builtins::usage(
                        "fc: usage: fc [-e ename] [-lnr] [first] [last] or fc -s [pat=rep] [command]",
                    );
                    return Ok(2);
                }
            }
        }
        i += 1;
    }
    let rest: Vec<Vec<u8>> = a[i.min(a.len())..].to_vec();
    // The `fc` command itself is the newest entry: it is not offered,
    // and is replaced by what runs.
    let skip_self = sh.edit.history_on;
    if redo || editor.as_deref() == Some(b"-") {
        let mut subs = Vec::new();
        let mut cmd = None;
        for r in &rest {
            match r.iter().position(|&c| c == b'=') {
                Some(p) if cmd.is_none() => subs.push((r[..p].to_vec(), r[p + 1..].to_vec())),
                _ => cmd = Some(r.clone()),
            }
        }
        let h = &sh.edit.history;
        let idx = match &cmd {
            Some(c) => fc_find(h, c, skip_self),
            None => fc_find(h, b"-1", skip_self),
        };
        let Some(idx) = idx else {
            sh.error("fc: no command found");
            return Ok(1);
        };
        let mut line = h.entries[idx].clone();
        for (old, new) in subs {
            if old.is_empty() {
                continue;
            }
            let mut o = Vec::new();
            let mut k = 0;
            while k < line.len() {
                if line[k..].starts_with(&old) {
                    o.extend_from_slice(&new);
                    k += old.len();
                } else {
                    o.push(line[k]);
                    k += 1;
                }
            }
            line = o;
        }
        return Ok(fc_run(sh, &line, skip_self));
    }
    let h = &sh.edit.history;
    if h.entries.len() <= usize::from(skip_self) {
        sh.error("fc: history specification out of range");
        return Ok(1);
    }
    let default_first: &[u8] = if list { b"-16" } else { b"-1" };
    let first = match rest.first() {
        Some(f) => fc_find(h, f, skip_self),
        None => fc_find(h, default_first, skip_self),
    };
    let last = match rest.get(1) {
        Some(l) => fc_find(h, l, skip_self),
        None if list => fc_find(h, b"-1", skip_self),
        None => first,
    };
    let (Some(mut first), Some(mut last)) = (first, last) else {
        sh.error("fc: history specification out of range");
        return Ok(1);
    };
    if first > last {
        std::mem::swap(&mut first, &mut last);
        reverse = !reverse;
    }
    let mut idxs: Vec<usize> = (first..=last).collect();
    if reverse {
        idxs.reverse();
    }
    if list {
        let mut text = Vec::new();
        for k in idxs {
            if numbers {
                text.extend_from_slice(format!("{}\t ", h.number(k)).as_bytes());
            } else {
                text.extend_from_slice(b"\t ");
            }
            text.extend_from_slice(&h.entries[k]);
            text.push(b'\n');
        }
        return Ok(out(&text));
    }
    let mut body = Vec::new();
    for k in idxs {
        body.extend_from_slice(&h.entries[k]);
        body.push(b'\n');
    }
    let Some(edited) = ed::edit_in_editor(sh, &body, editor.as_deref()) else {
        return Ok(1);
    };
    Ok(fc_run(sh, &edited, skip_self))
}

/// Shows and runs `text`, which takes the place of the `fc` command in
/// the history.
fn fc_run(sh: &mut Shell, text: &[u8], skip_self: bool) -> i32 {
    let _ = sys::write_all(2, text);
    if !text.ends_with(b"\n") {
        let _ = sys::write_all(2, b"\n");
    }
    if skip_self {
        sh.edit.history.pop();
        ed::record(sh, text);
    }
    match sh.run_source(text) {
        Ok(n) => n,
        Err(crate::shell::Flow::Exit(n)) => {
            sh.status = n;
            n
        }
        Err(_) => sh.status,
    }
}

// ---- complete, compgen, compopt ---------------------------------------------------

#[derive(Default)]
struct SpecArgs {
    spec: CompSpec,
    print: bool,
    remove: bool,
    default: bool,
    empty: bool,
    initial: bool,
    names: Vec<Vec<u8>>,
}

/// Parses `complete`/`compgen` options. `Err(status)` after an error.
fn parse_spec(sh: &Shell, name: &str, a: &[Vec<u8>]) -> Result<SpecArgs, i32> {
    let mut r = SpecArgs::default();
    let mut i = 1;
    let usage = |sh: &Shell, msg: String| {
        sh.error(format!("{name}: {msg}"));
        crate::builtins::builtin_usage(name);
        2
    };
    while i < a.len() {
        let arg = &a[i];
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || (arg[0] != b'-' && !(arg[0] == b'+' && arg[1] == b'o')) {
            break;
        }
        let plus = arg[0] == b'+';
        let mut k = 1;
        while k < arg.len() {
            let c = arg[k];
            k += 1;
            let takes = b"oAGWFCXPS".contains(&c);
            let val = if takes {
                let v = if k < arg.len() {
                    arg[k..].to_vec()
                } else {
                    i += 1;
                    match a.get(i) {
                        Some(v) => v.clone(),
                        None => {
                            return Err(usage(
                                sh,
                                format!("-{}: option requires an argument", c as char),
                            ));
                        }
                    }
                };
                k = arg.len();
                Some(v)
            } else {
                None
            };
            match c {
                b'p' => r.print = true,
                b'r' => r.remove = true,
                b'D' => r.default = true,
                b'E' => r.empty = true,
                b'I' => r.initial = true,
                b'o' => {
                    let v = val.unwrap_or_default();
                    if !r.spec.opts.set(&v, !plus) {
                        return Err(usage(sh, format!("{}: invalid option name", lossy(&v))));
                    }
                }
                b'A' => {
                    let v = val.unwrap_or_default();
                    match Action::from_name(&v) {
                        Some(act) => r.spec.actions.push(act),
                        None => {
                            return Err(usage(sh, format!("{}: invalid action name", lossy(&v))));
                        }
                    }
                }
                b'G' => r.spec.glob = val,
                b'W' => r.spec.wordlist = val,
                b'F' => r.spec.function = val,
                b'C' => r.spec.command = val,
                b'X' => r.spec.filter = val,
                b'P' => r.spec.prefix = val.unwrap_or_default(),
                b'S' => r.spec.suffix = val.unwrap_or_default(),
                _ => match Action::from_flag(c) {
                    Some(act) => r.spec.actions.push(act),
                    None => return Err(usage(sh, format!("-{}: invalid option", c as char))),
                },
            }
        }
        i += 1;
    }
    r.names = a[i.min(a.len())..].to_vec();
    Ok(r)
}

/// `complete`: sets, prints (`-p`) or removes (`-r`) completion specs.
pub fn complete(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let r = match parse_spec(sh, "complete", a) {
        Ok(r) => r,
        Err(n) => return Ok(n),
    };
    let comp = &mut sh.edit.comp;
    let has_spec = r.spec != CompSpec::default();
    let special = r.default || r.empty || r.initial;
    if r.remove {
        if r.names.is_empty() && !special {
            comp.specs.clear();
            comp.default = None;
            comp.empty = None;
            comp.initial = None;
        }
        if r.default {
            comp.default = None;
        }
        if r.empty {
            comp.empty = None;
        }
        if r.initial {
            comp.initial = None;
        }
        let mut status = 0;
        for n in &r.names {
            if comp.specs.remove(n).is_none() {
                err(format!(
                    "complete: {}: no completion specification",
                    lossy(n)
                ));
                status = 1;
            }
        }
        return Ok(status);
    }
    if r.print || (!has_spec && !special) {
        let mut text = String::new();
        let mut status = 0;
        if r.names.is_empty() && !special {
            if let Some(s) = &comp.default {
                text.push_str(&s.print("-D"));
                text.push('\n');
            }
            if let Some(s) = &comp.empty {
                text.push_str(&s.print("-E"));
                text.push('\n');
            }
            if let Some(s) = &comp.initial {
                text.push_str(&s.print("-I"));
                text.push('\n');
            }
            let mut names: Vec<_> = comp.specs.keys().cloned().collect();
            names.sort();
            for n in names {
                text.push_str(&comp.specs[&n].print(&shell_word(&n)));
                text.push('\n');
            }
        }
        for (flag, s) in [("-D", r.default), ("-E", r.empty), ("-I", r.initial)] {
            if s {
                let spec = match flag {
                    "-D" => &comp.default,
                    "-E" => &comp.empty,
                    _ => &comp.initial,
                };
                if let Some(sp) = spec {
                    text.push_str(&sp.print(flag));
                    text.push('\n');
                }
            }
        }
        for n in &r.names {
            match comp.specs.get(n) {
                Some(s) => {
                    text.push_str(&s.print(&shell_word(n)));
                    text.push('\n');
                }
                None => {
                    err(format!(
                        "complete: {}: no completion specification",
                        lossy(n)
                    ));
                    status = 1;
                }
            }
        }
        out(text.as_bytes());
        return Ok(status);
    }
    if r.default {
        comp.default = Some(r.spec.clone());
    }
    if r.empty {
        comp.empty = Some(r.spec.clone());
    }
    if r.initial {
        comp.initial = Some(r.spec.clone());
    }
    if r.names.is_empty() && !special {
        crate::builtins::usage(
            "complete: usage: complete [-abcdefgjksuv] [-pr] [-DEI] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [name ...]",
        );
        return Ok(2);
    }
    for n in r.names {
        comp.specs.insert(n, r.spec.clone());
    }
    Ok(0)
}

fn shell_word(n: &[u8]) -> String {
    let s = lossy(n);
    if s.bytes()
        .all(|c| c.is_ascii_alphanumeric() || b"-_./+@%:,".contains(&c))
        && !s.is_empty()
    {
        s.into_owned()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// `compgen [options] [word]`: prints the completions of `word`.
pub fn compgen(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let r = match parse_spec(sh, "compgen", a) {
        Ok(r) => r,
        Err(n) => return Ok(n),
    };
    let word = r.names.first().cloned().unwrap_or_default();
    let cx = Context {
        line: sh.vars.get(b"COMP_LINE").unwrap_or_default().to_vec(),
        word: word.clone(),
        kind: b'\t',
        ..Context::default()
    };
    let saved = sh.edit.comp.current.replace(r.spec.opts);
    let (mut matches, _) = complete::generate(sh, &r.spec, &cx);
    sh.edit.comp.current = saved;
    if matches.is_empty() {
        let o = r.spec.opts;
        if o.dirnames || o.default || o.bashdefault {
            let mut spec = CompSpec::default();
            spec.actions.push(if o.dirnames && !o.default {
                Action::Directory
            } else {
                Action::File
            });
            matches = complete::generate(sh, &spec, &cx).0;
        }
    }
    if matches.is_empty() {
        return Ok(1);
    }
    let mut text = Vec::new();
    for m in matches {
        text.extend_from_slice(&m);
        text.push(b'\n');
    }
    Ok(out(&text))
}

/// `compopt [-o option] [+o option] [-DEI] [name ...]`.
pub fn compopt(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let r = match parse_spec(sh, "compopt", a) {
        Ok(r) => r,
        Err(n) => return Ok(n),
    };
    // Which options were named, with + or -.
    let mut changes: Vec<(Vec<u8>, bool)> = Vec::new();
    let mut i = 1;
    while i < a.len() {
        let arg = &a[i];
        if (arg == b"-o" || arg == b"+o") && i + 1 < a.len() {
            changes.push((a[i + 1].clone(), arg[0] == b'-'));
            i += 2;
            continue;
        }
        if arg.starts_with(b"-o") || arg.starts_with(b"+o") {
            changes.push((arg[2..].to_vec(), arg[0] == b'-'));
        }
        i += 1;
    }
    let apply = |o: &mut CompOpts| {
        for (n, on) in &changes {
            o.set(n, *on);
        }
    };
    let comp = &mut sh.edit.comp;
    let show = |o: &CompOpts, name: &str| {
        let mut s = String::from("compopt");
        for n in CompOpts::all() {
            s.push_str(if o.get(n.as_bytes()) { " -o " } else { " +o " });
            s.push_str(n);
        }
        s.push(' ');
        s.push_str(name);
        s.push('\n');
        s
    };
    if r.names.is_empty() && !(r.default || r.empty || r.initial) {
        let Some(cur) = comp.current.as_mut() else {
            sh.error("compopt: not currently executing completion function");
            return Ok(1);
        };
        if changes.is_empty() {
            let s = show(cur, "");
            out(s.trim_end().as_bytes());
            out(b"\n");
        } else {
            apply(cur);
        }
        return Ok(0);
    }
    let mut status = 0;
    let mut text = String::new();
    for (flag, on) in [("-D", r.default), ("-E", r.empty), ("-I", r.initial)] {
        if !on {
            continue;
        }
        let slot = match flag {
            "-D" => &mut comp.default,
            "-E" => &mut comp.empty,
            _ => &mut comp.initial,
        };
        let spec = slot.get_or_insert_with(CompSpec::default);
        if changes.is_empty() {
            text.push_str(&show(&spec.opts, flag));
        } else {
            apply(&mut spec.opts);
        }
    }
    for n in &r.names {
        match comp.specs.get_mut(n) {
            Some(s) => {
                if changes.is_empty() {
                    text.push_str(&show(&s.opts, &shell_word(n)));
                } else {
                    apply(&mut s.opts);
                }
            }
            None => {
                err(format!(
                    "compopt: {}: no completion specification",
                    lossy(n)
                ));
                status = 1;
            }
        }
    }
    out(text.as_bytes());
    Ok(status)
}

// ---- bind -----------------------------------------------------------------------------

use crate::edit::inputrc::{self, Target};
use crate::edit::keymap::{self as km, Binding, Map};

/// The name `bind -v` shows for keymap `m`.
fn keymap_name(m: Map) -> &'static str {
    match m {
        Map::Emacs => "emacs",
        Map::ViInsert => "vi-insert",
        Map::ViCommand => "vi-command",
    }
}

/// Bindings of `target` to `f`, without the target's prefix.
fn keys_of(sh: &Shell, t: &Target, f: &str) -> Vec<Vec<u8>> {
    sh.edit
        .editor
        .keys
        .get(t.map)
        .keys_of(f)
        .into_iter()
        .filter_map(|k| k.strip_prefix(t.prefix.as_slice()).map(<[u8]>::to_vec))
        .filter(|k| !k.is_empty())
        .collect()
}

/// `bind -p` (`inputrc`) or `bind -P`.
fn dump_functions(sh: &Shell, t: &Target, inputrc: bool) -> String {
    let mut s = String::from("\n");
    for f in km::FUNCTIONS {
        let keys = keys_of(sh, t, f);
        if inputrc {
            if keys.is_empty() {
                s.push_str(&format!("# {f} (not bound)\n"));
            }
            for k in &keys {
                s.push_str(&format!("\"{}\": {f}\n", km::keyseq_text(k)));
            }
        } else if keys.is_empty() {
            s.push_str(&format!("{f} is not bound to any keys\n"));
        } else {
            s.push_str(&format!("{f} can be found on {}\n", key_list(&keys)));
        }
    }
    s
}

/// Up to five keys, quoted: `"\C-a", "\eOH".` (`...` after five).
fn key_list(keys: &[Vec<u8>]) -> String {
    let mut s = String::new();
    for (j, k) in keys.iter().take(5).enumerate() {
        s.push('"');
        s.push_str(&km::keyseq_text(k));
        s.push('"');
        s.push_str(if j + 1 < keys.len() { ", " } else { "." });
    }
    if keys.len() > 5 {
        s.push_str("...");
    }
    s
}

/// `bind -v` (`inputrc`) or `bind -V`.
fn dump_variables(sh: &Shell, t: &Target, inputrc: bool) -> String {
    let ed = &sh.edit.editor;
    let mut s = String::new();
    let mut line = |name: &str, value: &str| {
        if inputrc {
            s.push_str(&format!("set {name} {value}\n"));
        } else {
            s.push_str(&format!("{name} is set to `{value}'\n"));
        }
    };
    for (k, v) in &ed.vars.bools {
        line(k, if *v { "on" } else { "off" });
    }
    for (k, v) in &ed.vars.strings {
        if *k == "isearch-terminators" && v.is_empty() {
            continue;
        }
        let v = match *k {
            "editing-mode" => {
                if ed.vi_mode {
                    "vi"
                } else {
                    "emacs"
                }
            }
            "keymap" => keymap_name(t.map),
            _ => v.as_str(),
        };
        line(k, v);
    }
    s
}

/// `bind -s` (`inputrc`) or `bind -S`.
fn dump_macros(sh: &Shell, t: &Target, inputrc: bool) -> String {
    let mut s = String::new();
    for (k, b) in &sh.edit.editor.keys.get(t.map).map {
        let Binding::Macro(m) = b else { continue };
        let Some(k) = k.strip_prefix(t.prefix.as_slice()) else {
            continue;
        };
        if inputrc {
            s.push_str(&format!(
                "\"{}\": \"{}\"\n",
                km::keyseq_text(k),
                km::macro_text(m)
            ));
        } else {
            s.push_str(&format!(
                "{} outputs {}\n",
                km::keyseq_text(k),
                String::from_utf8_lossy(m)
            ));
        }
    }
    s
}

/// What the line editor's `dump-functions` (`f`), `dump-variables`
/// (`v`), `dump-macros` (`m`) and `print-last-kbd-macro` (`k`) show.
pub fn dump(sh: &Shell, kind: u8, inputrc: bool) -> String {
    let t = Target {
        map: sh.edit.editor.mode,
        prefix: Vec::new(),
    };
    match kind {
        b'f' => dump_functions(sh, &t, inputrc),
        b'v' => dump_variables(sh, &t, inputrc),
        b'm' => dump_macros(sh, &t, inputrc),
        _ => format!("{}\n", km::macro_text(sh.edit.editor.kbd_macro())),
    }
}

/// A message from the inputrc reader, as readline words it.
fn rl_err(m: String) {
    let _ = sys::write_all(2, format!("readline: {m}\n").as_bytes());
}

/// `bind [-lpsvPSVX] [-m keymap] [-f file] [-q name] [-u name] [-r
/// keyseq] [-x keyseq:command] [keyseq:function ...]`
pub fn bind(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    const USAGE: &str = "bind: usage: bind [-lpsvPSVX] [-m keymap] [-f filename] [-q name] [-u name] [-r keyseq] [-x keyseq:shell-command] [keyseq:readline-function or readline-command]";
    if !sh.edit.editing {
        sh.error("bind: warning: line editing not enabled");
    }
    ed::load_inputrc(sh, false);
    let mut flags: Vec<u8> = Vec::new();
    let mut keymap: Option<Vec<u8>> = None;
    let mut files = Vec::new();
    let mut query = Vec::new();
    let mut unbind = Vec::new();
    let mut remove = Vec::new();
    let mut execs = Vec::new();
    let mut i = 1;
    while i < a.len() {
        let arg = &a[i];
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' {
            break;
        }
        let mut k = 1;
        while k < arg.len() {
            let c = arg[k];
            k += 1;
            match c {
                b'l' | b'p' | b's' | b'v' | b'P' | b'S' | b'V' | b'X' => flags.push(c),
                b'm' | b'f' | b'q' | b'u' | b'r' | b'x' => {
                    let v = if k < arg.len() {
                        let v = arg[k..].to_vec();
                        k = arg.len();
                        v
                    } else {
                        i += 1;
                        match a.get(i) {
                            Some(v) => v.clone(),
                            None => {
                                sh.error(format!(
                                    "bind: -{}: option requires an argument",
                                    c as char
                                ));
                                crate::builtins::usage(USAGE);
                                return Ok(2);
                            }
                        }
                    };
                    match c {
                        b'm' => keymap = Some(v),
                        b'f' => files.push(v),
                        b'q' => query.push(v),
                        b'u' => unbind.push(v),
                        b'r' => remove.push(v),
                        _ => execs.push(v),
                    }
                }
                _ => {
                    sh.error(format!("bind: -{}: invalid option", c as char));
                    crate::builtins::usage(USAGE);
                    return Ok(2);
                }
            }
        }
        i += 1;
    }
    let mut target = Target::current(&sh.edit.editor);
    if sh.edit.editor.mode != Map::Emacs && sh.edit.editor.vi_mode {
        target.map = sh.edit.editor.mode;
    }
    if let Some(m) = &keymap {
        match km::keymap_by_name(m) {
            Some((map, prefix)) => {
                target = Target {
                    map,
                    prefix: prefix.to_vec(),
                }
            }
            None => {
                sh.error(format!("bind: `{}': invalid keymap name", lossy(m)));
                return Ok(1);
            }
        }
    }
    let mut status = 0;
    let mut text = String::new();
    if flags.contains(&b'l') {
        for f in km::FUNCTIONS {
            text.push_str(f);
            text.push('\n');
        }
    }
    if flags.contains(&b'v') {
        text.push_str(&dump_variables(sh, &target, true));
    }
    if flags.contains(&b'p') {
        text.push_str(&dump_functions(sh, &target, true));
    }
    if flags.contains(&b's') {
        text.push_str(&dump_macros(sh, &target, true));
    }
    if flags.contains(&b'V') {
        text.push_str(&dump_variables(sh, &target, false));
    }
    if flags.contains(&b'P') {
        text.push_str(&dump_functions(sh, &target, false));
    }
    if flags.contains(&b'S') {
        text.push_str(&dump_macros(sh, &target, false));
    }
    if flags.contains(&b'X') {
        for (k, b) in &sh.edit.editor.keys.get(target.map).map {
            if let Binding::Shell(c) = b {
                text.push_str(&format!(
                    "\"{}\" \"{}\"\n",
                    km::keyseq_text(k),
                    km::macro_text(c)
                ));
            }
        }
    }
    if !text.is_empty() && out(text.as_bytes()) != 0 {
        status = 1;
    }
    for f in &files {
        let path = crate::edit::complete::expand_path(sh, f);
        match std::fs::read(os(&path)) {
            Ok(data) => {
                let term = sh.vars.get(b"TERM").unwrap_or_default().to_vec();
                let ed = &mut sh.edit.editor;
                inputrc::parse(ed, &data, &term, &path, 0, rl_err);
                sh.opts.vi = sh.edit.editor.vi_mode;
            }
            Err(e) => {
                sh.error(format!(
                    "bind: {}: cannot read: {}",
                    lossy(f),
                    e.raw_os_error().map_or_else(
                        || e.to_string(),
                        |n| sys::strerror(sys::Error::from_raw_os_error(n))
                    )
                ));
                status = 1;
            }
        }
    }
    for q in &query {
        let Some(f) = km::function(q) else {
            sh.error(format!("bind: `{}': unknown function name", lossy(q)));
            return Ok(1);
        };
        let keys = keys_of(sh, &target, f);
        if keys.is_empty() {
            out(format!("{f} is not bound to any keys.\n").as_bytes());
            status = 1;
        } else {
            out(format!("{f} can be invoked via {}\n", key_list(&keys)).as_bytes());
        }
    }
    for u in &unbind {
        let Some(f) = km::function(u) else {
            sh.error(format!("bind: `{}': unknown function name", lossy(u)));
            return Ok(1);
        };
        let prefix = target.prefix.clone();
        sh.edit
            .editor
            .keys
            .get_mut(target.map)
            .map
            .retain(|k, b| !(k.starts_with(&prefix) && *b == Binding::Func(f)));
    }
    for r in &remove {
        let mut seq = target.prefix.clone();
        seq.extend_from_slice(&km::parse_keyseq(r));
        sh.edit.editor.keys.get_mut(target.map).unbind(&seq);
    }
    for x in &execs {
        // `"keyseq": command` (the command may be quoted).
        let x = x.trim_ascii();
        if x.first() != Some(&b'"') {
            sh.error(format!(
                "bind: {}: first non-whitespace character is not `\"'",
                lossy(x)
            ));
            status = 1;
            continue;
        }
        let mut k = 1;
        while k < x.len() && x[k] != b'"' {
            if x[k] == b'\\' {
                k += 1;
            }
            k += 1;
        }
        if k >= x.len() {
            sh.error(format!(
                "bind: {}: no closing `\"' in key binding",
                lossy(x)
            ));
            status = 1;
            continue;
        }
        let seq = km::parse_keyseq(&x[1..k]);
        let rest = x[k + 1..].trim_ascii_start();
        let Some(rest) = rest.strip_prefix(b":") else {
            sh.error(format!("bind: {}: missing colon separator", lossy(x)));
            status = 1;
            continue;
        };
        let mut cmd = rest.trim_ascii().to_vec();
        if cmd.len() >= 2 && (cmd[0] == b'"' || cmd[0] == b'\'') && cmd.last() == Some(&cmd[0]) {
            cmd = cmd[1..cmd.len() - 1].to_vec();
        }
        let mut full = target.prefix.clone();
        full.extend_from_slice(&seq);
        sh.edit
            .editor
            .keys
            .get_mut(target.map)
            .bind(&full, Binding::Shell(cmd));
    }
    for line in &a[i.min(a.len())..] {
        let ed = &mut sh.edit.editor;
        if let Err(e) = inputrc::apply_line(ed, &mut target, line) {
            rl_err(e);
        }
        sh.opts.vi = sh.edit.editor.vi_mode;
    }
    Ok(status)
}
