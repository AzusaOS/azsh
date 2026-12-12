//! Completion: what Tab offers, `complete`/`compgen`/`compopt` specs, and
//! the apkg-aware command list.
//!
//! The line is cut into words here (a light lexer, not the parser: the
//! line is usually incomplete), candidates come from actions (files,
//! commands, variables...), word lists, or shell functions, and the
//! editor gets back what to insert.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::parser::is_name;
use crate::shell::Shell;

/// A source of completions (`-A action`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// `alias` (`-a`)
    Alias,
    /// `arrayvar`
    ArrayVar,
    /// `binding`
    Binding,
    /// `builtin` (`-b`)
    Builtin,
    /// `command` (`-c`)
    Command,
    /// `directory` (`-d`)
    Directory,
    /// `disabled`
    Disabled,
    /// `enabled`
    Enabled,
    /// `export` (`-e`)
    Export,
    /// `file` (`-f`)
    File,
    /// `function`
    Function,
    /// `group` (`-g`)
    Group,
    /// `helptopic`
    HelpTopic,
    /// `hostname`
    Hostname,
    /// `job` (`-j`)
    Job,
    /// `keyword` (`-k`)
    Keyword,
    /// `running`
    Running,
    /// `service` (`-s`)
    Service,
    /// `setopt`
    SetOpt,
    /// `shopt`
    Shopt,
    /// `signal`
    Signal,
    /// `stopped`
    Stopped,
    /// `user` (`-u`)
    User,
    /// `variable` (`-v`)
    Variable,
}

const ACTIONS: &[(&str, Action, Option<u8>)] = &[
    ("alias", Action::Alias, Some(b'a')),
    ("arrayvar", Action::ArrayVar, None),
    ("binding", Action::Binding, None),
    ("builtin", Action::Builtin, Some(b'b')),
    ("command", Action::Command, Some(b'c')),
    ("directory", Action::Directory, Some(b'd')),
    ("disabled", Action::Disabled, None),
    ("enabled", Action::Enabled, None),
    ("export", Action::Export, Some(b'e')),
    ("file", Action::File, Some(b'f')),
    ("function", Action::Function, None),
    ("group", Action::Group, Some(b'g')),
    ("helptopic", Action::HelpTopic, None),
    ("hostname", Action::Hostname, None),
    ("job", Action::Job, Some(b'j')),
    ("keyword", Action::Keyword, Some(b'k')),
    ("running", Action::Running, None),
    ("service", Action::Service, Some(b's')),
    ("setopt", Action::SetOpt, None),
    ("shopt", Action::Shopt, None),
    ("signal", Action::Signal, None),
    ("stopped", Action::Stopped, None),
    ("user", Action::User, Some(b'u')),
    ("variable", Action::Variable, Some(b'v')),
];

impl Action {
    /// The action named `n` (`-A n`).
    pub fn from_name(n: &[u8]) -> Option<Action> {
        ACTIONS.iter().find(|a| a.0.as_bytes() == n).map(|a| a.1)
    }

    /// The action of a one-letter option (`-c`).
    pub fn from_flag(c: u8) -> Option<Action> {
        ACTIONS.iter().find(|a| a.2 == Some(c)).map(|a| a.1)
    }

    fn describe(self) -> String {
        let a = ACTIONS.iter().find(|a| a.1 == self).expect("listed");
        match a.2 {
            Some(c) => format!("-{}", c as char),
            None => format!("-A {}", a.0),
        }
    }
}

/// `-o` options of a completion spec.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompOpts {
    /// `bashdefault`
    pub bashdefault: bool,
    /// `default`
    pub default: bool,
    /// `dirnames`
    pub dirnames: bool,
    /// `filenames`
    pub filenames: bool,
    /// `fullquote`: quote every character that needs it, not only
    /// those of the completed part.
    pub fullquote: bool,
    /// `noquote`
    pub noquote: bool,
    /// `nosort`
    pub nosort: bool,
    /// `nospace`
    pub nospace: bool,
    /// `plusdirs`
    pub plusdirs: bool,
}

const OPT_NAMES: &[&str] = &[
    "bashdefault",
    "default",
    "dirnames",
    "filenames",
    "fullquote",
    "noquote",
    "nosort",
    "nospace",
    "plusdirs",
];

impl CompOpts {
    fn field(&mut self, name: &[u8]) -> Option<&mut bool> {
        Some(match name {
            b"bashdefault" => &mut self.bashdefault,
            b"default" => &mut self.default,
            b"dirnames" => &mut self.dirnames,
            b"filenames" => &mut self.filenames,
            b"fullquote" => &mut self.fullquote,
            b"noquote" => &mut self.noquote,
            b"nosort" => &mut self.nosort,
            b"nospace" => &mut self.nospace,
            b"plusdirs" => &mut self.plusdirs,
            _ => return None,
        })
    }

    /// Turns option `name` on or off; `false` if there is no such option.
    pub fn set(&mut self, name: &[u8], on: bool) -> bool {
        match self.field(name) {
            Some(f) => {
                *f = on;
                true
            }
            None => false,
        }
    }

    /// Whether option `name` is on.
    pub fn get(&self, name: &[u8]) -> bool {
        let mut c = *self;
        c.field(name).is_some_and(|f| *f)
    }

    /// The names of the options that are on.
    pub fn on(&self) -> Vec<&'static str> {
        OPT_NAMES
            .iter()
            .copied()
            .filter(|n| self.get(n.as_bytes()))
            .collect()
    }

    /// Every option name.
    pub fn all() -> &'static [&'static str] {
        OPT_NAMES
    }
}

/// A completion spec, as `complete` sets it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompSpec {
    /// `-A`, `-a`, `-b`...
    pub actions: Vec<Action>,
    /// `-W wordlist`
    pub wordlist: Option<Vec<u8>>,
    /// `-F function`
    pub function: Option<Vec<u8>>,
    /// `-C command`
    pub command: Option<Vec<u8>>,
    /// `-G globpat`
    pub glob: Option<Vec<u8>>,
    /// `-X filterpat`
    pub filter: Option<Vec<u8>>,
    /// `-P prefix`
    pub prefix: Option<Vec<u8>>,
    /// `-S suffix`
    pub suffix: Option<Vec<u8>>,
    /// `-o` options.
    pub opts: CompOpts,
}

/// `s` in single quotes, as bash's `sh_single_quote`.
fn single_quote(s: &[u8]) -> String {
    format!("'{}'", String::from_utf8_lossy(s).replace('\'', "'\\''"))
}

/// The actions with a one-letter option, in the order `complete -p`
/// shows them, then the others.
const PRINT_ORDER: &[Action] = &[
    Action::Alias,
    Action::Builtin,
    Action::Command,
    Action::Directory,
    Action::Export,
    Action::File,
    Action::Group,
    Action::Job,
    Action::Keyword,
    Action::Service,
    Action::User,
    Action::Variable,
    Action::ArrayVar,
    Action::Binding,
    Action::Disabled,
    Action::Enabled,
    Action::Function,
    Action::HelpTopic,
    Action::Hostname,
    Action::Running,
    Action::SetOpt,
    Action::Shopt,
    Action::Signal,
    Action::Stopped,
];

impl CompSpec {
    /// The `complete` command that makes this spec, for `complete -p`
    /// (in bash's order: options, actions, then `-G -W -P -S -X -C -F`;
    /// arguments in single quotes but the function name).
    pub fn print(&self, target: &str) -> String {
        let mut s = String::from("complete");
        for o in self.opts.on() {
            s.push_str(" -o ");
            s.push_str(o);
        }
        for a in PRINT_ORDER {
            if self.actions.contains(a) {
                s.push(' ');
                s.push_str(&a.describe());
            }
        }
        for (flag, v) in [
            ("-G", &self.glob),
            ("-W", &self.wordlist),
            ("-P", &self.prefix),
            ("-S", &self.suffix),
            ("-X", &self.filter),
            ("-C", &self.command),
        ] {
            if let Some(v) = v {
                s.push_str(&format!(" {flag} {}", single_quote(v)));
            }
        }
        if let Some(f) = &self.function {
            s.push_str(&format!(" -F {}", String::from_utf8_lossy(f)));
        }
        s.push(' ');
        s.push_str(target);
        s
    }
}

/// The order bash keeps completion specs in: its hash table (FNV-1
/// hashes, 512 buckets growing fourfold past two entries a bucket, new
/// entries first in their bucket), which `complete -p` walks.
#[derive(Clone, Debug, Default)]
pub struct SpecOrder {
    buckets: Vec<Vec<(u32, Vec<u8>)>>,
    count: usize,
}

/// bash's `hash_string`.
fn bash_hash(s: &[u8]) -> u32 {
    let mut i: u32 = 2_166_136_261;
    for &c in s {
        i = i
            .wrapping_add(i << 1)
            .wrapping_add(i << 4)
            .wrapping_add(i << 7)
            .wrapping_add(i << 8)
            .wrapping_add(i << 24);
        i ^= u32::from(c);
    }
    i
}

impl SpecOrder {
    /// Whether the table exists (a spec was ever defined).
    pub fn created(&self) -> bool {
        !self.buckets.is_empty()
    }

