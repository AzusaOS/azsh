//! File-type and suffix colors for ls. Apply styles at output time so
//! escape sequences don't affect sorting, column widths, or quoting.
use super::{FileType, Metadata, MetadataExt, err, fs, getenv};
use std::cell::Cell;
use std::collections::HashMap;

pub(super) struct Colors {
    codes: HashMap<[u8; 2], Vec<u8>>,
    suffixes: Vec<(Vec<u8>, Vec<u8>)>,
    started: Cell<bool>,
}

impl Colors {
    pub(super) fn load() -> Option<Self> {
        let config = getenv(b"LS_COLORS").unwrap_or_default();
        if config.is_empty() && !color_terminal() {
            return None;
        }
        let mut colors = Self {
            codes: HashMap::new(),
            suffixes: Vec::new(),
            started: Cell::new(false),
        };
        colors.parse(b"lc=\\e[:rc=m:rs=0:di=01;34:ln=01;36:pi=33:so=01;35:bd=01;33:cd=01;33:ex=01;32:su=37;41:sg=30;43:tw=30;42:ow=34;42:st=37;44")?;
        if colors.parse(&config).is_none() {
            err("ls", "unparsable value for LS_COLORS environment variable");
            return None;
        }
        Some(colors)
    }

    fn parse(&mut self, mut config: &[u8]) -> Option<()> {
        while !config.is_empty() {
            if let Some(rest) = config.strip_prefix(b":") {
                config = rest;
                continue;
            }
            let key = field(&mut config, b'=')?;
            let value = field(&mut config, b':')?;
            if let Some(suffix) = key.strip_prefix(b"*") {
                self.suffixes.push((suffix.to_vec(), value));
            } else {
                let key: [u8; 2] = key.try_into().ok()?;
                if !matches!(
                    &key,
                    b"lc"
                        | b"rc"
                        | b"rs"
                        | b"di"
                        | b"ln"
                        | b"pi"
                        | b"so"
                        | b"bd"
                        | b"cd"
                        | b"ex"
                        | b"su"
                        | b"sg"
                        | b"tw"
                        | b"ow"
                        | b"st"
                        | b"no"
                        | b"fi"
                        | b"or"
                        | b"mi"
                        | b"mh"
                        | b"ca"
                        | b"ec"
                        | b"do"
                        | b"cl"
                ) {
                    return None;
                }
                self.codes.insert(key, value);
            }
        }
        Some(())
    }

    fn get(&self, key: &[u8; 2]) -> Option<&[u8]> {
        self.codes.get(key).map(Vec::as_slice)
    }

    fn enabled(&self, key: &[u8; 2]) -> bool {
        self.get(key)
            .is_some_and(|c| !matches!(c, b"" | b"0" | b"00"))
    }

    fn style(&self, name: &[u8], m: &Metadata) -> Option<&[u8]> {
        let mode = m.raw_mode();
        let key = match m.file_type() {
            FileType::Directory if mode & 0o1002 == 0o1002 && self.enabled(b"tw") => b"tw",
            FileType::Directory if mode & 2 != 0 && self.enabled(b"ow") => b"ow",
            FileType::Directory if mode & 0o1000 != 0 && self.enabled(b"st") => b"st",
            FileType::Directory => b"di",
            FileType::Symlink => b"ln",
            FileType::Fifo => b"pi",
            FileType::Socket => b"so",
            FileType::BlockDevice => b"bd",
            FileType::CharDevice => b"cd",
            _ if mode & 0o4000 != 0 && self.enabled(b"su") => b"su",
            _ if mode & 0o2000 != 0 && self.enabled(b"sg") => b"sg",
            _ if mode & 0o111 != 0 && self.enabled(b"ex") => b"ex",
            _ if m.links() > 1 && self.enabled(b"mh") => b"mh",
            _ => {
                for (suffix, code) in self.suffixes.iter().rev() {
                    if name.len() >= suffix.len()
                        && name[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
                    {
                        return Some(code);
                    }
                }
                b"fi"
            }
        };
        self.get(key)
    }

    pub(super) fn entry_style(&self, entry: &super::Entry) -> Option<&[u8]> {
        let m = entry.meta.as_ref()?;
        if m.is_symlink() {
            let follow = self.get(b"ln") == Some(b"target");
            if follow || self.enabled(b"or") {
                match fs::metadata(&entry.path[..]) {
                    Ok(t) if follow => return self.style(&entry.name, &t),
                    Err(_) => return self.get(b"or"),
                    _ => {}
                }
            }
        }
        self.style(&entry.name, m)
    }

    pub(super) fn target_style(&self, path: &[u8], target: &[u8]) -> Option<&[u8]> {
        if self.get(b"ln") != Some(b"target") && !self.enabled(b"or") && !self.enabled(b"mi") {
            return None;
        }
        match fs::metadata(path) {
            Ok(m) => self.style(target, &m),
            Err(_) => self.get(b"mi").or_else(|| self.get(b"or")),
        }
    }

    fn sequence(&self, out: &mut Vec<u8>, style: &[u8]) {
        out.extend_from_slice(&self.codes[b"lc"]);
        out.extend_from_slice(style);
        out.extend_from_slice(&self.codes[b"rc"]);
    }

    fn reset(&self, out: &mut Vec<u8>) {
        if let Some(end) = self.get(b"ec") {
            out.extend_from_slice(end);
        } else {
            self.sequence(out, &self.codes[b"rs"]);
        }
    }

    pub(super) fn paint(&self, out: &mut Vec<u8>, style: &[u8], quoted: &[u8]) {
        if !self.started.replace(true) {
            self.reset(out);
        }
        self.sequence(out, style);
        out.extend_from_slice(quoted);
        self.reset(out);
    }

    pub(super) fn finish(&self, out: &mut Vec<u8>) {
        if self.started.get() && (self.codes[b"lc"] != b"\x1b[" || self.codes[b"rc"] != b"m") {
            self.sequence(out, b"");
        }
    }
}

/// Consume one escaped key or value. A colon or equals sign escaped with
/// a backslash belongs to the field instead of ending it.
fn field(config: &mut &[u8], delimiter: u8) -> Option<Vec<u8>> {
    let mut raw = Vec::new();
    while let Some((&c, rest)) = config.split_first() {
        *config = rest;
        if c == delimiter {
            return Some(crate::params::ansi_c_decode(&raw));
        }
        if c == b'\\' || c == b'^' {
            let (&next, rest) = config.split_first()?;
            *config = rest;
            if c == b'^' {
                raw.push(if next == b'?' { 127 } else { next & 31 });
            } else {
                if !matches!(next, b':' | b'=' | b'^') {
                    raw.push(c);
                }
                raw.push(next);
            }
        } else {
            raw.push(c);
        }
    }
    (delimiter == b':').then(|| crate::params::ansi_c_decode(&raw))
}

fn color_terminal() -> bool {
    if getenv(b"COLORTERM").is_some_and(|s| !s.is_empty()) {
        return true;
    }
    let term = getenv(b"TERM").unwrap_or_default();
    let family = term.split(|&b| b == b'-').next().unwrap_or_default();
    matches!(
        family,
        b"xterm"
            | b"linux"
            | b"screen"
            | b"tmux"
            | b"rxvt"
            | b"ansi"
            | b"konsole"
            | b"alacritty"
            | b"kitty"
            | b"st"
            | b"foot"
            | b"wezterm"
            | b"cygwin"
            | b"putty"
    ) || term.ends_with(b"color")
}
