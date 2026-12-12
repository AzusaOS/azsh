//! Key bindings as readline has them: keymaps from key sequences to
//! named functions, macros or shell commands (`bind -x`), readline's
//! default `emacs`, `vi-insert` and `vi-command` maps, the inputrc key
//! sequence notation (`"\C-x\C-r"`, `Control-u`, `\M-f`), and readline's
//! variables (`set completion-ignore-case on`).

use std::collections::BTreeMap;

/// Every bindable function name, as `bind -l` lists them.
pub const FUNCTIONS: &[&str] = &[
    "abort",
    "accept-line",
    "alias-expand-line",
    "arrow-key-prefix",
    "backward-byte",
    "backward-char",
    "backward-delete-char",
    "backward-kill-line",
    "backward-kill-word",
    "backward-word",
    "bash-vi-complete",
    "beginning-of-history",
    "beginning-of-line",
    "bracketed-paste-begin",
    "call-last-kbd-macro",
    "capitalize-word",
    "character-search",
    "character-search-backward",
    "clear-display",
    "clear-screen",
    "complete",
    "complete-command",
    "complete-filename",
    "complete-hostname",
    "complete-into-braces",
    "complete-username",
    "complete-variable",
    "copy-backward-word",
    "copy-forward-word",
    "copy-region-as-kill",
    "dabbrev-expand",
    "delete-char",
    "delete-char-or-list",
    "delete-horizontal-space",
    "digit-argument",
    "display-shell-version",
    "do-lowercase-version",
    "downcase-word",
    "dump-functions",
    "dump-macros",
    "dump-variables",
    "dynamic-complete-history",
    "edit-and-execute-command",
    "emacs-editing-mode",
    "end-kbd-macro",
    "end-of-history",
    "end-of-line",
    "exchange-point-and-mark",
    "execute-named-command",
    "export-completions",
    "fetch-history",
    "forward-backward-delete-char",
    "forward-byte",
    "forward-char",
    "forward-search-history",
    "forward-word",
    "glob-complete-word",
    "glob-expand-word",
    "glob-list-expansions",
    "history-and-alias-expand-line",
    "history-expand-line",
    "history-search-backward",
    "history-search-forward",
    "history-substring-search-backward",
    "history-substring-search-forward",
    "insert-comment",
    "insert-completions",
    "insert-last-argument",
    "kill-line",
    "kill-region",
    "kill-whole-line",
    "kill-word",
    "magic-space",
    "menu-complete",
    "menu-complete-backward",
    "next-history",
    "next-screen-line",
    "non-incremental-forward-search-history",
    "non-incremental-forward-search-history-again",
    "non-incremental-reverse-search-history",
    "non-incremental-reverse-search-history-again",
    "old-menu-complete",
    "operate-and-get-next",
    "overwrite-mode",
    "possible-command-completions",
    "possible-completions",
    "possible-filename-completions",
    "possible-hostname-completions",
    "possible-username-completions",
    "possible-variable-completions",
    "previous-history",
    "previous-screen-line",
    "print-last-kbd-macro",
    "quoted-insert",
    "re-read-init-file",
    "redraw-current-line",
    "reverse-search-history",
    "revert-line",
    "self-insert",
    "set-mark",
    "shell-backward-kill-word",
    "shell-backward-word",
    "shell-expand-line",
    "shell-forward-word",
    "shell-kill-word",
    "shell-transpose-words",
    "skip-csi-sequence",
    "spell-correct-word",
    "start-kbd-macro",
    "tab-insert",
    "tilde-expand",
    "transpose-chars",
    "transpose-words",
    "tty-status",
    "undo",
    "universal-argument",
    "unix-filename-rubout",
    "unix-line-discard",
    "unix-word-rubout",
    "upcase-word",
    "vi-append-eol",
    "vi-append-mode",
    "vi-arg-digit",
    "vi-bWord",
    "vi-back-to-indent",
    "vi-backward-bigword",
    "vi-backward-word",
    "vi-bword",
    "vi-change-case",
    "vi-change-char",
    "vi-change-to",
    "vi-char-search",
    "vi-column",
    "vi-complete",
    "vi-delete",
    "vi-delete-to",
    "vi-eWord",
    "vi-edit-and-execute-command",
    "vi-editing-mode",
    "vi-end-bigword",
    "vi-end-word",
    "vi-eof-maybe",
    "vi-eword",
    "vi-fWord",
    "vi-fetch-history",
    "vi-first-print",
    "vi-forward-bigword",
    "vi-forward-word",
    "vi-fword",
    "vi-goto-mark",
    "vi-insert-beg",
    "vi-insertion-mode",
    "vi-match",
    "vi-movement-mode",
    "vi-next-word",
    "vi-overstrike",
    "vi-overstrike-delete",
    "vi-prev-word",
    "vi-put",
    "vi-redo",
    "vi-replace",
    "vi-rubout",
    "vi-search",
    "vi-search-again",
    "vi-set-mark",
    "vi-subst",
    "vi-tilde-expand",
    "vi-undo",
    "vi-unix-word-rubout",
    "vi-yank-arg",
    "vi-yank-pop",
    "vi-yank-to",
    "yank",
    "yank-last-arg",
    "yank-nth-arg",
    "yank-pop",
];