    /// Adds `name`, if it is not there.
    pub fn insert(&mut self, name: &[u8]) {
        if self.buckets.is_empty() {
            self.buckets = vec![Vec::new(); 512];
        }
        if self.buckets.iter().flatten().any(|(_, n)| n == name) {
            return;
        }
        if self.count >= self.buckets.len() * 2 {
            let old = std::mem::take(&mut self.buckets);
            self.buckets = vec![Vec::new(); old.len() * 4];
            let mask = self.buckets.len() - 1;
            for (h, n) in old.into_iter().flatten() {
                self.buckets[h as usize & mask].insert(0, (h, n));
            }
        }
        let h = bash_hash(name);
        let mask = self.buckets.len() - 1;
        self.buckets[h as usize & mask].insert(0, (h, name.to_vec()));
        self.count += 1;
    }

    /// Removes `name`.
    pub fn remove(&mut self, name: &[u8]) {
        for b in &mut self.buckets {
            if let Some(i) = b.iter().position(|(_, n)| n == name) {
                b.remove(i);
                self.count -= 1;
                return;
            }
        }
    }

    /// Removes every name (the table stays).
    pub fn clear(&mut self) {
        for b in &mut self.buckets {
            b.clear();
        }
        self.count = 0;
    }

    /// The names, in the table's order.
    pub fn names(&self) -> Vec<Vec<u8>> {
        self.buckets
            .iter()
            .flatten()
            .map(|(_, n)| n.clone())
            .collect()
    }
}

/// The names bash files the `-D`, `-E` and `-I` specs under.
pub const DEFAULT_KEY: &[u8] = b"_DefaultCmD_";
/// See [`DEFAULT_KEY`].
pub const EMPTY_KEY: &[u8] = b"_EmptycmD_";
/// See [`DEFAULT_KEY`].
pub const INITIAL_KEY: &[u8] = b"_InitialWorD_";

/// How long an apkg listing is reused.
const APKG_CACHE_TTL: Duration = Duration::from_secs(30);

/// An apkg listing: when it was asked, for which start, and the names.
type ApkgListing = (Instant, Vec<u8>, Vec<Vec<u8>>);

/// Completion state kept by the shell.
#[derive(Debug, Default)]
pub struct CompState {
    /// Specs by command name.
    pub specs: HashMap<Vec<u8>, CompSpec>,
    /// `complete -D`
    pub default: Option<CompSpec>,
    /// `complete -E`
    pub empty: Option<CompSpec>,
    /// `complete -I`
    pub initial: Option<CompSpec>,
    /// Options of the completion being computed (`compopt` without a
    /// name changes them).
    pub current: Option<CompOpts>,
    /// The order of the specs, `-D`/`-E`/`-I` included.
    pub order: SpecOrder,
    /// apkg listings: for a `@/` directory, when it was asked, the typed
    /// start it was asked for, and the names.
    apkg_cache: HashMap<Vec<u8>, ApkgListing>,
}

// ---- words of the line ------------------------------------------------------

/// The command being completed, cut into words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Words {
    /// Words of the current simple command, as typed.
    pub words: Vec<Vec<u8>>,
    /// Index of the word with the cursor.
    pub cword: usize,
    /// Where that word starts in the line.
    pub start: usize,
    /// Index of the command name, if the cursor is past it or on it.
    pub cmd: Option<usize>,
    /// The word before the cursor's word is a redirection operator.
    pub redirect: bool,
}

/// The reserved words, in bash's order (`compgen -k`).
const KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "case", "esac", "for", "select", "while", "until", "do",
    "done", "in", "function", "time", "{", "}", "!", "[[", "]]", "coproc",
];

/// The help topics that are not builtins (bash's `help` has them).
const KEYWORD_TOPICS: &[&str] = &[
    "!",
    "%",
    "(( ... ))",
    "[[ ... ]]",
    "case",
    "coproc",
    "for",
    "for ((",
    "function",
    "if",
    "select",
    "time",
    "until",
    "variables",
    "while",
    "{ ... }",
];

/// Words after which a command name comes.
/// Whether a word before the cursor's makes it a command name: `{`
/// only, as bash (whose command position is after `;|&{(` and
/// assignments; not after other keywords).
fn starts_command(w: &[u8]) -> bool {
    w == b"{"
}

fn is_assignment(w: &[u8]) -> bool {
    match w.iter().position(|&c| c == b'=') {
        Some(p) => {
            let name = w[..p].strip_suffix(b"+").unwrap_or(&w[..p]);
            is_name(name)
        }
        None => false,
    }
}

fn is_redir_op(w: &[u8]) -> bool {
    !w.is_empty()
        && w.iter()
            .all(|&c| b"<>&|".contains(&c) || c.is_ascii_digit())
        && w.iter().any(|&c| c == b'<' || c == b'>')
}

/// Token spans `(start, end)` of a line.
type Tokens = Vec<(usize, usize)>;

/// Cuts `line` into the words of the simple command around `point`.
pub fn words(line: &[u8], point: usize) -> Words {
    let point = point.min(line.len());
    // Tokens (start, end); a separator before the point starts a new
    // command, one after it ends the current one.
    let mut toks: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    let mut quote: Option<u8> = None;
    let mut tok_start: Option<usize> = None;
    let mut depth = 0usize;
    let mut stop = false;
    // The tokens of the commands around an open `$(` or backquote, the
    // start of the word it is in, and what closes it.
    let mut outer: Vec<(Tokens, usize, u8)> = Vec::new();
    while i < line.len() && !stop {
        let c = line[i];
        if let Some(q) = quote {
            if c == b'\\' && q == b'"' {
                i += 2;
                continue;
            }
            if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match c {
            b'\\' => {
                tok_start.get_or_insert(i);
                i += 2;
                continue;
            }
            b'\'' | b'"' => {
                tok_start.get_or_insert(i);
                quote = Some(c);
            }
            b'$' if line.get(i + 1) == Some(&b'(') => {
                // `$(`: a new command starts inside; once closed, the
                // substitution is part of a word of the outer command.
                if i + 2 <= point {
                    let start = tok_start.take().unwrap_or(i);
                    outer.push((std::mem::take(&mut toks), start, b')'));
                    depth += 1;
                } else {
                    if let Some(s) = tok_start.take() {
                        toks.push((s, i));
                    }
                    stop = true;
                }
                i += 2;
                continue;
            }
            b')' | b'`' if i < point && outer.last().is_some_and(|o| o.2 == c) => {
                let (t, start, _) = outer.pop().unwrap_or_default();
                toks = t;
                tok_start = Some(start);
                if c == b')' {
                    depth -= 1;
                }
                i += 1;
                continue;
            }
            b'`' if i < point => {
                let start = tok_start.take().unwrap_or(i);
                outer.push((std::mem::take(&mut toks), start, b'`'));
                i += 1;
                continue;
            }
            b' ' | b'\t' => {
                if let Some(s) = tok_start.take() {
                    toks.push((s, i));
                }
            }
            b';' | b'&' | b'|' | b'(' | b')' | b'\n' | b'`' => {
                if let Some(s) = tok_start.take() {
                    toks.push((s, i));
                }
                // `>&`, `&>`, `>|` are redirections, not separators.
                let redir = (c == b'&' && (line.get(i + 1) == Some(&b'>')))
                    || ((c == b'&' || c == b'|') && i > 0 && line[i - 1] == b'>');
                if redir {
                    if let Some((s, e)) = toks.last_mut()
                        && *e == i
                        && is_redir_op(&line[*s..*e])
                    {
                        *e = i + 1;
                    } else {
                        toks.push((i, i + 1));
                    }
                    i += 1;
                    continue;
                }
                if c == b')' && depth > 0 && i >= point {
                    stop = true;
                    continue;
                }
                if i < point {
                    toks.clear();
                } else {
                    stop = true;
                }
            }
            b'<' | b'>' => {
                // An operator is a word of its own (digits before it
                // stay with it: `2>`).
                let s = match tok_start.take() {
                    Some(s) if line[s..i].iter().all(u8::is_ascii_digit) => s,
                    Some(s) => {
                        toks.push((s, i));
                        i
                    }
                    None => i,
                };
                let mut e = i + 1;
                while e < line.len() && b"<>".contains(&line[e]) {
                    e += 1;
                }
                toks.push((s, e));
                i = e;
                continue;
            }
            _ => {
                tok_start.get_or_insert(i);
            }
        }
        i += 1;
    }
    if !stop && let Some(s) = tok_start.take() {
        toks.push((s, line.len()));
    }
    // The word with the cursor: one that contains it (or ends at it), or
    // a new empty word.
    let idx = toks.iter().position(|&(s, e)| s <= point && point <= e);
    let (cword, start) = match idx {
        Some(k) if !is_redir_op(&line[toks[k].0..toks[k].1]) || toks[k].1 != point => {
            (k, toks[k].0)
        }
        _ => {
            let k = toks
                .iter()
                .position(|&(s, _)| s >= point)
                .unwrap_or(toks.len());
            toks.insert(k, (point, point));
            (k, point)
        }
    };
    let words: Vec<Vec<u8>> = toks.iter().map(|&(s, e)| line[s..e].to_vec()).collect();
    // The command name: the first word that is not an assignment, a
    // keyword before a command, or part of a redirection.
    let mut cmd = None;
    let mut k = 0;
    let mut after_redir = false;
    while k < words.len() {
        let w = &words[k];
        if is_redir_op(w) {
            k += 2;
            after_redir = true;
            continue;
        }
        if k == cword {
            // After a redirection, bash does not complete a command
            // name.
            cmd = (!after_redir).then_some(k);
            break;
        }
        if is_assignment(w) || starts_command(w) {
            k += 1;
            continue;
        }
        cmd = Some(k);
        break;
    }
    let redirect = cword > 0 && is_redir_op(&words[cword - 1]);
    Words {
        words,
        cword,
        start,
        cmd,
        redirect,
    }
}

/// Removes the quoting of a word as typed. Returns the text, and the
/// quote left open at its end.
pub fn dequote(w: &[u8]) -> (Vec<u8>, Option<u8>) {
    let mut out = Vec::new();
    let mut q: Option<u8> = None;
    let mut i = 0;
    while i < w.len() {
        let c = w[i];
        match q {
            Some(b'\'') => {
                if c == b'\'' {
                    q = None;
                } else {
                    out.push(c);
                }
            }
            Some(_) => {
                if c == b'"' {
                    q = None;
                } else if c == b'\\' && i + 1 < w.len() && b"\"\\$`".contains(&w[i + 1]) {
                    out.push(w[i + 1]);
                    i += 1;
                } else {
                    out.push(c);
                }
            }
            None => match c {
                b'\'' | b'"' => q = Some(c),
                b'\\' if i + 1 < w.len() => {
                    out.push(w[i + 1]);
                    i += 1;
                }
                _ => out.push(c),
            },
        }
        i += 1;
    }
    (out, q)
}

/// Quotes a completed name for insertion after an opening quote `q` (or
/// with backslashes when there is none).
pub fn quote(s: &[u8], q: Option<u8>) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, &c) in s.iter().enumerate() {
        match q {
            Some(b'\'') => {
                if c == b'\'' {
                    out.extend_from_slice(b"'\\''");
                } else {
                    out.push(c);
                }
            }
            Some(_) => {
                if b"\"\\$`".contains(&c) {
                    out.push(b'\\');
                }
                out.push(c);
            }
            None => {
                let special =
                    b" \t\n\"'\\$`<>|;&()*?[]#=!{},^".contains(&c) || (c == b'~' && i == 0);
                if special {
                    out.push(b'\\');
                }
                out.push(c);
            }
        }
    }
    out
}

