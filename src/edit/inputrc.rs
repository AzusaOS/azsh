//! The inputrc file (`$INPUTRC`, `~/.inputrc`, `/etc/inputrc`), and the
//! lines `bind` takes in the same syntax: `set name value`, key
//! bindings (`"\C-x\C-r": re-read-init-file`, `Control-u: kill-line`,
//! `"\ep": "macro text"`), and the `$if`/`$else`/`$endif`/`$include`
//! directives.

use super::editor::Editor;
use super::keymap::{self, Binding, Map, keymap_by_name, parse_keyname};

/// The readline version `$if version` compares with.
const VERSION: (u32, u32) = (8, 3);

/// Where bindings go: a keymap and the prefix of its sequences.
#[derive(Clone, Debug)]
pub struct Target {
    /// The keymap.
    pub map: Map,
    /// Bound sequences start with this (`emacs-meta`, `emacs-ctlx`).
    pub prefix: Vec<u8>,
}

impl Target {
    /// The keymap lines are bound in by default: the one of the editing
    /// mode (vi insert mode for vi).
    pub fn current(ed: &Editor) -> Target {
        Target {
            map: if ed.vi_mode {
                Map::ViInsert
            } else {
                Map::Emacs
            },
            prefix: Vec::new(),
        }
    }
}

/// The text of a quoted string starting at `s[0]` (a `"` or `'`), up to
/// its closing quote: (the text, escapes kept, and the rest after it).
fn quoted(s: &[u8]) -> (&[u8], &[u8]) {
    let q = s[0];
    let mut i = 1;
    while i < s.len() && s[i] != q {
        if s[i] == b'\\' {
            i += 1;
        }
        i += 1;
    }
    let end = i.min(s.len());
    (&s[1..end], &s[(end + 1).min(s.len())..])
}

/// Applies one line of inputrc syntax (not a `$` directive) to the
/// editor, binding in `target`.
pub fn apply_line(ed: &mut Editor, target: &mut Target, line: &[u8]) -> Result<(), String> {
    let line = line.trim_ascii();
    if line.is_empty() || line.starts_with(b"#") {
        return Ok(());
    }
    let lossy = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    if line.len() > 4 && line[..4].eq_ignore_ascii_case(b"set ")
        || line.eq_ignore_ascii_case(b"set")
    {
        let rest = line[3..].trim_ascii_start();
        let end = rest
            .iter()
            .position(u8::is_ascii_whitespace)
            .unwrap_or(rest.len());
        let name = lossy(&rest[..end]);
        let value = rest[end..].trim_ascii();
        // Boolean values are one word; the others run to the end.
        let value = lossy(value);
        let first = value.split_whitespace().next().unwrap_or("").to_string();
        match name.to_ascii_lowercase().as_str() {
            "editing-mode" => {
                match first.as_str() {
                    "vi" => {
                        ed.vi_mode = true;
                        target.map = Map::ViInsert;
                    }
                    "emacs" => {
                        ed.vi_mode = false;
                        target.map = Map::Emacs;
                    }
                    _ => {}
                }
                target.prefix.clear();
                ed.vars.set("editing-mode", &first);
                return Ok(());
            }
            "keymap" => {
                return match keymap_by_name(first.as_bytes()) {
                    Some((m, p)) => {
                        target.map = m;
                        target.prefix = p.to_vec();
                        ed.vars.set("keymap", &first);
                        Ok(())
                    }
                    None => Err(format!("{first}: unknown keymap name")),
                };
            }
            _ => {}
        }
        let is_bool = keymap::BOOL_VARS
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case(&name));
        let v = if is_bool {
            first.as_str()
        } else {
            value.as_str()
        };
        // A quoted string value loses its quotes.
        let v = v
            .strip_prefix('"')
            .and_then(|x| x.strip_suffix('"'))
            .unwrap_or(v);
        if !ed.vars.set(&name, v) {
            return Err(format!("{name}: unknown variable name"));
        }
        return Ok(());
    }
    // A binding: `"keyseq": value` or `keyname: value`.
    let (seq, rest) = if line[0] == b'"' {
        let (q, rest) = quoted(line);
        (keymap::parse_keyseq_with(q, ed.vars.meta_prefix()), rest)
    } else {
        let Some(colon) = line.iter().position(|&c| c == b':') else {
            return Err(format!("{}: no key sequence terminator", lossy(line)));
        };
        let name = line[..colon].trim_ascii();
        (parse_keyname(name), &line[colon..])
    };
    let rest = rest.trim_ascii_start();
    let Some(rest) = rest.strip_prefix(b":") else {
        return Err(format!("{}: no key sequence terminator", lossy(line)));
    };
    let value = rest.trim_ascii();
    if seq.is_empty() {
        return Ok(());
    }
    let mut full = target.prefix.clone();
    full.extend_from_slice(&seq);
    let km = ed.keys.get_mut(target.map);
    if value.first().is_some_and(|&c| c == b'"' || c == b'\'') {
        let (text, _) = quoted(value);
        let m = keymap::parse_keyseq_with(text, ed.vars.meta_prefix());
        let km = ed.keys.get_mut(target.map);
        km.bind(&full, Binding::Macro(m));
        return Ok(());
    }
    let end = value
        .iter()
        .position(u8::is_ascii_whitespace)
        .unwrap_or(value.len());
    // An unknown function name is ignored, as readline does.
    if let Some(f) = keymap::function(&value[..end]) {
        km.bind(&full, Binding::Func(f));
    }
    Ok(())
}