/// The function named `name` (case does not matter, as in readline).
pub fn function(name: &[u8]) -> Option<&'static str> {
    FUNCTIONS
        .iter()
        .find(|f| f.as_bytes().eq_ignore_ascii_case(name))
        .copied()
}

/// The other name of a function that has two (as readline lists them).
fn same_function(f: &str) -> Option<&'static str> {
    match f {
        "insert-last-argument" => Some("yank-last-arg"),
        "yank-last-arg" => Some("insert-last-argument"),
        _ => None,
    }
}

/// What a key sequence does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Binding {
    /// A readline function.
    Func(&'static str),
    /// A macro: the text is read as if typed.
    Macro(Vec<u8>),
    /// `bind -x`: a shell command.
    Shell(Vec<u8>),
}

/// Which of the three keymaps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Map {
    /// `emacs` (`emacs-standard`, with `emacs-meta` and `emacs-ctlx` as
    /// its `ESC` and `C-x` prefixes).
    #[default]
    Emacs,
    /// `vi-insert`
    ViInsert,
    /// `vi-command` (`vi`, `vi-move`)
    ViCommand,
}

/// A keymap name as `bind -m` and `set keymap` take it: the map, and
/// the prefix its sequences are under.
pub fn keymap_by_name(name: &[u8]) -> Option<(Map, &'static [u8])> {
    Some(match name.to_ascii_lowercase().as_slice() {
        b"emacs" | b"emacs-standard" => (Map::Emacs, b""),
        b"emacs-meta" => (Map::Emacs, b"\x1b"),
        b"emacs-ctlx" => (Map::Emacs, b"\x18"),
        b"vi" | b"vi-move" | b"vi-command" => (Map::ViCommand, b""),
        b"vi-insert" => (Map::ViInsert, b""),
        _ => return None,
    })
}

/// The result of looking a sequence up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup {
    /// Nothing is bound to it or to anything that starts with it.
    None,
    /// Longer sequences start with it; it is not bound itself.
    Prefix,
    /// Bound, and no longer sequence starts with it.
    Exact(Binding),
    /// Bound, and longer sequences start with it (wait a little for
    /// more: `keyseq-timeout`).
    Both(Binding),
}

/// One keymap.
#[derive(Clone, Debug, Default)]
pub struct Keymap {
    /// The bindings by key sequence (byte order is readline's listing
    /// order).
    pub map: BTreeMap<Vec<u8>, Binding>,
}

impl Keymap {
    /// Looks `seq` up.
    pub fn lookup(&self, seq: &[u8]) -> Lookup {
        let exact = self.map.get(seq).cloned();
        let longer = self
            .map
            .range(seq.to_vec()..)
            .find(|(k, _)| k.as_slice() != seq)
            .is_some_and(|(k, _)| k.starts_with(seq));
        match (exact, longer) {
            (Some(b), true) => Lookup::Both(b),
            (Some(b), false) => Lookup::Exact(b),
            (None, true) => Lookup::Prefix,
            (None, false) => Lookup::None,
        }
    }

    /// Binds `seq`.
    pub fn bind(&mut self, seq: &[u8], b: Binding) {
        if !seq.is_empty() {
            self.map.insert(seq.to_vec(), b);
        }
    }

    /// Removes the binding of `seq`. Returns whether there was one.
    pub fn unbind(&mut self, seq: &[u8]) -> bool {
        self.map.remove(seq).is_some()
    }