// ---- generating candidates --------------------------------------------------

fn home_of(user: &[u8]) -> Option<Vec<u8>> {
    let passwd = std::fs::read("/etc/passwd").ok()?;
    passwd.split(|&b| b == b'\n').find_map(|line| {
        let f: Vec<&[u8]> = line.split(|&b| b == b':').collect();
        (f.len() >= 6 && f[0] == user).then(|| f[5].to_vec())
    })
}

/// Tilde and `$VAR`/`${VAR}` expansion of a typed (dequoted) path, for
/// reading directories. Command substitutions are never run.
pub fn expand_path(sh: &Shell, s: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    if s.first() == Some(&b'~') {
        let end = s.iter().position(|&c| c == b'/').unwrap_or(s.len());
        let user = &s[1..end];
        let home = if user.is_empty() {
            sh.vars.get(b"HOME").map(<[u8]>::to_vec)
        } else {
            home_of(user)
        };
        if let Some(h) = home {
            out.extend_from_slice(&h);
            i = end;
        }
    }
    while i < s.len() {
        if s[i] == b'$' {
            let (name, next) = if s.get(i + 1) == Some(&b'{') {
                match s[i + 2..].iter().position(|&c| c == b'}') {
                    Some(p) => (&s[i + 2..i + 2 + p], i + 3 + p),
                    None => (&s[i + 2..], s.len()),
                }
            } else {
                let mut e = i + 1;
                while e < s.len() && (s[e].is_ascii_alphanumeric() || s[e] == b'_') {
                    e += 1;
                }
                (&s[i + 1..e], e)
            };
            if !name.is_empty() && is_name(name) {
                out.extend_from_slice(sh.vars.get(name).unwrap_or_default());
                i = next;
                continue;
            }
        }
        out.push(s[i]);
        i += 1;
    }
    out
}

fn read_dir_names(dir: &[u8]) -> Vec<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    let path = if dir.is_empty() { &b"."[..] } else { dir };
    let Ok(rd) = std::fs::read_dir(std::ffi::OsStr::from_bytes(path)) else {
        return Vec::new();
    };
    rd.filter_map(|e| e.ok())
        .map(|e| e.file_name().as_bytes().to_vec())
        .collect()
}

/// bash's `spdist`: 0 for the same names, 1 for two characters
/// swapped, 2 for one wrong, added or missing, 3 otherwise.
fn spdist(cur: &[u8], new: &[u8]) -> u8 {
    let n = cur.iter().zip(new).take_while(|(a, b)| a == b).count();
    let (cur, new) = (&cur[n..], &new[n..]);
    if cur.is_empty() && new.is_empty() {
        return 0;
    }
    if !cur.is_empty() {
        if !new.is_empty() {
            if cur.len() > 1
                && new.len() > 1
                && cur[0] == new[1]
                && cur[1] == new[0]
                && cur[2..] == new[2..]
            {
                return 1;
            }
            if cur[1..] == new[1..] {
                return 2;
            }
        }
        if cur[1..] == *new {
            return 2;
        }
    }
    if !new.is_empty() && *cur == new[1..] {
        return 2;
    }
    3
}

/// bash's `dirspell`: `path` with each component replaced by the
/// closest name in its directory (`spname`); `None` when one has none
/// close enough.
pub fn dirspell(path: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut i = 0;
    loop {
        while i < path.len() && path[i] == b'/' {
            out.push(b'/');
            i += 1;
        }
        if i >= path.len() {
            // `.` is rarely the right thing.
            if path.len() == 1 && out.len() == 1 && path[0] != b'.' && out[0] == b'.' {
                return None;
            }
            return Some(out);
        }
        let e = path[i..]
            .iter()
            .position(|&c| c == b'/')
            .map_or(path.len(), |p| i + p);
        let guess = &path[i..e];
        i = e;
        let dir: &[u8] = if out.is_empty() { b"." } else { &out };
        // In directory order, `.` and `..` first; a later name as close
        // wins, as in bash.
        let mut names = vec![b".".to_vec(), b"..".to_vec()];
        if oscall::fs::metadata(dir).is_ok_and(|m| m.is_dir()) {
            names.extend(read_dir_names(dir));
        }
        let mut best: Option<Vec<u8>> = None;
        let mut dist = 3;
        for n in names {
            let x = spdist(&n, guess);
            if x <= dist && x != 3 {
                best = Some(n);
                dist = x;
                if dist == 0 {
                    break;
                }
            }
        }
        match best {
            Some(b) if b != b"." && dist < 3 => out.extend_from_slice(&b),
            _ => return None,
        }
    }
}

