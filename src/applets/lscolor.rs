//! `ls --color`, as GNU `ls`: the indicators of `LS_COLORS` (or GNU's
//! built-in defaults when it is unset or empty, and `COLORTERM` or a
//! known `TERM` says the terminal has colors), the `*suffix` entries,
//! and the escapes around each name.

use super::{err, getenv, quote};
use std::cell::Cell;

/// The indicator names of `LS_COLORS`, in GNU's order.
const NAMES: [&[u8]; 24] = [
    b"lc", b"rc", b"ec", b"rs", b"no", b"fi", b"di", b"ln", b"pi", b"so", b"bd", b"cd", b"mi",
    b"or", b"ex", b"do", b"su", b"sg", b"st", b"ow", b"tw", b"ca", b"mh", b"cl",
];

/// An indicator, by its index in [`NAMES`] (all of them, doors and
/// capabilities included, though Linux has no doors and azsh does not
/// read capabilities).
#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Ind {
    Left = 0,
    Right,
    End,
    Reset,
    Norm,
    File,
    Dir,
    Link,
    Fifo,
    Sock,
    Blk,
    Chr,
    Missing,
    Orphan,
    Exec,
    Door,
    Setuid,
    Setgid,
    Sticky,
    OtherWritable,
    StickyOtherWritable,
    Cap,
    MultiHardlink,
    ClrToEol,
}

/// The `TERM` patterns of GNU's color database (coreutils 9.11).
const TERMS: &[&[u8]] = &[
    b"Eterm",
    b"ansi",
    b"*color*",
    b"con[0-9]*x[0-9]*",
    b"cons25",
    b"console",
    b"cygwin",
    b"*direct*",
    b"dtterm",
    b"gnome",
    b"hurd",
    b"jfbterm",
    b"konsole",
    b"kterm",
    b"linux",
    b"linux-c",
    b"mlterm",
    b"putty",
    b"rxvt*",
    b"screen*",
    b"st",
    b"terminator",
    b"tmux*",
    b"vt100",
    b"vt220",
    b"xterm*",
];

/// A `*suffix=seq` entry.
struct Ext {
    suffix: Vec<u8>,
    seq: Vec<u8>,
    /// Compared with its case (another entry differs only by case).
    exact: bool,
    /// Left out (a duplicate).
    ignored: bool,
}

/// What a file is, for its color.
pub(super) struct FileInfo<'a> {
    /// The name (for the suffix).
    pub name: &'a [u8],
    /// `st_mode`, `None` when it could not be read.
    pub mode: Option<u32>,
    /// `st_nlink`.
    pub nlink: u64,
    /// A link whose target is there (`None`: not looked at).
    pub linkok: Option<bool>,
    /// The mode of the target of a link, when looked at.
    pub linkmode: Option<u32>,
}

/// The colors in effect.
pub(super) struct Colors {
    ind: [Option<Vec<u8>>; 24],
    ext: Vec<Ext>,
    /// `ln=target`: links take the color of what they point to.
    pub referent: bool,
    /// Something was written: the first write resets the colors.
    used: Cell<bool>,
}

fn default_indicators() -> [Option<Vec<u8>>; 24] {
    let d: [Option<&[u8]>; 24] = [
        Some(b"\x1b["),
        Some(b"m"),
        None,
        Some(b"0"),
        None,
        None,
        Some(b"01;34"),
        Some(b"01;36"),
        Some(b"33"),
        Some(b"01;35"),
        Some(b"01;33"),
        Some(b"01;33"),
        None,
        None,
        Some(b"01;32"),
        Some(b"01;35"),
        Some(b"37;41"),
        Some(b"30;43"),
        Some(b"37;44"),
        Some(b"34;42"),
        Some(b"30;42"),
        None,
        None,
        Some(b"\x1b[K"),
    ];
    d.map(|s| s.map(<[u8]>::to_vec))
}

/// GNU's `get_funky_string`: a value up to `:` (or `=` when
/// `equals_end`), with `\` and `^` escapes. `None` on a bad escape.
fn funky(s: &[u8], p: &mut usize, equals_end: bool) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    loop {
        match at(*p) {
            b':' | 0 => return Some(out),
            b'=' if equals_end => return Some(out),
            b'\\' => {
                *p += 1;
                let c = at(*p);
                match c {
                    b'0'..=b'7' => {
                        let mut num = 0u8;
                        while let c @ b'0'..=b'7' = at(*p) {
                            num = num.wrapping_shl(3).wrapping_add(c - b'0');
                            *p += 1;
                        }
                        out.push(num);
                        continue;
                    }
                    b'x' | b'X' => {
                        *p += 1;
                        let mut num = 0u8;
                        while let Some(d) = (at(*p) as char).to_digit(16) {
                            num = num.wrapping_shl(4).wrapping_add(d as u8);
                            *p += 1;
                        }
                        out.push(num);
                        continue;
                    }
                    0 => return None,
                    _ => out.push(match c {
                        b'a' => 7,
                        b'b' => 8,
                        b'e' => 27,
                        b'f' => 12,
                        b'n' => b'\n',
                        b'r' => b'\r',
                        b't' => b'\t',
                        b'v' => 11,
                        b'?' => 127,
                        b'_' => b' ',
                        c => c,
                    }),
                }
                *p += 1;
            }
            b'^' => {
                *p += 1;
                match at(*p) {
                    c @ b'@'..=b'~' => out.push(c & 0o37),
                    b'?' => out.push(127),
                    _ => return None,
                }
                *p += 1;
            }
            c => {
                out.push(c);
                *p += 1;
            }
        }
    }
}