    /// The sequences bound to function `f` (or a name of the same
    /// function), in listing order.
    pub fn keys_of(&self, f: &str) -> Vec<Vec<u8>> {
        let same = same_function(f);
        self.map
            .iter()
            .filter(|(_, b)| matches!(b, Binding::Func(g) if *g == f || Some(*g) == same))
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// Unbinds every sequence bound to `f`.
    pub fn unbind_function(&mut self, f: &str) {
        self.map
            .retain(|_, b| !matches!(b, Binding::Func(g) if *g == f));
    }
}

/// The three keymaps.
#[derive(Clone, Debug)]
pub struct Keymaps {
    /// `emacs`
    pub emacs: Keymap,
    /// `vi-insert`
    pub vi_insert: Keymap,
    /// `vi-command`
    pub vi_command: Keymap,
}

impl Default for Keymaps {
    fn default() -> Self {
        Keymaps {
            emacs: build(EMACS, true),
            vi_insert: build(VI_INSERT, true),
            vi_command: build(VI_COMMAND, false),
        }
    }
}

impl Keymaps {
    /// The keymap `m`.
    pub fn get(&self, m: Map) -> &Keymap {
        match m {
            Map::Emacs => &self.emacs,
            Map::ViInsert => &self.vi_insert,
            Map::ViCommand => &self.vi_command,
        }
    }

