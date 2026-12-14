//! Character boundaries and Unicode escapes in the current LC_CTYPE.

use crate::shell::Shell;
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Encoding {
    Bytes,
    Utf8,
    Big5,
}

impl Shell {
    pub(crate) fn encoding(&self) -> Encoding {
        let locale = [&b"LC_ALL"[..], b"LC_CTYPE", b"LANG"]
            .into_iter()
            .find_map(|name| self.vars.get(name).filter(|value| !value.is_empty()))
            .unwrap_or_default();
        let codeset = locale
            .split(|&c| c == b'@')
            .next()
            .unwrap_or_default()
            .rsplit(|&c| c == b'.')
            .next()
            .unwrap_or_default();
        if codeset.eq_ignore_ascii_case(b"UTF-8") || codeset.eq_ignore_ascii_case(b"UTF8") {
            Encoding::Utf8
        } else if codeset.eq_ignore_ascii_case(b"BIG5") || codeset.eq_ignore_ascii_case(b"BIG-5") {
            Encoding::Big5
        } else {
            Encoding::Bytes
        }
    }

    pub(crate) fn utf8_locale(&self) -> bool {
        self.encoding() == Encoding::Utf8
    }
}

impl Encoding {
    pub(crate) fn continuations(self, first: u8) -> usize {
        match (self, first) {
            (Self::Big5, 0xa1..=0xf9) | (Self::Utf8, 0xc2..=0xdf) => 1,
            (Self::Utf8, 0xe0..=0xef) => 2,
            (Self::Utf8, 0xf0..=0xf4) => 3,
            _ => 0,
        }
    }

    pub(crate) fn is_continuation(self, b: u8) -> bool {
        match self {
            Self::Big5 => matches!(b, 0x40..=0x7e | 0xa1..=0xfe),
            Self::Utf8 => b & 0xc0 == 0x80,
            Self::Bytes => false,
        }
    }

    /// A Big5 trail byte can look like shell syntax, including backslash.
    pub(crate) fn big5_pair(self, text: &[u8]) -> bool {
        self == Self::Big5 && matches!(text, [0xa1..=0xf9, 0x40..=0x7e | 0xa1..=0xfe, ..])
    }

    /// Length in bytes of the first character, or one for invalid input.
    pub(crate) fn width(self, text: &[u8]) -> usize {
        match self {
            Self::Utf8 => crate::glob::decode_at(text, 0).1,
            _ => 1 + usize::from(self.big5_pair(text)),
        }
    }

    pub(crate) fn offsets(self, text: &[u8]) -> impl Iterator<Item = usize> + '_ {
        let mut offset = 0;
        std::iter::from_fn(move || {
            if offset == text.len() {
                return None;
            }
            let start = offset;
            offset += self.width(&text[start..]);
            Some(start)
        })
    }

    pub(crate) fn push_escape(self, c: u32, out: &mut Vec<u8>) {
        if self != Self::Big5 || c < 0x80 {
            crate::params::utf8_encode(c, out);
        } else if let Some(pair) = big5_code(c) {
            out.extend_from_slice(&pair);
        } else if c <= 0xffff {
            out.extend_from_slice(format!("\\u{c:04X}").as_bytes());
        } else {
            out.extend_from_slice(format!("\\U{c:08X}").as_bytes());
        }
    }
}

// Generated from the standard Big5 repertoire by tools/big5-table.py.
// Only shells using Big5 escapes need the reverse lookup table.
fn big5_code(c: u32) -> Option<[u8; 2]> {
    static CODES: OnceLock<Vec<u16>> = OnceLock::new();
    let table = CODES.get_or_init(|| {
        let mut codes = vec![0; 65536];
        for (row, line) in include_str!("big5.txt").lines().enumerate() {
            for (column, ch) in line.chars().enumerate() {
                if ch != char::REPLACEMENT_CHARACTER {
                    let lead = 0xa1 + row as u8;
                    let trail = if column < 63 {
                        0x40 + column as u8
                    } else {
                        0xa1 + (column - 63) as u8
                    };
                    codes[ch as usize] = u16::from_be_bytes([lead, trail]);
                }
            }
        }
        codes
    });
    table
        .get(c as usize)
        .copied()
        .filter(|&n| n != 0)
        .map(u16::to_be_bytes)
}