/// Whether the terminal is one GNU's database knows has colors.
fn known_term() -> bool {
    let Some(term) = getenv(b"TERM").filter(|t| !t.is_empty()) else {
        return false;
    };
    TERMS
        .iter()
        .any(|p| crate::glob::matches_with(p, &term, Default::default()))
}

impl Colors {
    /// The colors for `ls`, `None` when they are off (`LS_COLORS`
    /// unparsable, or unset with no color terminal).
    pub fn from_env() -> Option<Colors> {
        let mut c = Colors {
            ind: default_indicators(),
            ext: Vec::new(),
            referent: false,
            used: Cell::new(false),
        };
        let spec = getenv(b"LS_COLORS").filter(|s| !s.is_empty());
        let Some(s) = spec else {
            let colorterm = getenv(b"COLORTERM").is_some_and(|v| !v.is_empty());
            return (colorterm || known_term()).then_some(c);
        };
        let mut p = 0;
        let ok = loop {
            match s.get(p) {
                None => break true,
                Some(b':') => p += 1,
                Some(b'*') => {
                    p += 1;
                    let Some(suffix) = funky(&s, &mut p, true) else {
                        break false;
                    };
                    if s.get(p) != Some(&b'=') {
                        break false;
                    }
                    p += 1;
                    let Some(seq) = funky(&s, &mut p, false) else {
                        break false;
                    };
                    c.ext.insert(
                        0,
                        Ext {
                            suffix,
                            seq,
                            exact: false,
                            ignored: false,
                        },
                    );
                }
                Some(_) => {
                    let Some(label) = s.get(p..p + 2) else {
                        break false;
                    };
                    p += 2;
                    if s.get(p) != Some(&b'=') {
                        break false;
                    }
                    p += 1;
                    let Some(i) = NAMES.iter().position(|n| *n == label) else {
                        err("ls", format!("unrecognized prefix: {}", quote(label)));
                        break false;
                    };
                    let Some(v) = funky(&s, &mut p, false) else {
                        break false;
                    };
                    c.ind[i] = Some(v);
                }
            }
        };
        if !ok {
            err("ls", "unparsable value for LS_COLORS environment variable");
            return None;
        }
        // As GNU: of suffixes that differ only by case, those with the
        // same color are one (compared without case), others are exact.
        for i in 0..c.ext.len() {
            let mut case_ignored = false;
            for j in i + 1..c.ext.len() {
                let (a, b) = (&c.ext[i], &c.ext[j]);
                if a.ignored || b.ignored || a.suffix.len() != b.suffix.len() {
                    continue;
                }
                if a.suffix == b.suffix {
                    c.ext[j].ignored = true;
                } else if a.suffix.eq_ignore_ascii_case(&b.suffix) {
                    if case_ignored {
                        c.ext[j].ignored = true;
                    } else if a.seq == b.seq {
                        c.ext[j].ignored = true;
                        case_ignored = true;
                    } else {
                        c.ext[i].exact = true;
                        c.ext[j].exact = true;
                    }
                }
            }
        }
        if c.ind[Ind::Link as usize].as_deref() == Some(b"target") {
            c.referent = true;
        }
        Some(c)
    }

    /// GNU's `is_colored`: set, and not `0` or `00`.
    pub fn is_colored(&self, i: Ind) -> bool {
        !matches!(
            self.ind[i as usize].as_deref(),
            None | Some(b"" | b"0" | b"00")
        )
    }

    /// Whether links must be followed to color them (GNU's
    /// `check_symlink_mode`).
    pub fn check_links(&self, long: bool) -> bool {
        self.is_colored(Ind::Orphan)
            || (self.is_colored(Ind::Exec) && self.referent)
            || (self.is_colored(Ind::Missing) && long)
    }

    fn put(&self, out: &mut Vec<u8>, i: Ind) {
        if !self.used.replace(true) {
            self.non_filename(out);
        }
        if let Some(s) = &self.ind[i as usize] {
            out.extend_from_slice(s);
        }
    }

    fn put_seq(&self, out: &mut Vec<u8>, s: &[u8]) {
        if !self.used.replace(true) {
            self.non_filename(out);
        }
        out.extend_from_slice(s);
    }