fn is_dir(path: &[u8]) -> bool {
    oscall::fs::metadata(path).is_ok_and(|m| m.is_dir())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileKind {
    All,
    Dirs,
    /// Executables and directories (a command typed with a `/`).
    Exec,
}

/// `completion-ignore-case` (inputrc).
fn ignore_case(sh: &Shell) -> bool {
    sh.edit.editor.vars.on("completion-ignore-case")
}

/// Whether `name` starts with `prefix` (case aside with `ci`).
/// With `map` (`completion-map-case`), `-` and `_` are alike too.
fn starts_mapped(name: &[u8], prefix: &[u8], ci: bool, map: bool) -> bool {
    if !ci {
        return name.starts_with(prefix);
    }
    name.len() >= prefix.len()
        && name.iter().zip(prefix).all(|(a, b)| {
            a.eq_ignore_ascii_case(b) || (map && b"-_".contains(a) && b"-_".contains(b))
        })
}

/// File names starting with `word`, as typed (`~/` and `$HOME/` are kept).
fn files(sh: &Shell, word: &[u8], kind: FileKind) -> Vec<Vec<u8>> {
    let ci = ignore_case(sh);
    let map = ci && sh.edit.editor.vars.on("completion-map-case");
    let (dir, base) = match word.iter().rposition(|&c| c == b'/') {
        Some(p) => (&word[..=p], &word[p + 1..]),
        None => (&word[..0], word),
    };
    let real = expand_path(sh, dir);
    let hidden = sh.edit.editor.vars.on("match-hidden-files");
    let mut out = Vec::new();
    let mut names = read_dir_names(&real);
    if base.starts_with(b".") {
        names.push(b".".to_vec());
        names.push(b"..".to_vec());
    }
    for name in names {
        // As readline: `.` and `..` only for a word that starts with a
        // dot; other hidden files also for an empty one
        // (`match-hidden-files`).
        if !starts_mapped(&name, base, ci, map)
            || ((name == b"." || name == b"..") && base.is_empty())
        {
            continue;
        }
        if name.starts_with(b".") && base.is_empty() && !hidden {
            continue;
        }
        let mut full = real.clone();
        full.extend_from_slice(&name);
        let keep = match kind {
            FileKind::All => true,
            FileKind::Dirs => is_dir(&full),
            FileKind::Exec => is_dir(&full) || crate::sys::is_executable(&full),
        };
        if keep {
            let mut c = dir.to_vec();
            c.extend_from_slice(&name);
            out.push(c);
        }
    }
    out
}

fn lines_field(path: &str, field: usize) -> Vec<Vec<u8>> {
    let data = std::fs::read(path).unwrap_or_default();
    data.split(|&b| b == b'\n')
        .filter(|l| !l.is_empty() && !l.starts_with(b"#"))
        .filter_map(|l| l.split(|&b| b == b':').nth(field).map(<[u8]>::to_vec))
        .collect()
}

fn hostnames(sh: &Shell) -> Vec<Vec<u8>> {
    let file = sh.vars.get(b"HOSTFILE").map_or_else(
        || "/etc/hosts".to_string(),
        |f| String::from_utf8_lossy(f).into_owned(),
    );
    let data = std::fs::read(file).unwrap_or_default();
    let mut out = Vec::new();
    for l in data.split(|&b| b == b'\n') {
        let l = l.split(|&b| b == b'#').next().unwrap_or_default();
        out.extend(
            l.split(|c| c.is_ascii_whitespace())
                .filter(|w| !w.is_empty())
                .skip(1)
                .map(<[u8]>::to_vec),
        );
    }
    out
}

const SIGNALS: &[&str] = &[
    "SIGHUP",
    "SIGINT",
    "SIGQUIT",
    "SIGILL",
    "SIGTRAP",
    "SIGABRT",
    "SIGBUS",
    "SIGFPE",
    "SIGKILL",
    "SIGUSR1",
    "SIGSEGV",
    "SIGUSR2",
    "SIGPIPE",
    "SIGALRM",
    "SIGTERM",
    "SIGSTKFLT",
    "SIGCHLD",
    "SIGCONT",
    "SIGSTOP",
    "SIGTSTP",
    "SIGTTIN",
    "SIGTTOU",
    "SIGURG",
    "SIGXCPU",
    "SIGXFSZ",
    "SIGVTALRM",
    "SIGPROF",
    "SIGWINCH",
    "SIGIO",
    "SIGPWR",
    "SIGSYS",
];

const SET_OPTS: &[&str] = &[
    "allexport",
    "braceexpand",
    "emacs",
    "errexit",
    "errtrace",
    "functrace",
    "hashall",
    "histexpand",
    "history",
    "ignoreeof",
    "interactive-comments",
    "keyword",
    "monitor",
    "noclobber",
    "noexec",
    "noglob",
    "nolog",
    "notify",
    "nounset",
    "onecmd",
    "physical",
    "pipefail",
    "posix",
    "privileged",
    "verbose",
    "vi",
    "xtrace",
];

fn strs(list: &[&str]) -> Vec<Vec<u8>> {
    list.iter().map(|s| s.as_bytes().to_vec()).collect()
}

/// Commands named in `@/dir` entries of `PATH`, asked to apkg (and kept
/// for a while: a listing that started with a shorter prefix is
/// filtered rather than asked again).
fn apkg_commands(sh: &mut Shell, dir: &[u8], word: &[u8]) -> Vec<Vec<u8>> {
    let now = Instant::now();
    if let Some((t, start, names)) = sh.edit.comp.apkg_cache.get(dir)
        && now.duration_since(*t) < APKG_CACHE_TTL
        && word.starts_with(start)
    {
        return names
            .iter()
            .filter(|n| n.starts_with(word))
            .cloned()
            .collect();
    }
    let Some(mount) = sh.resolver.mount() else {
        return Vec::new();
    };
    let names = mount.commands(dir, word);
    sh.edit
        .comp
        .apkg_cache
        .insert(dir.to_vec(), (now, word.to_vec(), names.clone()));
    names
}

/// Command names starting with `word`: functions, builtins, keywords,
/// applets, then `PATH` (asking apkg for `@/` entries).
pub fn commands(sh: &mut Shell, word: &[u8]) -> Vec<Vec<u8>> {
    commands_from(sh, word, &mut apkg_commands)
}

/// What lists the commands of an `@/` directory of `PATH` (its name
/// without `@/`) that start with a word.
type ApkgLister<'a> = &'a mut dyn FnMut(&mut Shell, &[u8], &[u8]) -> Vec<Vec<u8>>;

/// [`commands`], with `apkg` listing the `@/` directories.
fn commands_from(sh: &mut Shell, word: &[u8], apkg: ApkgLister) -> Vec<Vec<u8>> {
    if word.contains(&b'/') {
        return files(sh, word, FileKind::Exec);
    }
    let mut out: Vec<Vec<u8>> = sh
        .misc
        .aliases
        .keys()
        .filter(|k| k.starts_with(word))
        .map(|k| k.to_vec())
        .collect();
    out.sort();
    // As bash: aliases, reserved words, functions, builtins, `PATH`.
    let words = |list: &[&str]| -> Vec<Vec<u8>> {
        list.iter()
            .filter(|n| n.as_bytes().starts_with(word))
            .map(|n| n.as_bytes().to_vec())
            .collect()
    };
    out.extend(words(KEYWORDS));
    let mut funcs: Vec<Vec<u8>> = sh
        .funcs
        .keys()
        .filter(|k| k.starts_with(word))
        .cloned()
        .collect();
    funcs.sort();
    out.extend(funcs);
    out.extend(words(crate::builtins::NAMES));
    let path = sh
        .vars
        .get(b"PATH")
        .unwrap_or(crate::path::DEFAULT_PATH)
        .to_vec();
    for dir in path.split(|&b| b == b':') {
        if let Some(sub) = dir.strip_prefix(b"@/") {
            out.extend(apkg(sh, sub, word));
            continue;
        }
        for name in read_dir_names(dir) {
            if !name.starts_with(word) {
                continue;
            }
            let mut full = if dir.is_empty() {
                b".".to_vec()
            } else {
                dir.to_vec()
            };
            full.push(b'/');
            full.extend_from_slice(&name);
            if crate::sys::is_executable(&full) {
                out.push(name);
            }
        }
    }
    // The fallback applets last, but those found some other way: one
    // name once, as Tab lists it.
    let applets: Vec<Vec<u8>> = crate::applets::names()
        .filter(|n| n.as_bytes().starts_with(word))
        .map(|n| n.as_bytes().to_vec())
        .filter(|n| !out.contains(n))
        .collect();
    out.extend(applets);
    out
}

/// Candidates from one action.
fn action(sh: &mut Shell, a: Action, word: &[u8]) -> Vec<Vec<u8>> {
    let all = match a {
        Action::File => return files(sh, word, FileKind::All),
        Action::Directory => return files(sh, word, FileKind::Dirs),
        Action::Command => return commands(sh, word),
        Action::Alias => sh.misc.aliases.keys().cloned().collect(),
        Action::ArrayVar => sh
            .vars
            .iter()
            .filter(|(_, v)| {
                !v.empty_decl
                    && matches!(
                        v.value,
                        Some(crate::vars::Value::Indexed(_) | crate::vars::Value::Assoc(_))
                    )
            })
            .map(|(k, _)| k.clone())
            .collect(),
        Action::Service => Vec::new(),
        Action::Disabled => {
            let mut d: Vec<Vec<u8>> = sh.misc.disabled.iter().cloned().collect();
            d.sort();
            d
        }
        Action::Job | Action::Running | Action::Stopped => {
            use crate::jobs::JobState;
            sh.jobs
                .jobs
                .iter()
                .filter(|j| match a {
                    Action::Running => j.state() == JobState::Running,
                    Action::Stopped => matches!(j.state(), JobState::Stopped(_)),
                    _ => true,
                })
                .filter_map(|j| {
                    let t = j.text();
                    t.split_whitespace().next().map(|w| w.as_bytes().to_vec())
                })
                .collect()
        }
        Action::Binding => strs(super::keymap::FUNCTIONS),
        Action::Enabled => strs(crate::builtins::NAMES)
            .into_iter()
            .filter(|n| !sh.misc.disabled.contains(n))
            .collect(),
        Action::Builtin => strs(crate::builtins::NAMES),
        Action::HelpTopic => {
            let mut v = strs(crate::builtins::NAMES);
            v.extend(strs(KEYWORD_TOPICS));
            v.sort();
            v
        }
        Action::Keyword => strs(KEYWORDS),
        Action::Export => sh
            .vars
            .iter()
            .filter(|(_, v)| v.exported && v.value.is_some() && !v.empty_decl)
            .map(|(k, _)| k.clone())
            .collect(),
        // As bash: not the variables declared without a value.
        Action::Variable => sh
            .vars
            .iter()
            .filter(|(_, v)| v.value.is_some() && !v.empty_decl)
            .map(|(k, _)| k.clone())
            .collect(),
        Action::Function => sh.funcs.keys().cloned().collect(),
        Action::User => lines_field("/etc/passwd", 0),
        Action::Group => lines_field("/etc/group", 0),
        Action::Hostname => hostnames(sh),
        Action::Signal => strs(SIGNALS),
        Action::SetOpt => strs(SET_OPTS),
        Action::Shopt => strs(crate::shopt::ShoptOptions::NAMES),
    };
    let mut v: Vec<Vec<u8>> = all.into_iter().filter(|n| n.starts_with(word)).collect();
    if matches!(
        a,
        Action::Export | Action::Variable | Action::Function | Action::ArrayVar | Action::Alias
    ) {
        // From hash tables: in a stable order.
        v.sort();
    }
    v
}

/// Expands a `-W` word list as the shell would expand command arguments
/// (parameters, command substitution, splitting, quote removal).
fn expand_wordlist(sh: &mut Shell, list: &[u8]) -> Vec<Vec<u8>> {
    // As bash: the list is split at unquoted `$IFS` characters first
    // (`local IFS=$'\n'; compgen -W "$lines"` completes whole lines),
    // then each word is expanded.
    let ifs = sh.ifs();
    let mut out = Vec::new();
    for word in split_wordlist(list, &ifs) {
        let mut src = b": ".to_vec();
        src.extend_from_slice(&word);
        let Ok(prog) = crate::parser::Parser::parse_all(&src) else {
            continue;
        };
        let Some(item) = prog.first() else {
            continue;
        };
        let crate::ast::Command::Simple(cmd) = &item.and_or.first.commands[0] else {
            continue;
        };
        let words = cmd.words[1..].to_vec();
        out.extend(sh.expand_words(&words).unwrap_or_default());
    }
    out
}

/// The words of a `-W` list: split at `ifs` characters outside quotes,
/// each as shell text that parses to one word.
fn split_wordlist(list: &[u8], ifs: &[u8]) -> Vec<Vec<u8>> {
    let mut words = Vec::new();
    let mut cur = Vec::new();
    let mut quote = 0u8;
    let mut i = 0;
    while i < list.len() {
        let c = list[i];
        match c {
            b'\\' if quote != b'\'' && i + 1 < list.len() => {
                cur.extend_from_slice(&list[i..i + 2]);
                i += 2;
                continue;
            }
            b'\'' | b'"' if quote == 0 => quote = c,
            _ if c == quote => quote = 0,
            _ if quote == 0 && ifs.contains(&c) => {
                if !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
                i += 1;
                continue;
            }
            // Other blanks and operators are text of the word.
            b'\n' if quote == 0 => {
                cur.extend_from_slice(b"$'\\n'");
                i += 1;
                continue;
            }
            b' ' | b'\t' | b';' | b'&' | b'|' | b'<' | b'>' | b'(' | b')' if quote == 0 => {
                cur.push(b'\\');
            }
            _ => {}
        }
        cur.push(c);
        i += 1;
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

/// What a completion function or command gets to know.
#[derive(Clone, Debug, Default)]
pub struct Context {
    /// `COMP_LINE`
    pub line: Vec<u8>,
    /// `COMP_POINT`
    pub point: usize,
    /// `COMP_WORDS`
    pub words: Vec<Vec<u8>>,
    /// `COMP_CWORD`
    pub cword: usize,
    /// The command name (`$1`).
    pub cmd: Vec<u8>,
    /// The word being completed (`$2`).
    pub word: Vec<u8>,
    /// The word before it (`$3`).
    pub prev: Vec<u8>,
    /// `COMP_TYPE`: 9 (Tab), 63 (`?`, listing).
    pub kind: u8,
}

const COMP_VARS: &[&[u8]] = &[
    b"COMP_LINE",
    b"COMP_POINT",
    b"COMP_CWORD",
    b"COMP_WORDS",
    b"COMP_KEY",
    b"COMP_TYPE",
];

fn set_comp_vars(sh: &mut Shell, cx: &Context) {
    let _ = sh.vars.set(b"COMP_LINE", cx.line.clone());
    let _ = sh.vars.set(b"COMP_POINT", cx.point.to_string());
    let _ = sh.vars.set(b"COMP_CWORD", cx.cword.to_string());
    let _ = sh.vars.set(b"COMP_KEY", b"9".to_vec());
    let _ = sh.vars.set(b"COMP_TYPE", cx.kind.to_string());
    let _ = sh.vars.set_array(b"COMP_WORDS", cx.words.clone());
}

fn unset_comp_vars(sh: &mut Shell) {
    for v in COMP_VARS {
        let _ = sh.vars.unset(v);
    }
}

/// Runs a `-F` function; `None` if it does not exist. The status is the
/// function's (124: try again with a new spec).
fn run_function(sh: &mut Shell, f: &[u8], cx: &Context) -> Option<(Vec<Vec<u8>>, i32)> {
    let Some(body) = sh.funcs.get(f).cloned() else {
        sh.error(format!(
            "completion: function `{}' not found",
            String::from_utf8_lossy(f)
        ));
        return None;
    };
    let saved = sh.status;
    set_comp_vars(sh, cx);
    let _ = sh.vars.unset(b"COMPREPLY");
    let argv = vec![f.to_vec(), cx.cmd.clone(), cx.word.clone(), cx.prev.clone()];
    let status = match sh.call_function(&body, &argv) {
        Ok(n) => n,
        Err(crate::shell::Flow::Exit(n) | crate::shell::Flow::Error(n)) => n,
        Err(_) => 0,
    };
    let reply = sh.var_values(b"COMPREPLY").unwrap_or_default();
    unset_comp_vars(sh);
    sh.status = saved;
    Some((reply, status))
}

/// Runs a `-C` command and takes its output lines.
fn run_command(sh: &mut Shell, c: &[u8], cx: &Context) -> Vec<Vec<u8>> {
    let mut src = c.to_vec();
    for a in [&cx.cmd, &cx.word, &cx.prev] {
        src.push(b' ');
        src.extend_from_slice(single_quote(a).as_bytes());
    }
    let Ok(prog) = crate::parser::Parser::parse_all(&src) else {
        return Vec::new();
    };
    let saved = sh.status;
    set_comp_vars(sh, cx);
    let out = sh.command_substitution(&prog);
    unset_comp_vars(sh);
    sh.status = saved;
    out.split(|&c| c == b'\n')
        .filter(|l| !l.is_empty())
        .map(<[u8]>::to_vec)
        .collect()
}

/// Candidates of `spec` for the word `cx.word`, as `compgen` prints them.
/// The status is 124 when a function asked to try again.
pub fn generate(sh: &mut Shell, spec: &CompSpec, cx: &Context) -> (Vec<Vec<u8>>, i32) {
    let word = cx.word.as_slice();
    let mut out = Vec::new();
    let mut status = 0;
    for &a in &spec.actions {
        out.extend(action(sh, a, word));
    }
    if let Some(g) = &spec.glob {
        out.extend(crate::glob::glob(g));
    }
    if let Some(wl) = &spec.wordlist {
        let wl = wl.clone();
        out.extend(
            expand_wordlist(sh, &wl)
                .into_iter()
                .filter(|w| w.starts_with(word)),
        );
    }
    if let Some(f) = &spec.function {
        let f = f.clone();
        if let Some((r, st)) = run_function(sh, &f, cx) {
            out.extend(r);
            status = st;
        }
    }
    if let Some(c) = &spec.command {
        let c = c.clone();
        out.extend(run_command(sh, &c, cx));
    }
    if let Some(x) = &spec.filter {
        let (neg, pat) = match x.strip_prefix(b"!") {
            Some(p) => (true, p),
            None => (false, x.as_slice()),
        };
        let mut p = Vec::new();
        for &c in pat {
            if c == b'&' {
                crate::glob::escape(word, &mut p);
            } else {
                p.push(c);
            }
        }
        out.retain(|w| crate::glob::matches(&p, w) == neg);
    }
    if spec.prefix.is_some() || spec.suffix.is_some() {
        for w in &mut out {
            let mut n = spec.prefix.clone().unwrap_or_default();
            n.extend_from_slice(w);
            n.extend_from_slice(spec.suffix.as_deref().unwrap_or_default());
            *w = n;
        }
    }
    if spec.opts.plusdirs {
        out.extend(files(sh, word, FileKind::Dirs));
    }
    (out, status)
}

// ---- completing a line ----------------------------------------------------------

/// What Tab found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// Start of the text to replace (it ends at the cursor).
    pub start: usize,
    /// The word as typed, without its quotes.
    pub word: Vec<u8>,
    /// The quote left open in the typed word.
    pub quote: Option<u8>,
    /// The word as typed, quotes and all.
    pub raw: Vec<u8>,
    /// The candidates, sorted and without duplicates (unless `nosort`);
    /// directories end with `/` when `filenames`.
    pub matches: Vec<Vec<u8>>,
    /// Matches are file names: quote them, show their last component.
    pub filenames: bool,
    /// No space after a unique match.
    pub nospace: bool,
    /// Insert matches as they are.
    pub noquote: bool,
    /// Close a `${` after a unique match.
    pub brace: bool,
    /// `completion-ignore-case`: the common prefix is found case aside.
    pub ignore_case: bool,
    /// `mark-directories off`: a directory gets no `/`.
    pub nomark_dirs: bool,
    /// File name matches that are directories (completed alone, they
    /// get a `/`).
    pub dirs: Vec<Vec<u8>>,
    /// Those that are symbolic links to directories, when
    /// `mark-symlinked-directories` is off: completed, they get neither
    /// `/` nor space.
    pub link_dirs: Vec<Vec<u8>>,
}

fn finish_matches(found: &mut Found, sh: &Shell, nosort: bool) {
    if !nosort {
        found.matches.sort();
    }
    let mut seen = std::collections::HashSet::new();
    found.matches.retain(|m| seen.insert(m.clone()));
    found.nomark_dirs = !sh.edit.editor.vars.on("mark-directories");
    if found.filenames {
        let mark_links = sh.edit.editor.vars.on("mark-symlinked-directories");
        for m in &found.matches {
            let path = expand_path(sh, m);
            if !m.ends_with(b"/") && is_dir(&path) {
                found.dirs.push(m.clone());
                if !mark_links
                    && oscall::fs::symlink_metadata(&path[..]).is_ok_and(|md| md.is_symlink())
                {
                    found.link_dirs.push(m.clone());
                }
            }
        }
    }
}

/// The spec for command `cmd`: by its full name, then its last
/// component, then `-D`.
fn spec_for(sh: &Shell, cmd: &[u8]) -> Option<(CompSpec, bool)> {
    let c = &sh.edit.comp;
    if let Some(s) = c.specs.get(cmd) {
        return Some((s.clone(), false));
    }
    let base = cmd.rsplit(|&b| b == b'/').next().unwrap_or(cmd);
    if let Some(s) = c.specs.get(base) {
        return Some((s.clone(), false));
    }
    c.default.clone().map(|s| (s, true))
}

/// Default completion (no spec): variables after `$`, users after `~`,
/// commands in command position, file names elsewhere.
fn default_completion(sh: &mut Shell, w: &Words, found: &mut Found, line: &[u8], point: usize) {
    let typed = &line[w.start..point];
    // `$name` or `${name` at the end of the word.
    if let Some(d) = typed.iter().rposition(|&c| c == b'$') {
        let after = &typed[d + 1..];
        let (brace, name) = match after.strip_prefix(b"{") {
            Some(n) => (true, n),
            None => (false, after),
        };
        let in_squote = dequote(&typed[..d]).1 == Some(b'\'');
        if !in_squote && name.iter().all(|&c| c.is_ascii_alphanumeric() || c == b'_') {
            found.start = w.start + d + 1 + usize::from(brace);
            found.word = name.to_vec();
            found.quote = None;
            found.matches = action(sh, Action::Variable, name);
            found.brace = brace;
            found.noquote = true;
            return;
        }
    }
    if found.word.starts_with(b"~") && !found.word.contains(&b'/') {
        let users = action(sh, Action::User, &found.word[1..]);
        found.matches = users
            .into_iter()
            .map(|u| {
                let mut s = b"~".to_vec();
                s.extend_from_slice(&u);
                s.push(b'/');
                s
            })
            .collect();
        found.nospace = true;
        found.noquote = true;
        return;
    }
    if w.cmd == Some(w.cword) && !w.redirect && !is_assignment(&w.words[w.cword]) {
        let word = found.word.clone();
        found.matches = commands(sh, &word);
        found.filenames = word.contains(&b'/');
        // Right after an open backquote, bash adds no space.
        found.nospace = w.start > 0 && line[w.start - 1] == b'`';
        return;
    }
    let word = found.word.clone();
    found.matches = files(sh, &word, FileKind::All);
    found.filenames = true;
}

/// `COMP_WORDBREAKS`, without the blanks and quotes (which the shell's
/// own word splitting handles).
fn word_breaks(sh: &Shell) -> Vec<u8> {
    sh.vars
        .get(b"COMP_WORDBREAKS")
        .unwrap_or(DEFAULT_WORDBREAKS)
        .iter()
        .copied()
        .filter(|c| !b" \t\n\"'\\".contains(c))
        .collect()
}

/// bash's default `COMP_WORDBREAKS`.
pub const DEFAULT_WORDBREAKS: &[u8] = b" \t\n\"'><=;|&(:";

/// Where, in a word as typed, the part readline completes starts: after
/// the last unquoted character of `breaks`.
fn break_offset(raw: &[u8], breaks: &[u8]) -> usize {
    let mut q: Option<u8> = None;
    let mut start = 0;
    let mut i = 0;
    while i < raw.len() {
        let c = raw[i];
        match q {
            Some(x) if c == x => q = None,
            Some(b'"') if c == b'\\' => i += 1,
            Some(_) => {}
            None if c == b'\\' => i += 1,
            None if c == b'\'' || c == b'"' => q = Some(c),
            None if breaks.contains(&c) => start = i + 1,
            None => {}
        }
        i += 1;
    }
    start.min(raw.len())
}

/// Splits shell words further at `COMP_WORDBREAKS` characters, as bash
/// builds `COMP_WORDS`: a run of them is a word of its own. Returns the
/// words and the index of the one holding byte `at` of word `cword`.
fn split_breaks(
    words: &[Vec<u8>],
    cword: usize,
    at: usize,
    breaks: &[u8],
) -> (Vec<Vec<u8>>, usize) {
    let mut out = Vec::new();
    let mut idx = 0;
    for (k, w) in words.iter().enumerate() {
        let mut q: Option<u8> = None;
        let mut cur = Vec::new();
        let mut run = Vec::new();
        let mut i = 0;
        let mut pieces: Vec<(usize, Vec<u8>)> = Vec::new();
        let mut piece_start = 0;
        while i < w.len() {
            let c = w[i];
            let brk = q.is_none() && breaks.contains(&c);
            if brk {
                if !cur.is_empty() {
                    pieces.push((piece_start, std::mem::take(&mut cur)));
                }
                if run.is_empty() {
                    piece_start = i;
                }
                run.push(c);
                i += 1;
                continue;
            }
            if !run.is_empty() {
                pieces.push((piece_start, std::mem::take(&mut run)));
            }
            if cur.is_empty() {
                piece_start = i;
            }
            match q {
                Some(x) if c == x => q = None,
                None if c == b'\'' || c == b'"' => q = Some(c),
                None if c == b'\\' && i + 1 < w.len() => {
                    cur.push(c);
                    i += 1;
                }
                _ => {}
            }
            cur.push(w[i]);
            i += 1;
        }
        if !run.is_empty() {
            pieces.push((piece_start, run));
        }
        if !cur.is_empty() || pieces.is_empty() {
            pieces.push((piece_start, cur));
        }
        if k == cword {
            // The piece the point is in (or ends); after a final break
            // run, a new empty word.
            let last_brk = pieces
                .last()
                .is_some_and(|(_, p)| !p.is_empty() && p.iter().all(|c| breaks.contains(c)));
            if last_brk && at >= w.len() {
                pieces.push((w.len(), Vec::new()));
            }
            let n = pieces.iter().rposition(|(s, _)| *s <= at).unwrap_or(0);
            idx = out.len() + n;
        }
        out.extend(pieces.into_iter().map(|(_, p)| p));
    }
    (out, idx)
}

/// Completes the word before `point` in `line` as `comp_kind` says: 0
/// for the usual completion, or only `c`ommands, `f`ile names,
/// `u`sers, `h`osts or `v`ariables (`M-!`, `M-/`, `M-~`, `M-@`, `M-$`).
pub fn complete_kind(sh: &mut Shell, line: &[u8], point: usize, kind: u8, comp_kind: u8) -> Found {
    if comp_kind == 0 {
        return complete(sh, line, point, kind);
    }
    let w = words(line, point);
    let raw = &line[w.start..point];
    let (word, quote) = dequote(raw);
    let mut found = Found {
        start: w.start,
        word: word.clone(),
        quote,
        raw: raw.to_vec(),
        ..Found::default()
    };
    match comp_kind {
        b'c' => found.matches = commands(sh, &word),
        b'u' => {
            let name = word.strip_prefix(b"~").unwrap_or(&word);
            found.matches = action(sh, Action::User, name)
                .into_iter()
                .map(|u| {
                    let mut s = b"~".to_vec();
                    s.extend_from_slice(&u);
                    s
                })
                .collect();
            found.noquote = true;
        }
        b'h' => {
            let host = word.rsplit(|&c| c == b'@').next().unwrap_or(&word).to_vec();
            let skip = word.len() - host.len();
            found.start += skip;
            found.word = host.clone();
            found.raw = found.raw[skip.min(found.raw.len())..].to_vec();
            found.matches = action(sh, Action::Hostname, &host);
        }
        b'v' => {
            let d = raw.iter().rposition(|&c| c == b'$').map_or(0, |d| d + 1);
            let brace = raw.get(d) == Some(&b'{');
            let name = &raw[d + usize::from(brace)..];
            found.start = w.start + d + usize::from(brace);
            found.word = name.to_vec();
            found.raw = name.to_vec();
            found.quote = None;
            found.matches = action(sh, Action::Variable, name);
            found.noquote = true;
            found.brace = brace;
        }
        // `dynamic-complete-history`: words of the history.
        b'H' => {
            let off = break_offset(raw, &word_breaks(sh));
            let word = raw[off..].to_vec();
            found.start = w.start + off;
            found.raw = word.clone();
            found.quote = None;
            found.matches = history_words(sh, &word);
            found.word = word;
            found.noquote = true;
        }
        // `glob-complete-word` (a `*` is added), `glob-expand-word` and
        // `glob-list-expansions`: the word is a pattern.
        b'g' | b'x' => {
            let mut pat = word.clone();
            if comp_kind == b'g' {
                pat.push(b'*');
            }
            found.matches = crate::glob::glob_with(&pat, &sh.glob_opts());
            found.filenames = true;
        }
        _ => {
            found.matches = files(sh, &word, FileKind::All);
            found.filenames = true;
        }
    }
    finish_matches(&mut found, sh, false);
    found
}

/// The words of the history list that start with `word`, newest entry
/// first, each once (for `dabbrev-expand` and
/// `dynamic-complete-history`).
pub fn history_words(sh: &Shell, word: &[u8]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    for e in sh.edit.history.entries.iter().rev() {
        for w in super::history::split_words(e) {
            if w.starts_with(word) && !out.contains(&w) {
                out.push(w);
            }
        }
    }
    out
}

/// The word `dabbrev-expand` completes: from the last word break before
/// `point`.
pub fn dabbrev_start(sh: &Shell, line: &[u8], point: usize) -> usize {
    let w = words(line, point);
    let raw = &line[w.start..point];
    w.start + break_offset(raw, &word_breaks(sh))
}

/// Every match, quoted and separated by spaces (`insert-completions`).
pub fn insert_all(found: &Found) -> Option<Vec<u8>> {
    if found.matches.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for m in &found.matches {
        if found.filenames && !found.noquote {
            out.extend_from_slice(&quote(m, None));
        } else {
            out.extend_from_slice(m);
        }
        out.push(b' ');
    }
    Some(out)
}

/// Completes the word before `point` in `line`.
pub fn complete(sh: &mut Shell, line: &[u8], point: usize, kind: u8) -> Found {
    let w = words(line, point);
    let typed = &line[w.start..point];
    // Readline's word starts after the last `COMP_WORDBREAKS` character.
    let breaks = word_breaks(sh);
    let off = if w.cmd == Some(w.cword) && !typed.contains(&b'=') {
        0
    } else {
        break_offset(typed, &breaks)
    };
    let (word, quote) = dequote(&typed[off..]);
    let mut found = Found {
        start: w.start + off,
        word: word.clone(),
        quote,
        raw: typed[off..].to_vec(),
        ignore_case: ignore_case(sh),
        ..Found::default()
    };
    let cmd_pos = w.cmd == Some(w.cword) && !w.redirect;
    let spec = if line[..point].iter().all(u8::is_ascii_whitespace) {
        sh.edit.comp.empty.clone().map(|s| (s, false))
    } else if cmd_pos {
        sh.edit.comp.initial.clone().map(|s| (s, false))
    } else if let Some(c) = w.cmd {
        let (name, _) = dequote(&w.words[c]);
        spec_for(sh, &name)
    } else {
        None
    };
    let Some((mut spec, mut from_default)) = spec else {
        default_completion(sh, &w, &mut found, line, point);
        finish_matches(&mut found, sh, false);
        return found;
    };
    let cmd_name = w.cmd.map(|c| dequote(&w.words[c]).0).unwrap_or_default();
    let first = w.cmd.unwrap_or(0).min(w.cword);
    let (cwords, ccword) =
        split_breaks(&w.words[first..], w.cword - first, point - w.start, &breaks);
    let cx = Context {
        line: line.to_vec(),
        point,
        prev: if ccword > 0 {
            dequote(&cwords[ccword - 1]).0
        } else {
            Vec::new()
        },
        words: cwords,
        cword: ccword,
        cmd: cmd_name.clone(),
        word: word.clone(),
        kind,
    };
    let mut tries = 0;
    let (matches, opts) = loop {
        sh.edit.comp.current = Some(spec.opts);
        let (m, status) = generate(sh, &spec, &cx);
        let opts = sh.edit.comp.current.take().unwrap_or(spec.opts);
        // A `-D` function that returns 124 has loaded a spec: use it.
        tries += 1;
        if status == 124
            && from_default
            && tries < 3
            && let Some((s, d)) = spec_for(sh, &cmd_name)
        {
            spec = s;
            from_default = d;
            continue;
        }
        break (m, opts);
    };
    found.matches = matches;
    found.filenames = opts.filenames;
    found.nospace = opts.nospace;
    found.noquote = opts.noquote;
    if found.matches.is_empty() {
        if opts.bashdefault {
            default_completion(sh, &w, &mut found, line, point);
        }
        if found.matches.is_empty() && opts.dirnames {
            found.matches = files(sh, &word, FileKind::Dirs);
            found.filenames = true;
        }
        if found.matches.is_empty() && opts.default {
            found.matches = files(sh, &word, FileKind::All);
            found.filenames = true;
        }
    } else if opts.filenames {
        found.filenames = true;
    }
    finish_matches(&mut found, sh, opts.nosort);
    found
}

/// The longest common prefix of `items`.
pub fn common_prefix(items: &[Vec<u8>]) -> Vec<u8> {
    common_prefix_ci(items, false)
}

/// The longest common prefix of `items`, letters of either case alike
/// with `ci` (the first item's are kept).
pub fn common_prefix_ci(items: &[Vec<u8>], ci: bool) -> Vec<u8> {
    let Some(first) = items.first() else {
        return Vec::new();
    };
    let mut n = first.len();
    for it in &items[1..] {
        n = n.min(it.len());
        n = first[..n]
            .iter()
            .zip(it.iter())
            .position(|(a, b)| {
                if ci {
                    !a.eq_ignore_ascii_case(b)
                } else {
                    a != b
                }
            })
            .unwrap_or(n);
    }
    // Do not cut a UTF-8 character.
    while n > 0 && n < first.len() && (first[n] & 0xc0) == 0x80 {
        n -= 1;
    }
    first[..n].to_vec()
}

/// The common prefix of the matches readline inserts: with
/// `completion-ignore-case`, its length is found case aside, and its
/// letters are those of the first match that starts as typed (up to
/// that length), else of the first match.
pub fn lcd(found: &Found) -> Vec<u8> {
    if !found.ignore_case {
        return common_prefix(&found.matches);
    }
    let low = common_prefix_ci(&found.matches, true).len();
    let lx = found.word.len().min(low);
    let from = found
        .matches
        .iter()
        .find(|m| m.len() >= lx && m[..lx] == found.word[..lx])
        .unwrap_or(&found.matches[0]);
    from[..low.min(from.len())].to_vec()
}

/// The text to put in place of `found.start..point`: `None` when there is
/// nothing to add.
pub fn insertion(found: &Found) -> Option<Vec<u8>> {
    if found.matches.is_empty() {
        return None;
    }
    let unique = found.matches.len() == 1;
    let text = if unique {
        found.matches[0].clone()
    } else {
        lcd(found)
    };
    // Several matches: the common prefix replaces the word only when it
    // is longer; case aside, when it is different (even shorter).
    if !unique
        && (if found.ignore_case {
            text == found.word
        } else {
            text.len() <= found.word.len()
        })
    {
        return None;
    }
    let quoting = found.filenames && !found.noquote;
    let mut out = Vec::new();
    let mut q = found.quote;
    // The directory part of a file name is kept as typed (`~/`,
    // `$HOME/`, quotes); the rest is quoted.
    let dir_len = found
        .word
        .iter()
        .rposition(|&c| c == b'/')
        .map_or(0, |p| p + 1);
    let rest = if quoting && dir_len > 0 && text.starts_with(&found.word[..dir_len]) {
        let (k, qk) = raw_prefix(&found.raw, dir_len);
        out.extend_from_slice(&found.raw[..k]);
        q = qk;
        &text[dir_len..]
    } else {
        // The replaced text starts with the typed word's opening quote.
        if let Some(q) = q {
            out.push(q);
        }
        &text[..]
    };
    if quoting {
        out.extend_from_slice(&quote(rest, q));
    } else {
        out.extend_from_slice(rest);
    }
    if unique {
        if found.brace {
            out.push(b'}');
        }
        if found.filenames && found.dirs.contains(&text) {
            // A directory gets a `/`, and no space; with
            // `mark-directories off` (or a link to one, completed), not
            // even the `/`.
            let link = found.link_dirs.contains(&text) && text != found.word;
            if !found.nomark_dirs && !link {
                out.push(b'/');
            }
        } else if !text.ends_with(b"/") {
            if let Some(q) = q {
                out.push(q);
            }
            if !found.nospace {
                out.push(b' ');
            }
        }
    }
    Some(out)
}

/// Where, in a word as typed, its first `n` unquoted bytes end; and the
/// quote open there.
fn raw_prefix(raw: &[u8], n: usize) -> (usize, Option<u8>) {
    let mut count = 0;
    let mut q: Option<u8> = None;
    let mut i = 0;
    while i < raw.len() && count < n {
        let c = raw[i];
        match q {
            Some(b'\'') if c == b'\'' => q = None,
            Some(b'\'') => count += 1,
            Some(_) if c == b'"' => q = None,
            Some(_) if c == b'\\' && i + 1 < raw.len() && b"\"\\$`".contains(&raw[i + 1]) => {
                i += 1;
                count += 1;
            }
            Some(_) => count += 1,
            None if c == b'\'' || c == b'"' => q = Some(c),
            None if c == b'\\' && i + 1 < raw.len() => {
                i += 1;
                count += 1;
            }
            None => count += 1,
        }
        i += 1;
    }
    (i, q)
}

/// What a listing shows of each candidate (file names by their last
/// component), and the path to look at for marks and colors.
pub fn list_entries(sh: &Shell, found: &Found) -> Vec<super::listing::Entry> {
    found
        .matches
        .iter()
        .map(|m| {
            if !found.filenames {
                return super::listing::Entry {
                    shown: m.clone(),
                    path: None,
                };
            }
            let shown = printable_part(m).to_vec();
            super::listing::Entry {
                shown,
                path: Some(expand_path(sh, m)),
            }
        })
        .collect()
}

/// readline's `printable_part`: a file name's last component (for
/// `dir/`, `dir/`).
pub fn printable_part(m: &[u8]) -> &[u8] {
    match m.iter().rposition(|&c| c == b'/') {
        None => m,
        Some(p) if p + 1 < m.len() => &m[p + 1..],
        Some(p) => match m[..p].iter().rposition(|&c| c == b'/') {
            Some(q) => &m[q + 1..],
            None => m,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(line: &str) -> Words {
        words(line.as_bytes(), line.len())
    }

    fn v(list: &[&str]) -> Vec<Vec<u8>> {
        list.iter().map(|s| s.as_bytes().to_vec()).collect()
    }

    #[test]
    fn word_cutting() {
        let w = ws("ls -l fo");
        assert_eq!(w.words, v(&["ls", "-l", "fo"]));
        assert_eq!((w.cword, w.start, w.cmd), (2, 6, Some(0)));
        let w = ws("ls ");
        assert_eq!(w.words, v(&["ls", ""]));
        assert_eq!(w.cword, 1);
        let w = ws("echo a; gi");
        assert_eq!(w.words, v(&["gi"]));
        assert_eq!(w.cmd, Some(0));
        let w = ws("FOO=1 sudo");
        assert_eq!(w.cmd, Some(1));
        assert_eq!(w.cword, 1);
        let w = ws("if gr");
        assert_eq!(w.cmd, Some(0));
        let w = ws(">f gr");
        assert_eq!(w.cmd, None);
        // A closed substitution is part of a word of the command.
        let w = ws("ls $(echo a) ec");
        assert_eq!(w.words, v(&["ls", "$(echo a)", "ec"]));
        assert_eq!((w.cmd, w.cword), (Some(0), 2));
        let w = ws("ls `echo a`x ec");
        assert_eq!(w.words, v(&["ls", "`echo a`x", "ec"]));
        let w = ws("ls $(ech");
        assert_eq!((w.words.clone(), w.cmd), (v(&["ech"]), Some(0)));
        let w = ws("cat <fi");
        assert_eq!(w.words, v(&["cat", "<", "fi"]));
        assert!(w.redirect);
        let w = ws("cat 2>fi");
        assert_eq!(w.words, v(&["cat", "2>", "fi"]));
        assert!(w.redirect);
        let w = ws("echo 'a b' c\\ d e");
        assert_eq!(w.words, v(&["echo", "'a b'", "c\\ d", "e"]));
        let w = ws("x | gr");
        assert_eq!(w.cmd, Some(0));
        let w = ws("echo $(ca");
        assert_eq!(w.words, v(&["ca"]));
        // Cursor in the middle of the line.
        let w = words(b"ls fo bar", 5);
        assert_eq!((w.cword, w.start), (1, 3));
        let w = words(b"ls  bar", 3);
        assert_eq!(w.words, v(&["ls", "", "bar"]));
        assert_eq!(w.cword, 1);
        let w = ws("echo >&2 x");
        assert_eq!(w.words, v(&["echo", ">&", "2", "x"]));
    }

    #[test]
    fn quoting() {
        assert_eq!(dequote(b"a\\ b"), (b"a b".to_vec(), None));
        assert_eq!(dequote(b"'a b"), (b"a b".to_vec(), Some(b'\'')));
        assert_eq!(dequote(b"\"x\\$"), (b"x$".to_vec(), Some(b'"')));
        assert_eq!(quote(b"a b&c", None), b"a\\ b\\&c");
        assert_eq!(quote(b"it's", Some(b'\'')), b"it'\\''s");
        assert_eq!(quote(b"~x", None), b"\\~x");
        assert_eq!(quote(b"a~x", None), b"a~x");
    }

    #[test]
    fn prefix_and_insertion() {
        assert_eq!(common_prefix(&v(&["foobar", "foobaz", "foo"])), b"foo");
        assert_eq!(common_prefix(&v(&["é1", "é2"])), "é".as_bytes());
        let mut f = Found {
            word: b"fo".to_vec(),
            matches: v(&["foo bar"]),
            filenames: true,
            ..Found::default()
        };
        assert_eq!(insertion(&f).unwrap(), b"foo\\ bar ");
        f.quote = Some(b'"');
        assert_eq!(insertion(&f).unwrap(), b"\"foo bar\" ");
        f.quote = None;
        f.matches = v(&["dir"]);
        f.dirs = v(&["dir"]);
        assert_eq!(insertion(&f).unwrap(), b"dir/");
        f.dirs.clear();
        f.matches = v(&["fox", "foy"]);
        assert_eq!(insertion(&f), None);
        f.matches = v(&["foox", "fooy"]);
        assert_eq!(insertion(&f).unwrap(), b"foo");
        let f = Found {
            word: b"HO".to_vec(),
            matches: v(&["HOME"]),
            brace: true,
            noquote: true,
            ..Found::default()
        };
        assert_eq!(insertion(&f).unwrap(), b"HOME} ");
        // The typed directory is kept as typed.
        let f = Found {
            word: b"~/a b/fi".to_vec(),
            raw: b"~/'a b'/fi".to_vec(),
            matches: v(&["~/a b/file x"]),
            filenames: true,
            ..Found::default()
        };
        assert_eq!(insertion(&f).unwrap(), b"~/'a b'/file\\ x ");
        let f = Found {
            word: b"$D/x".to_vec(),
            raw: b"\"$D/x".to_vec(),
            quote: Some(b'"'),
            matches: v(&["$D/x y"]),
            filenames: true,
            ..Found::default()
        };
        assert_eq!(insertion(&f).unwrap(), b"\"$D/x y\" ");
    }

    #[test]
    fn display() {
        assert_eq!(printable_part(b"src/a.rs"), b"a.rs");
        assert_eq!(printable_part(b"src/edit/"), b"edit/");
        assert_eq!(printable_part(b"edit/"), b"edit/");
        assert_eq!(printable_part(b"plain"), b"plain");
    }

    /// Command names: aliases, functions, builtins, keywords (bash's
    /// order for `compgen -c`), then `PATH` in its order, `@/bin`
    /// asked to apkg where it stands; Tab sorts them and keeps each once.
    #[test]
    fn command_names_with_apkg() {
        let dir = std::env::temp_dir().join(format!("azsh-cmdnames-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["wq-local", "wq-both"] {
            let p = dir.join(f);
            std::fs::write(&p, "#!/bin/sh\n").unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::write(dir.join("wq-notexec"), "").unwrap();
        let mut sh = Shell::new(b"azsh".to_vec(), true);
        let mut path = dir.to_str().unwrap().as_bytes().to_vec();
        path.extend_from_slice(b":@/bin");
        let _ = sh.vars.set(b"PATH", path);
        sh.misc.aliases.insert(b"wq-alias".to_vec(), b"x".to_vec());
        sh.misc.aliases.insert(b"wq-both".to_vec(), b"x".to_vec());
        let asked = std::cell::RefCell::new(Vec::new());
        let mut fake = |_: &mut Shell, d: &[u8], w: &[u8]| {
            asked.borrow_mut().push((d.to_vec(), w.to_vec()));
            ["wq-pkg", "wq-both"]
                .iter()
                .map(|s| s.as_bytes().to_vec())
                .filter(|n| n.starts_with(w))
                .collect()
        };
        let got = commands_from(&mut sh, b"wq-", &mut fake);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(*asked.borrow(), [(b"bin".to_vec(), b"wq-".to_vec())]);
        let mut local: Vec<_> = got[2..4].to_vec();
        local.sort();
        assert_eq!(&got[..2], &v(&["wq-alias", "wq-both"])[..]);
        assert_eq!(local, v(&["wq-both", "wq-local"]));
        assert_eq!(&got[4..], &v(&["wq-pkg", "wq-both"])[..]);
        let mut found = Found {
            matches: got,
            ..Found::default()
        };
        finish_matches(&mut found, &sh, false);
        assert_eq!(
            found.matches,
            v(&["wq-alias", "wq-both", "wq-local", "wq-pkg"])
        );
    }

    #[test]
    fn spec_printing() {
        let s = CompSpec {
            actions: vec![Action::Directory, Action::Signal],
            function: Some(b"_f".to_vec()),
            wordlist: Some(b"a b".to_vec()),
            opts: CompOpts {
                nospace: true,
                ..CompOpts::default()
            },
            ..CompSpec::default()
        };
        assert_eq!(
            s.print("cmd"),
            "complete -o nospace -d -A signal -W 'a b' -F _f cmd"
        );
    }

    #[test]
    fn word_breaks() {
        let b = b"><=;|&(:";
        assert_eq!(break_offset(b"--file=fo", b), 7);
        assert_eq!(break_offset(b"host:dir/x", b), 5);
        assert_eq!(break_offset(b"'a:b", b), 0);
        assert_eq!(break_offset(b"a\\:b", b), 0);
        assert_eq!(break_offset(b"plain", b), 0);
        let (w, i) = split_breaks(&v(&["cmd", "--opt=val"]), 1, 9, b);
        assert_eq!((w, i), (v(&["cmd", "--opt", "=", "val"]), 3));
        let (w, i) = split_breaks(&v(&["cmd", "--opt="]), 1, 6, b);
        assert_eq!((w, i), (v(&["cmd", "--opt", "=", ""]), 3));
        let (w, i) = split_breaks(&v(&["scp", "h:'a b'", ""]), 2, 0, b);
        assert_eq!((w, i), (v(&["scp", "h", ":", "'a b'", ""]), 4));
    }

    #[test]
    fn ignore_case_prefix() {
        let f = Found {
            word: b"rea".to_vec(),
            raw: b"rea".to_vec(),
            matches: v(&["README", "Readme.txt"]),
            ignore_case: true,
            ..Found::default()
        };
        assert_eq!(insertion(&f), Some(b"README".to_vec()));
        let f = Found {
            ignore_case: false,
            ..f
        };
        assert_eq!(insertion(&f), None);
        let f = Found {
            word: b"di".to_vec(),
            raw: b"di".to_vec(),
            matches: v(&["dir"]),
            dirs: v(&["dir"]),
            filenames: true,
            nomark_dirs: true,
            ..Found::default()
        };
        assert_eq!(insertion(&f), Some(b"dir".to_vec()));
    }
}