/// Whether a `$if` condition holds.
fn condition(ed: &Editor, cond: &[u8], term: &[u8]) -> bool {
    let c = String::from_utf8_lossy(cond).trim().to_string();
    if let Some(m) = c.strip_prefix("mode=") {
        return (m == "vi") == ed.vi_mode && (m == "vi" || m == "emacs");
    }
    if let Some(t) = c.strip_prefix("term=") {
        let term = String::from_utf8_lossy(term);
        let short = term.split('-').next().unwrap_or("");
        return t == term || t == short;
    }
    if let Some(rest) = c.strip_prefix("version") {
        let rest = rest.trim();
        let ops = ["==", "!=", "<=", ">=", "=", "<", ">"];
        let Some(op) = ops.iter().find(|o| rest.starts_with(**o)) else {
            return false;
        };
        let v = rest[op.len()..].trim();
        let mut parts = v.split('.');
        let major: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
        let minor: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
        let cmp = VERSION.cmp(&(major, minor));
        return match *op {
            "==" | "=" => cmp.is_eq(),
            "!=" => cmp.is_ne(),
            "<=" => cmp.is_le(),
            ">=" => cmp.is_ge(),
            "<" => cmp.is_lt(),
            _ => cmp.is_gt(),
        };
    }
    // `$if variable == value`
    for op in ["==", "!="] {
        if let Some((name, value)) = c.split_once(op) {
            let name = name.trim();
            let value = value.trim();
            let cur = if let Some(on) = ed.vars.bools.get(name) {
                if *on { "on" } else { "off" }.to_string()
            } else {
                ed.vars.string(name).to_string()
            };
            let eq = cur.eq_ignore_ascii_case(value);
            return if op == "==" { eq } else { !eq };
        }
    }
    // An application name: readline in azsh calls itself `bash`.
    c.eq_ignore_ascii_case("bash") || c.eq_ignore_ascii_case("azsh")
}

/// Reads the contents of an inputrc file (`path`, for messages and
/// relative `$include`s); `err` gets the messages.
pub fn parse(
    ed: &mut Editor,
    data: &[u8],
    term: &[u8],
    path: &[u8],
    depth: usize,
    mut err: impl FnMut(String),
) {
    let mut target = Target::current(ed);
    parse_into(ed, &mut target, data, term, path, depth, &mut err);
}