    /// GNU's `prep_non_filename_text`: back to the normal colors.
    pub fn non_filename(&self, out: &mut Vec<u8>) {
        if self.ind[Ind::End as usize].is_some() {
            self.put(out, Ind::End);
        } else {
            self.put(out, Ind::Left);
            self.put(out, Ind::Reset);
            self.put(out, Ind::Right);
        }
    }

    /// GNU's `set_normal_color`, at the start of each entry.
    pub fn set_normal(&self, out: &mut Vec<u8>) {
        if self.is_colored(Ind::Norm) {
            self.put(out, Ind::Left);
            self.put(out, Ind::Norm);
            self.put(out, Ind::Right);
        }
    }

    /// Writes the start of color `seq` (GNU's `print_color_indicator`).
    pub fn start(&self, out: &mut Vec<u8>, seq: &[u8]) {
        if self.is_colored(Ind::Norm) {
            self.put(out, Ind::Left);
            self.put(out, Ind::Right);
        }
        self.put(out, Ind::Left);
        self.put_seq(out, seq);
        self.put(out, Ind::Right);
    }

    /// Whether a name gets the reset after it: it has a color, or the
    /// normal color is set.
    pub fn resets(&self, seq: Option<&[u8]>) -> bool {
        seq.is_some() || self.is_colored(Ind::Norm)
    }

    /// The clear to the end of the line, for a name that may wrap.
    pub fn clear_to_eol(&self, out: &mut Vec<u8>) {
        self.put(out, Ind::ClrToEol);
    }

    /// What ends the output: a restore when the colors were used and the
    /// left and right sequences are not the usual ones.
    pub fn finish(&self, out: &mut Vec<u8>) {
        if !self.used.get() {
            return;
        }
        let usual = self.ind[Ind::Left as usize].as_deref() == Some(b"\x1b[")
            && self.ind[Ind::Right as usize].as_deref() == Some(b"m");
        if !usual {
            self.put(out, Ind::Left);
            self.put(out, Ind::Right);
        }
    }

    /// The color of a file (GNU's `get_color_indicator`), `None` for
    /// none. `target`: the target of a link (`-l`).
    pub fn for_file(&self, f: &FileInfo, target: bool) -> Option<Vec<u8>> {
        const IFMT: u32 = 0o170000;
        let (mode, linkok): (Option<u32>, i8) = if target {
            (
                Some(f.linkmode.unwrap_or(0)),
                if f.linkok == Some(true) { 0 } else { -1 },
            )
        } else {
            let m = if self.referent && f.linkok == Some(true) {
                f.linkmode
            } else {
                f.mode
            };
            (m, i8::from(f.linkok == Some(true)))
        };
        let ty = if linkok == -1 && self.is_colored(Ind::Missing) {
            Ind::Missing
        } else {
            match mode {
                None => Ind::Orphan,
                Some(mode) => match mode & IFMT {
                    0o100000 => {
                        if mode & 0o4000 != 0 && self.is_colored(Ind::Setuid) {
                            Ind::Setuid
                        } else if mode & 0o2000 != 0 && self.is_colored(Ind::Setgid) {
                            Ind::Setgid
                        } else if mode & 0o111 != 0 && self.is_colored(Ind::Exec) {
                            Ind::Exec
                        } else if f.nlink > 1 && self.is_colored(Ind::MultiHardlink) {
                            Ind::MultiHardlink
                        } else {
                            Ind::File
                        }
                    }
                    0o040000 => {
                        if mode & 0o1000 != 0
                            && mode & 0o002 != 0
                            && self.is_colored(Ind::StickyOtherWritable)
                        {
                            Ind::StickyOtherWritable
                        } else if mode & 0o002 != 0 && self.is_colored(Ind::OtherWritable) {
                            Ind::OtherWritable
                        } else if mode & 0o1000 != 0 && self.is_colored(Ind::Sticky) {
                            Ind::Sticky
                        } else {
                            Ind::Dir
                        }
                    }
                    0o120000 => Ind::Link,
                    0o010000 => Ind::Fifo,
                    0o140000 => Ind::Sock,
                    0o060000 => Ind::Blk,
                    0o020000 => Ind::Chr,
                    _ => Ind::Orphan,
                },
            }
        };
        if ty == Ind::File {
            let name = f.name;
            let hit = self.ext.iter().find(|e| {
                !e.ignored
                    && e.suffix.len() <= name.len()
                    && if e.exact {
                        name.ends_with(&e.suffix)
                    } else {
                        name[name.len() - e.suffix.len()..].eq_ignore_ascii_case(&e.suffix)
                    }
            });
            if let Some(e) = hit {
                return Some(e.seq.clone());
            }
        }
        let ty =
            if ty == Ind::Link && linkok == 0 && (self.referent || self.is_colored(Ind::Orphan)) {
                Ind::Orphan
            } else {
                ty
            };
        self.ind[ty as usize].clone()
    }
}