    /// The keymap `m`, to change.
    pub fn get_mut(&mut self, m: Map) -> &mut Keymap {
        match m {
            Map::Emacs => &mut self.emacs,
            Map::ViInsert => &mut self.vi_insert,
            Map::ViCommand => &mut self.vi_command,
        }
    }
}

/// Bindings common to the three maps: the cursor and editing keys
/// terminals send.
const ARROWS: &[(&str, &str)] = &[
    ("\\eOD", "backward-char"),
    ("\\e[D", "backward-char"),
    ("\\eOC", "forward-char"),
    ("\\e[C", "forward-char"),
    ("\\eOA", "previous-history"),
    ("\\e[A", "previous-history"),
    ("\\eOB", "next-history"),
    ("\\e[B", "next-history"),
    ("\\eOH", "beginning-of-line"),
    ("\\e[H", "beginning-of-line"),
    ("\\e[1~", "beginning-of-line"),
    ("\\e[7~", "beginning-of-line"),
    ("\\eOF", "end-of-line"),
    ("\\e[F", "end-of-line"),
    ("\\e[4~", "end-of-line"),
    ("\\e[8~", "end-of-line"),
    ("\\e[3~", "delete-char"),
    ("\\e[1;3D", "backward-word"),
    ("\\e[1;5D", "backward-word"),
    ("\\e[1;3C", "forward-word"),
    ("\\e[1;5C", "forward-word"),
    ("\\e[3;5~", "kill-word"),
    ("\\e[5~", "history-search-backward"),
    ("\\e[6~", "history-search-forward"),
    ("\\e[2~", "overwrite-mode"),
];

const EMACS: &[(&str, &str)] = &[
    ("\\e[200~", "bracketed-paste-begin"),
    ("\\C-g", "abort"),
    ("\\C-x\\C-g", "abort"),
    ("\\e\\C-g", "abort"),
    ("\\C-j", "accept-line"),
    ("\\C-m", "accept-line"),
    ("\\C-b", "backward-char"),
    ("\\C-h", "backward-delete-char"),
    ("\\C-?", "backward-delete-char"),
    ("\\C-x\\C-?", "backward-kill-line"),
    ("\\e\\C-h", "backward-kill-word"),
    ("\\e\\C-?", "backward-kill-word"),
    ("\\eb", "backward-word"),
    ("\\e<", "beginning-of-history"),
    ("\\C-a", "beginning-of-line"),
    ("\\C-xe", "call-last-kbd-macro"),
    ("\\ec", "capitalize-word"),
    ("\\C-]", "character-search"),
    ("\\e\\C-]", "character-search-backward"),
    ("\\e\\C-l", "clear-display"),
    ("\\C-l", "clear-screen"),
    ("\\C-i", "complete"),
    ("\\e\\e", "complete"),
    ("\\e!", "complete-command"),
    ("\\e/", "complete-filename"),
    ("\\e@", "complete-hostname"),
    ("\\e{", "complete-into-braces"),
    ("\\e~", "complete-username"),
    ("\\e$", "complete-variable"),
    ("\\C-d", "delete-char"),
    ("\\e\\\\", "delete-horizontal-space"),
    ("\\e-", "digit-argument"),
    ("\\e0", "digit-argument"),
    ("\\e1", "digit-argument"),
    ("\\e2", "digit-argument"),
    ("\\e3", "digit-argument"),
    ("\\e4", "digit-argument"),
    ("\\e5", "digit-argument"),
    ("\\e6", "digit-argument"),
    ("\\e7", "digit-argument"),
    ("\\e8", "digit-argument"),
    ("\\e9", "digit-argument"),
    ("\\C-x\\C-v", "display-shell-version"),
    ("\\el", "downcase-word"),
    ("\\e\\C-i", "dynamic-complete-history"),
    ("\\C-x\\C-e", "edit-and-execute-command"),
    ("\\C-x)", "end-kbd-macro"),
    ("\\e>", "end-of-history"),
    ("\\C-e", "end-of-line"),
    ("\\C-x\\C-x", "exchange-point-and-mark"),
    ("\\ex", "execute-named-command"),
    ("\\C-f", "forward-char"),
    ("\\C-s", "forward-search-history"),
    ("\\ef", "forward-word"),
    ("\\eg", "glob-complete-word"),
    ("\\C-x*", "glob-expand-word"),
    ("\\C-xg", "glob-list-expansions"),
    ("\\e^", "history-expand-line"),
    ("\\e#", "insert-comment"),
    ("\\e*", "insert-completions"),
    ("\\e.", "insert-last-argument"),
    ("\\e_", "insert-last-argument"),
    ("\\C-k", "kill-line"),
    ("\\ed", "kill-word"),
    ("\\C-n", "next-history"),
    ("\\en", "non-incremental-forward-search-history"),
    ("\\ep", "non-incremental-reverse-search-history"),
    ("\\C-o", "operate-and-get-next"),
    ("\\C-x!", "possible-command-completions"),
    ("\\e=", "possible-completions"),
    ("\\e?", "possible-completions"),
    ("\\C-x/", "possible-filename-completions"),
    ("\\C-x@", "possible-hostname-completions"),
    ("\\C-x~", "possible-username-completions"),
    ("\\C-x$", "possible-variable-completions"),
    ("\\C-p", "previous-history"),
    ("\\C-q", "quoted-insert"),
    ("\\C-v", "quoted-insert"),
    ("\\C-x\\C-r", "re-read-init-file"),
    ("\\C-r", "reverse-search-history"),
    ("\\e\\C-r", "revert-line"),
    ("\\er", "revert-line"),
    ("\\C-@", "set-mark"),
    ("\\e ", "set-mark"),
    ("\\e\\C-b", "shell-backward-word"),
    ("\\e\\C-e", "shell-expand-line"),
    ("\\e\\C-f", "shell-forward-word"),
    ("\\e\\C-d", "shell-kill-word"),
    ("\\e\\C-t", "shell-transpose-words"),
    ("\\C-xs", "spell-correct-word"),
    ("\\C-x(", "start-kbd-macro"),
    ("\\e&", "tilde-expand"),
    ("\\C-t", "transpose-chars"),
    ("\\et", "transpose-words"),
    ("\\C-x\\C-u", "undo"),
    ("\\C-_", "undo"),
    ("\\C-u", "unix-line-discard"),
    ("\\C-w", "unix-word-rubout"),
    ("\\eu", "upcase-word"),
    ("\\C-y", "yank"),
    ("\\e\\C-y", "yank-nth-arg"),
    ("\\ey", "yank-pop"),
];

const VI_INSERT: &[(&str, &str)] = &[
    ("\\e[200~", "bracketed-paste-begin"),
    ("\\C-a", "self-insert"),
    ("\\C-b", "self-insert"),
    ("\\C-c", "self-insert"),
    ("\\C-e", "self-insert"),
    ("\\C-f", "self-insert"),
    ("\\C-g", "self-insert"),
    ("\\C-k", "self-insert"),
    ("\\C-l", "self-insert"),
    ("\\C-o", "self-insert"),
    ("\\C-q", "self-insert"),
    ("\\C-x", "self-insert"),
    ("\\C-z", "self-insert"),
    ("\\C-\\\\", "self-insert"),
    ("\\C-]", "self-insert"),
    ("\\C-^", "self-insert"),
    ("\\C-j", "accept-line"),
    ("\\C-m", "accept-line"),
    ("\\C-h", "backward-delete-char"),
    ("\\C-?", "backward-delete-char"),
    ("\\C-i", "complete"),
    ("\\C-s", "forward-search-history"),
    ("\\C-n", "menu-complete"),
    ("\\C-p", "menu-complete-backward"),
    ("\\C-v", "quoted-insert"),
    ("\\C-r", "reverse-search-history"),
    ("\\C-t", "transpose-chars"),
    ("\\C-u", "unix-line-discard"),
    ("\\C-d", "vi-eof-maybe"),
    ("\\e", "vi-movement-mode"),
    ("\\C-_", "vi-undo"),
    ("\\C-w", "vi-unix-word-rubout"),
    ("\\C-y", "yank"),
];

const VI_COMMAND: &[(&str, &str)] = &[
    ("\\C-g", "abort"),
    ("\\C-j", "accept-line"),
    ("\\C-m", "accept-line"),
    ("\\C-h", "backward-char"),
    ("h", "backward-char"),
    ("*", "bash-vi-complete"),
    ("=", "bash-vi-complete"),
    ("\\\\", "bash-vi-complete"),
    ("0", "beginning-of-line"),
    ("\\C-l", "clear-screen"),
    ("$", "end-of-line"),
    (" ", "forward-char"),
    ("l", "forward-char"),
    ("\\C-s", "forward-search-history"),
    ("#", "insert-comment"),
    ("\\C-k", "kill-line"),
    ("\\C-n", "next-history"),
    ("+", "next-history"),
    ("j", "next-history"),
    ("\\C-p", "previous-history"),
    ("-", "previous-history"),
    ("k", "previous-history"),
    ("\\C-q", "quoted-insert"),
    ("\\C-v", "quoted-insert"),
    ("\\C-r", "reverse-search-history"),
    ("U", "revert-line"),
    ("\\C-t", "transpose-chars"),
    ("\\C-u", "unix-line-discard"),
    ("A", "vi-append-eol"),
    ("a", "vi-append-mode"),
    ("1", "vi-arg-digit"),
    ("2", "vi-arg-digit"),
    ("3", "vi-arg-digit"),
    ("4", "vi-arg-digit"),
    ("5", "vi-arg-digit"),
    ("6", "vi-arg-digit"),
    ("7", "vi-arg-digit"),
    ("8", "vi-arg-digit"),
    ("9", "vi-arg-digit"),
    ("~", "vi-change-case"),
    ("r", "vi-change-char"),
    ("C", "vi-change-to"),
    ("c", "vi-change-to"),
    (",", "vi-char-search"),
    (";", "vi-char-search"),
    ("F", "vi-char-search"),
    ("T", "vi-char-search"),
    ("f", "vi-char-search"),
    ("t", "vi-char-search"),
    ("|", "vi-column"),
    ("x", "vi-delete"),
    ("D", "vi-delete-to"),
    ("d", "vi-delete-to"),
    ("v", "vi-edit-and-execute-command"),
    ("E", "vi-end-word"),
    ("e", "vi-end-word"),
    ("\\C-d", "vi-eof-maybe"),
    ("G", "vi-fetch-history"),
    ("^", "vi-first-print"),
    ("`", "vi-goto-mark"),
    ("I", "vi-insert-beg"),
    ("i", "vi-insertion-mode"),
    ("%", "vi-match"),
    ("W", "vi-next-word"),
    ("w", "vi-next-word"),
    ("B", "vi-prev-word"),
    ("b", "vi-prev-word"),
    ("P", "vi-put"),
    ("p", "vi-put"),
    (".", "vi-redo"),
    ("R", "vi-replace"),
    ("X", "vi-rubout"),
    ("/", "vi-search"),
    ("?", "vi-search"),
    ("N", "vi-search-again"),
    ("n", "vi-search-again"),
    ("m", "vi-set-mark"),
    ("S", "vi-subst"),
    ("s", "vi-subst"),
    ("&", "vi-tilde-expand"),
    ("\\C-_", "vi-undo"),
    ("u", "vi-undo"),
    ("\\C-w", "vi-unix-word-rubout"),
    ("_", "vi-yank-arg"),
    ("Y", "vi-yank-to"),
    ("y", "vi-yank-to"),
    ("\\C-y", "yank"),
];

fn build(table: &[(&str, &str)], self_insert: bool) -> Keymap {
    let mut k = Keymap::default();
    for (seq, f) in ARROWS.iter().chain(table) {
        let f = function(f.as_bytes()).unwrap_or("abort");
        k.bind(&parse_keyseq(seq.as_bytes()), Binding::Func(f));
    }
    if self_insert {
        for c in (0x20u8..0x7f).chain(0x80..=0xff) {
            k.bind(&[c], Binding::Func("self-insert"));
        }
    }
    if table.as_ptr() == EMACS.as_ptr() {
        // `M-A` is `M-a`, `C-x A` is `C-x a`.
        for c in b'A'..=b'Z' {
            k.bind(&[0x18, c], Binding::Func("do-lowercase-version"));
            if c != b'O' {
                k.bind(&[0x1b, c], Binding::Func("do-lowercase-version"));
            }
        }
    }
    k
}

// ---- the inputrc notation ----------------------------------------------------------

/// Translates the escapes of a key sequence or macro as written between
/// quotes in an inputrc file (`\C-x`, `\M-x`, `\e`, `\n`, `\177`, `\x7f`).
/// `\M-x` is the meta character (`x` with its eighth bit set), as
/// readline has it by default.
pub fn parse_keyseq(s: &[u8]) -> Vec<u8> {
    parse_keyseq_with(s, false)
}

/// [`parse_keyseq`]; with `meta_prefix` (`convert-meta` or
/// `force-meta-prefix` on), `\M-x` is `ESC x`.
pub fn parse_keyseq_with(s: &[u8], meta_prefix: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut ctrl = false;
    let mut meta = false;
    while i < s.len() {
        let mut c = s[i];
        i += 1;
        if c == b'\\' && i < s.len() {
            let e = s[i];
            i += 1;
            match e {
                b'C' if s.get(i) == Some(&b'-') => {
                    i += 1;
                    ctrl = true;
                    continue;
                }
                b'M' if s.get(i) == Some(&b'-') => {
                    i += 1;
                    meta = true;
                    continue;
                }
                b'e' => c = 0x1b,
                b'a' => c = 7,
                b'b' => c = 8,
                b'd' => c = 0x7f,
                b'f' => c = 12,
                b'n' => c = b'\n',
                b'r' => c = b'\r',
                b't' => c = b'\t',
                b'v' => c = 11,
                b'0'..=b'7' => {
                    let mut n = u32::from(e - b'0');
                    let mut k = 0;
                    while k < 2 && i < s.len() && (b'0'..=b'7').contains(&s[i]) {
                        n = n * 8 + u32::from(s[i] - b'0');
                        i += 1;
                        k += 1;
                    }
                    c = (n & 0xff) as u8;
                }
                b'x' => {
                    let mut n = 0u32;
                    let mut k = 0;
                    while k < 2 && i < s.len() && s[i].is_ascii_hexdigit() {
                        n = n * 16 + (s[i] as char).to_digit(16).unwrap_or(0);
                        i += 1;
                        k += 1;
                    }
                    c = if k == 0 { b'x' } else { n as u8 };
                }
                other => c = other,
            }
        }
        if ctrl {
            ctrl = false;
            c = if c == b'?' {
                0x7f
            } else {
                c.to_ascii_uppercase() & 0x1f
            };
        }
        if meta {
            meta = false;
            if meta_prefix {
                out.push(0x1b);
            } else {
                c |= 0x80;
            }
        }
        out.push(c);
    }
    out
}

/// A key name as written before `:` without quotes (`Control-u`,
/// `Meta-Rubout`, `C-x`, `TAB`).
pub fn parse_keyname(name: &[u8]) -> Vec<u8> {
    let mut rest = name;
    let mut ctrl = false;
    let mut meta = false;
    loop {
        let lower = rest.to_ascii_lowercase();
        if lower.starts_with(b"control-") {
            ctrl = true;
            rest = &rest[8..];
        } else if lower.starts_with(b"c-") && rest.len() > 2 {
            ctrl = true;
            rest = &rest[2..];
        } else if lower.starts_with(b"meta-") {
            meta = true;
            rest = &rest[5..];
        } else if lower.starts_with(b"m-") && rest.len() > 2 {
            meta = true;
            rest = &rest[2..];
        } else {
            break;
        }
    }
    let mut c = match rest.to_ascii_lowercase().as_slice() {
        b"rubout" | b"del" => 0x7f,
        b"escape" | b"esc" => 0x1b,
        b"lfd" | b"newline" => b'\n',
        b"ret" | b"return" => b'\r',
        b"spc" | b"space" => b' ',
        b"tab" => b'\t',
        _ => {
            // `\C-a` style escapes work here too.
            let p = parse_keyseq(rest);
            if p.len() != 1 || ctrl || meta {
                match p.first() {
                    Some(&c) if p.len() == 1 || ctrl || meta => c,
                    _ => return p,
                }
            } else {
                return p;
            }
        }
    };
    if ctrl {
        c = if c == b'?' {
            0x7f
        } else {
            c.to_ascii_uppercase() & 0x1f
        };
    }
    // `Meta-x` is always the meta character, as in readline.
    if meta {
        c |= 0x80;
    }
    vec![c]
}

/// A key sequence in the notation `bind -p` prints (`\C-x\C-r`, `\e[A`,
/// `\\`, `\377`).
pub fn keyseq_text(seq: &[u8]) -> String {
    let mut s = String::new();
    for &c in seq {
        match c {
            0x1b => s.push_str("\\e"),
            0x7f => s.push_str("\\C-?"),
            0..=0x1f => {
                s.push_str("\\C-");
                let u = (c | 0x40).to_ascii_lowercase();
                if u == b'\\' || u == b'"' {
                    s.push('\\');
                }
                s.push(u as char);
            }
            b'\\' | b'"' => {
                s.push('\\');
                s.push(c as char);
            }
            0x80..=0xff => s.push_str(&format!("\\{c:03o}")),
            _ => s.push(c as char),
        }
    }
    s
}

/// A macro's text as `bind -s` prints it.
pub fn macro_text(m: &[u8]) -> String {
    let mut s = String::new();
    for &c in m {
        match c {
            0x1b => s.push_str("\\e"),
            0x7f => s.push_str("\\C-?"),
            b'\t' => s.push_str("\\t"),
            b'\n' => s.push_str("\\n"),
            b'\r' => s.push_str("\\r"),
            0..=0x1f => {
                s.push_str("\\C-");
                s.push((c | 0x40).to_ascii_lowercase() as char);
            }
            b'\\' | b'"' => {
                s.push('\\');
                s.push(c as char);
            }
            0x80..=0xff => s.push_str(&format!("\\{c:03o}")),
            _ => s.push(c as char),
        }
    }
    s
}

// ---- readline variables ------------------------------------------------------------

/// Readline's boolean variables and their defaults (as bash 5.3 shows
/// them in a UTF-8 locale).
pub const BOOL_VARS: &[(&str, bool)] = &[
    ("bind-tty-special-chars", true),
    ("blink-matching-paren", false),
    ("byte-oriented", false),
    ("colored-completion-prefix", false),
    ("colored-stats", false),
    ("completion-ignore-case", false),
    ("completion-map-case", false),
    ("convert-meta", false),
    ("disable-completion", false),
    ("echo-control-characters", true),
    ("enable-active-region", true),
    ("enable-bracketed-paste", true),
    ("enable-keypad", false),
    ("enable-meta-key", true),
    ("expand-tilde", false),
    ("force-meta-prefix", false),
    ("history-preserve-point", false),
    ("horizontal-scroll-mode", false),
    ("input-meta", true),
    ("mark-directories", true),
    ("mark-modified-lines", false),
    ("mark-symlinked-directories", false),
    ("match-hidden-files", true),
    ("menu-complete-display-prefix", false),
    ("meta-flag", true),
    ("output-meta", true),
    ("page-completions", true),
    ("prefer-visible-bell", true),
    ("print-completions-horizontally", false),
    ("revert-all-at-newline", false),
    ("search-ignore-case", false),
    ("show-all-if-ambiguous", false),
    ("show-all-if-unmodified", false),
    ("show-mode-in-prompt", false),
    ("skip-completed-text", false),
    ("visible-stats", false),
];

/// Readline's other variables and their defaults (`keymap` and
/// `editing-mode` are computed).
pub const STRING_VARS: &[(&str, &str)] = &[
    ("active-region-end-color", "\\e[27m"),
    ("active-region-start-color", "\\e[7m"),
    ("bell-style", "audible"),
    ("comment-begin", "#"),
    ("completion-display-width", "-1"),
    ("completion-prefix-display-length", "0"),
    ("completion-query-items", "100"),
    ("editing-mode", "emacs"),
    ("emacs-mode-string", "@"),
    ("history-size", "-1"),
    ("isearch-terminators", ""),
    ("keymap", "emacs"),
    ("keyseq-timeout", "500"),
    ("vi-cmd-mode-string", "(cmd)"),
    ("vi-ins-mode-string", "(ins)"),
];

/// The values of readline's variables.
#[derive(Clone, Debug)]
pub struct Vars {
    /// Booleans, by name.
    pub bools: BTreeMap<&'static str, bool>,
    /// The others, by name.
    pub strings: BTreeMap<&'static str, String>,
}

impl Default for Vars {
    fn default() -> Self {
        Vars {
            bools: BOOL_VARS.iter().copied().collect(),
            strings: STRING_VARS
                .iter()
                .map(|(k, v)| (*k, (*v).to_string()))
                .collect(),
        }
    }
}

impl Vars {
    /// A boolean variable.
    pub fn on(&self, name: &str) -> bool {
        self.bools.get(name).copied().unwrap_or(false)
    }