fn parse_into(
    ed: &mut Editor,
    target: &mut Target,
    data: &[u8],
    term: &[u8],
    path: &[u8],
    depth: usize,
    err: &mut dyn FnMut(String),
) {
    // For each open `$if`: (the lines of the enclosing part are read,
    // this part's lines are read).
    let mut stack: Vec<(bool, bool)> = Vec::new();
    let active = |stack: &[(bool, bool)]| stack.last().is_none_or(|&(outer, me)| outer && me);
    for (n, raw) in data.split(|&c| c == b'\n').enumerate() {
        let line = raw.trim_ascii();
        if line.is_empty() || line.starts_with(b"#") {
            continue;
        }
        if let Some(d) = line.strip_prefix(b"$") {
            let end = d
                .iter()
                .position(u8::is_ascii_whitespace)
                .unwrap_or(d.len());
            let (word, arg) = (&d[..end], d[end..].trim_ascii());
            match word.to_ascii_lowercase().as_slice() {
                b"if" => {
                    let on = active(&stack);
                    let c = on && condition(ed, arg, term);
                    stack.push((on, c));
                }
                b"else" => match stack.last_mut() {
                    Some(top) => top.1 = !top.1,
                    None => err(format!(
                        "{}: line {}: $else found without matching $if",
                        String::from_utf8_lossy(path),
                        n + 1
                    )),
                },
                b"endif" => {
                    if stack.pop().is_none() {
                        err(format!(
                            "{}: line {}: $endif without matching $if",
                            String::from_utf8_lossy(path),
                            n + 1
                        ));
                    }
                }
                b"include" if active(&stack) => {
                    if depth > 10 {
                        continue;
                    }
                    let mut file = arg.to_vec();
                    if let Some(rest) = file.strip_prefix(b"~/") {
                        let home = std::env::var_os("HOME").unwrap_or_default();
                        let mut h = home.as_encoded_bytes().to_vec();
                        h.push(b'/');
                        h.extend_from_slice(rest);
                        file = h;
                    } else if !file.starts_with(b"/")
                        && let Some(dir) = path.iter().rposition(|&c| c == b'/')
                    {
                        let mut f = path[..=dir].to_vec();
                        f.extend_from_slice(&file);
                        file = f;
                    }
                    let os = <std::ffi::OsStr as crate::shell::FromBytesCompat>::from_bytes_compat(
                        &file,
                    );
                    if let Ok(more) = std::fs::read(os) {
                        parse_into(ed, target, &more, term, &file, depth + 1, err);
                    }
                }
                _ => {}
            }
            continue;
        }
        if !active(&stack) {
            continue;
        }
        if let Err(e) = apply_line(ed, target, line) {
            err(format!(
                "{}: line {}: {e}",
                String::from_utf8_lossy(path),
                n + 1
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::keymap::Lookup;

    fn parsed(text: &str, term: &str) -> (Editor, Vec<String>) {
        let mut ed = Editor::default();
        let mut errs = Vec::new();
        parse(&mut ed, text.as_bytes(), term.as_bytes(), b"rc", 0, |e| {
            errs.push(e)
        });
        (ed, errs)
    }

    #[test]
    fn settings_and_bindings() {
        let (ed, errs) = parsed(
            "# comment\nset completion-ignore-case on\nset show-all-if-ambiguous On\n\
             set bell-style none\nset colored-stats on\n\
             \"\\C-xq\": kill-line\nControl-t: beginning-of-line\n\
             \"\\ep\": \"echo hi\\n\"\nMeta-Rubout: backward-kill-word\nset nosuch on\n",
            "xterm",
        );
        assert!(ed.vars.on("completion-ignore-case"));
        assert!(ed.vars.on("show-all-if-ambiguous"));
        assert!(ed.vars.on("colored-stats"));
        assert_eq!(ed.vars.string("bell-style"), "none");
        assert_eq!(
            ed.keys.emacs.lookup(b"\x18q"),
            Lookup::Exact(Binding::Func("kill-line"))
        );
        assert_eq!(
            ed.keys.emacs.lookup(b"\x14"),
            Lookup::Exact(Binding::Func("beginning-of-line"))
        );
        assert_eq!(
            ed.keys.emacs.lookup(b"\x1bp"),
            Lookup::Exact(Binding::Macro(b"echo hi\n".to_vec()))
        );
        assert_eq!(errs, vec!["rc: line 10: nosuch: unknown variable name"]);
    }

    #[test]
    fn conditionals_and_modes() {
        let (ed, _) = parsed(
            "set editing-mode vi\n$if mode=vi\nset keymap vi-command\n\"Q\": vi-append-eol\n\
             $else\n\"Q\": kill-line\n$endif\n$if term=xterm\nset keymap emacs\n\"\\C-xz\": undo\n$endif\n\
             $if Bash\n$if version >= 8.0\nset mark-directories off\n$endif\n$endif\n\
             $if nosuchapp\nset match-hidden-files off\n$endif\n",
            "xterm-256color",
        );
        assert!(ed.vi_mode);
        assert_eq!(
            ed.keys.vi_command.lookup(b"Q"),
            Lookup::Exact(Binding::Func("vi-append-eol"))
        );
        assert_eq!(
            ed.keys.emacs.lookup(b"\x18z"),
            Lookup::Exact(Binding::Func("undo"))
        );
        assert!(!ed.vars.on("mark-directories"));
        assert!(ed.vars.on("match-hidden-files"));
    }
}