    /// A string variable.
    pub fn string(&self, name: &str) -> &str {
        self.strings.get(name).map_or("", String::as_str)
    }

    /// Whether `\M-x` in a key sequence means `ESC x` (`convert-meta`
    /// or `force-meta-prefix`).
    pub fn meta_prefix(&self) -> bool {
        self.on("convert-meta") || self.on("force-meta-prefix")
    }

    /// A numeric variable, or `default`.
    pub fn number(&self, name: &str, default: i64) -> i64 {
        self.string(name).trim().parse().unwrap_or(default)
    }

    /// Sets variable `name` (case does not matter). Returns `false` for
    /// an unknown name.
    pub fn set(&mut self, name: &str, value: &str) -> bool {
        let lname = name.to_ascii_lowercase();
        if let Some((k, _)) = BOOL_VARS.iter().find(|(k, _)| *k == lname) {
            let v = value.to_ascii_lowercase();
            let on = v.is_empty() || v == "on" || v == "1";
            self.bools.insert(k, on);
            // Two names of one variable.
            match *k {
                "input-meta" => self.bools.insert("meta-flag", on),
                "meta-flag" => self.bools.insert("input-meta", on),
                _ => None,
            };
            return true;
        }
        if let Some((k, _)) = STRING_VARS.iter().find(|(k, _)| *k == lname) {
            let v = match *k {
                "bell-style" => match value.to_ascii_lowercase().as_str() {
                    "none" | "off" => "none",
                    "visible" => "visible",
                    _ => "audible",
                }
                .to_string(),
                "editing-mode" | "keymap" => value.to_ascii_lowercase(),
                _ => value.to_string(),
            };
            self.strings.insert(k, v);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyseq_notation() {
        assert_eq!(parse_keyseq(b"\\C-x\\C-r"), b"\x18\x12");
        assert_eq!(parse_keyseq(b"\\M-f"), b"\xe6");
        assert_eq!(parse_keyseq_with(b"\\M-f", true), b"\x1bf");
        assert_eq!(parse_keyseq(b"\\M-\\C-e"), b"\x85");
        assert_eq!(parse_keyseq(b"\\e[A"), b"\x1b[A");
        assert_eq!(parse_keyseq(b"\\C-?"), b"\x7f");
        assert_eq!(parse_keyseq(b"\\177\\x41\\\\\\\""), b"\x7fA\\\"");
        assert_eq!(parse_keyseq_with(b"\\C-\\M-a", true), b"\x1b\x01");
        assert_eq!(parse_keyname(b"Control-u"), b"\x15");
        assert_eq!(parse_keyname(b"Meta-Rubout"), b"\xff");
        assert_eq!(parse_keyname(b"C-x"), b"\x18");
        assert_eq!(parse_keyname(b"TAB"), b"\t");
        assert_eq!(parse_keyname(b"a"), b"a");
        assert_eq!(keyseq_text(b"\x18\x12"), "\\C-x\\C-r");
        assert_eq!(keyseq_text(b"\x1b[A"), "\\e[A");
        assert_eq!(keyseq_text(b"\\"), "\\\\");
        assert_eq!(keyseq_text(b"\x7f\xff \x1c"), "\\C-?\\377 \\C-\\\\");
    }

    #[test]
    fn lookups() {
        let k = Keymaps::default();
        assert_eq!(
            k.emacs.lookup(b"\x01"),
            Lookup::Exact(Binding::Func("beginning-of-line"))
        );
        assert_eq!(k.emacs.lookup(b"\x1b"), Lookup::Prefix);
        assert_eq!(k.emacs.lookup(b"\x1b["), Lookup::Prefix);
        assert_eq!(
            k.emacs.lookup(b"\x1b[A"),
            Lookup::Exact(Binding::Func("previous-history"))
        );
        assert_eq!(k.emacs.lookup(b"\x1b[Z"), Lookup::None);
        assert_eq!(
            k.vi_insert.lookup(b"\x1b"),
            Lookup::Both(Binding::Func("vi-movement-mode"))
        );
        assert_eq!(
            k.vi_command.lookup(b"w"),
            Lookup::Exact(Binding::Func("vi-next-word"))
        );
        assert_eq!(
            k.emacs.keys_of("abort"),
            vec![b"\x07".to_vec(), b"\x18\x07".to_vec(), b"\x1b\x07".to_vec()]
        );
        assert!(FUNCTIONS.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(FUNCTIONS.len(), 176);
    }

    #[test]
    fn variables() {
        let mut v = Vars::default();
        assert!(!v.on("completion-ignore-case"));
        assert!(v.set("Completion-Ignore-Case", "On"));
        assert!(v.on("completion-ignore-case"));
        assert!(v.set("mark-directories", "off"));
        assert!(!v.on("mark-directories"));
        assert!(v.set("bell-style", "visible"));
        assert_eq!(v.string("bell-style"), "visible");
        assert!(!v.set("nosuch", "on"));
    }
}
