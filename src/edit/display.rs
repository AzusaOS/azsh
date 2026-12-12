//! What the edited line looks like on the terminal: character widths,
//! line wrapping, and the bytes that redraw prompt and line.
//!
//! Everything here is pure, so that layout can be tested without a
//! terminal.

/// Length of the UTF-8 character starting at `b[i]`, or 1 for a byte that
/// does not start a valid one.
pub fn char_len(b: &[u8], i: usize) -> usize {
    let c = b[i];
    let n = match c {
        0x00..=0x7f => return 1,
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return 1,
    };
    if i + n > b.len() {
        return 1;
    }
    match std::str::from_utf8(&b[i..i + n]) {
        Ok(_) => n,
        Err(_) => 1,
    }
}

/// Start of the character before byte offset `i`.
pub fn prev_boundary(b: &[u8], i: usize) -> usize {
    if i == 0 {
        return 0;
    }
    for back in 2..=4 {
        if i >= back && char_len(b, i - back) == back {
            return i - back;
        }
    }
    i - 1
}

/// The next character boundary after `i`.
pub fn next_boundary(b: &[u8], i: usize) -> usize {
    if i >= b.len() {
        b.len()
    } else {
        i + char_len(b, i)
    }
}

/// The character at `i`, if it is valid UTF-8.
pub fn char_at(b: &[u8], i: usize) -> Option<char> {
    let n = char_len(b, i);
    std::str::from_utf8(&b[i..i + n]).ok()?.chars().next()
}

/// Columns a character takes: 0 for combining marks, 2 for East Asian
/// wide and emoji, 1 otherwise. (A compact `wcwidth`.)
pub fn char_width(c: char) -> usize {
    let u = c as u32;
    const ZERO: &[(u32, u32)] = &[
        (0x0300, 0x036f),
        (0x0483, 0x0489),
        (0x0591, 0x05bd),
        (0x0610, 0x061a),
        (0x064b, 0x065f),
        (0x0e31, 0x0e31),
        (0x0e34, 0x0e3a),
        (0x1ab0, 0x1aff),
        (0x1dc0, 0x1dff),
        (0x200b, 0x200f),
        (0x20d0, 0x20ff),
        (0xfe00, 0xfe0f),
        (0xfe20, 0xfe2f),
        (0xe0100, 0xe01ef),
    ];
    const WIDE: &[(u32, u32)] = &[
        (0x1100, 0x115f),
        (0x231a, 0x231b),
        (0x2329, 0x232a),
        (0x23e9, 0x23ec),
        (0x25fd, 0x25fe),
        (0x2614, 0x2615),
        (0x2648, 0x2653),
        (0x26a1, 0x26a1),
        (0x26aa, 0x26ab),
        (0x26bd, 0x26be),
        (0x26c4, 0x26c5),
        (0x26d4, 0x26d4),
        (0x26ea, 0x26ea),
        (0x26f2, 0x26f5),
        (0x26fa, 0x26fd),
        (0x2705, 0x2705),
        (0x270a, 0x270b),
        (0x2728, 0x2728),
        (0x274c, 0x274c),
        (0x2753, 0x2755),
        (0x2757, 0x2757),
        (0x2795, 0x2797),
        (0x27b0, 0x27b0),
        (0x27bf, 0x27bf),
        (0x2b1b, 0x2b1c),
        (0x2b50, 0x2b50),
        (0x2b55, 0x2b55),
        (0x2e80, 0x303e),
        (0x3041, 0x33ff),
        (0x3400, 0x4dbf),
        (0x4e00, 0x9fff),
        (0xa000, 0xa4cf),
        (0xa960, 0xa97f),
        (0xac00, 0xd7a3),
        (0xf900, 0xfaff),
        (0xfe10, 0xfe19),
        (0xfe30, 0xfe6f),
        (0xff00, 0xff60),
        (0xffe0, 0xffe6),
        (0x16fe0, 0x16fe4),
        (0x17000, 0x18cff),
        (0x1b000, 0x1b2ff),
        (0x1f004, 0x1f004),
        (0x1f0cf, 0x1f0cf),
        (0x1f18e, 0x1f18e),
        (0x1f191, 0x1f19a),
        (0x1f200, 0x1f251),
        (0x1f300, 0x1f64f),
        (0x1f680, 0x1f6ff),
        (0x1f7e0, 0x1f7eb),
        (0x1f90c, 0x1f9ff),
        (0x1fa70, 0x1faff),
        (0x20000, 0x3fffd),
    ];
    let within = |t: &[(u32, u32)]| {
        t.binary_search_by(|&(lo, hi)| {
            if hi < u {
                std::cmp::Ordering::Less
            } else if lo > u {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
    };
    if u == 0x200d || within(ZERO) {
        0
    } else if within(WIDE) {
        2
    } else {
        1
    }
}

/// Columns taken by `s` printed as the line editor prints it.
pub fn text_width(s: &[u8]) -> usize {
    let mut w = 0;
    let mut i = 0;
    while i < s.len() {
        let n = char_len(s, i);
        w += glyph(&s[i..i + n]).1;
        i += n;
    }
    w
}

/// How one character of the buffer is shown: its bytes and width.
/// Control characters show as `^X`, invalid bytes as `\ooo`.
fn glyph(ch: &[u8]) -> (Vec<u8>, usize) {
    if ch.len() == 1 {
        let c = ch[0];
        return match c {
            0..=0x1f => (vec![b'^', c + 0x40], 2),
            0x7f => (b"^?".to_vec(), 2),
            0x80..=0xff => (format!("\\{c:03o}").into_bytes(), 4),
            _ => (vec![c], 1),
        };
    }
    let w = std::str::from_utf8(ch)
        .ok()
        .and_then(|s| s.chars().next())
        .map_or(1, char_width);
    (ch.to_vec(), w)
}

/// A position on the screen relative to the first row of the prompt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Pos {
    row: usize,
    /// May equal the width: the terminal's "pending wrap" state.
    col: usize,
}

impl Pos {
    fn advance(&mut self, w: usize, width: usize) {
        if self.col + w > width {
            self.row += 1;
            self.col = 0;
        }
        self.col += w;
    }
    fn newline(&mut self) {
        self.row += 1;
        self.col = 0;
    }
    /// Where the terminal really is: a pending wrap is the next row.
    fn settled(self, width: usize) -> Pos {
        if self.col >= width {
            Pos {
                row: self.row + 1,
                col: 0,
            }
        } else {
            self
        }
    }
}

/// Strips the `\x01`/`\x02` markers from a prompt and walks it: returns
/// the bytes to print and where the cursor is after it.
fn walk_prompt(prompt: &[u8], width: usize, out: &mut Vec<u8>) -> Pos {
    let mut p = Pos::default();
    let mut i = 0;
    let mut hidden = false;
    while i < prompt.len() {
        let c = prompt[i];
        match c {
            1 => {
                hidden = true;
                i += 1;
                continue;
            }
            2 => {
                hidden = false;
                i += 1;
                continue;
            }
            _ => {}
        }
        if hidden {
            out.push(c);
            i += 1;
            continue;
        }
        if c == 0x1b {
            // An escape sequence without markers takes no room either.
            let start = i;
            i += 1;
            match prompt.get(i) {
                Some(b'[') => {
                    i += 1;
                    while i < prompt.len() && !(0x40..=0x7e).contains(&prompt[i]) {
                        i += 1;
                    }
                    i += 1;
                }
                Some(b']') => {
                    while i < prompt.len() && prompt[i] != 7 {
                        if prompt[i] == 0x1b && prompt.get(i + 1) == Some(&b'\\') {
                            i += 1;
                            break;
                        }
                        i += 1;
                    }
                    i += 1;
                }
                Some(_) => i += 1,
                None => {}
            }
            let end = i.min(prompt.len());
            out.extend_from_slice(&prompt[start..end]);
            continue;
        }
        match c {
            b'\n' => {
                out.extend_from_slice(b"\r\n");
                p.newline();
                i += 1;
            }
            b'\r' => {
                out.push(b'\r');
                p.col = 0;
                i += 1;
            }
            0..=0x1f | 0x7f => {
                out.push(c);
                i += 1;
            }
            _ => {
                let n = char_len(prompt, i);
                let w = if n == 1 && c >= 0x80 {
                    1
                } else {
                    char_at(prompt, i).map_or(1, char_width)
                };
                if p.col + w > width {
                    p.row += 1;
                    p.col = 0;
                }
                p.col += w;
                out.extend_from_slice(&prompt[i..i + n]);
                i += n;
            }
        }
    }
    p
}

/// The prompt without its non-printing markers, for printing it when no
/// line editor runs.
pub fn strip_markers(prompt: &[u8]) -> Vec<u8> {
    prompt
        .iter()
        .copied()
        .filter(|&c| c != 1 && c != 2)
        .collect()
}

/// A drawn line: the bytes to write, and where the cursor ends up.
#[derive(Debug, Default)]
pub struct Drawn {
    /// Bytes for the terminal.
    pub out: Vec<u8>,
    /// Row of the cursor, counted from the first row of the prompt.
    pub cursor_row: usize,
    /// Its column.
    pub cursor_col: usize,
    /// Last row used.
    pub end_row: usize,
    /// The text filled its last row exactly: the cursor, at its end,
    /// went down to the start of the next one.
    pub wrapped: bool,
}

/// A part of the line shown highlighted (readline's active region):
/// its byte range, and what starts and ends the highlight.
#[derive(Clone, Copy, Debug)]
pub struct Highlight<'a> {
    /// The bytes highlighted.
    pub range: (usize, usize),
    /// Written before them (`active-region-start-color`).
    pub start: &'a [u8],
    /// Written after them (`active-region-end-color`).
    pub end: &'a [u8],
}

/// Draws `prompt` and `buf` from the start of the prompt's first row,
/// with the cursor left before byte `pos`. `prev_row` is the cursor row
/// of the previous drawing, to go back up to the start first (and erase
/// it).
pub fn draw(prompt: &[u8], buf: &[u8], pos: usize, width: usize, prev_row: usize) -> Drawn {
    draw_highlighted(prompt, buf, pos, width, prev_row, None)
}

/// [`draw`], with part of the line highlighted.
pub fn draw_highlighted(
    prompt: &[u8],
    buf: &[u8],
    pos: usize,
    width: usize,
    prev_row: usize,
    hl: Option<Highlight>,
) -> Drawn {
    let width = width.max(2);
    let mut out = Vec::new();
    if prev_row > 0 {
        out.extend_from_slice(format!("\x1b[{prev_row}A").as_bytes());
    }
    out.extend_from_slice(b"\r\x1b[J");
    let mut p = walk_prompt(prompt, width, &mut out);
    let mut cursor = None;
    let mut i = 0;
    let mut lit = false;
    while i < buf.len() {
        if i == pos {
            cursor = Some(p.settled(width));
        }
        if let Some(h) = hl {
            if i == h.range.0 && h.range.0 < h.range.1 {
                out.extend_from_slice(h.start);
                lit = true;
            } else if i == h.range.1 && lit {
                out.extend_from_slice(h.end);
                lit = false;
            }
        }
        let n = char_len(buf, i);
        if buf[i] == b'\n' {
            out.extend_from_slice(b"\r\n");
            p.newline();
            i += 1;
            continue;
        }
        if buf[i] == b'\t' {
            // As readline: spaces to the next multiple of 8 columns.
            let p2 = p.settled(width);
            let w = (8 - p2.col % 8).min(width - p2.col);
            p = p2;
            p.advance(w, width);
            out.extend(std::iter::repeat_n(b' ', w));
            i += 1;
            continue;
        }
        let (g, w) = glyph(&buf[i..i + n]);
        if p.col + w > width && p.col < width {
            // A wide character that does not fit: the terminal moves it
            // to the next row, as we do.
            out.extend_from_slice(b"\r\n");
            p.newline();
        }
        p.advance(w, width);
        out.extend_from_slice(&g);
        i += n;
    }
    if lit && let Some(h) = hl {
        out.extend_from_slice(h.end);
    }
    let wrapped = p.col >= width;
    if wrapped {
        // Leave the pending wrap so that the cursor really is below.
        out.extend_from_slice(b"\r\n");
        p = p.settled(width);
    }
    let c = cursor.unwrap_or(p);
    if p.row > c.row {
        out.extend_from_slice(format!("\x1b[{}A", p.row - c.row).as_bytes());
    }
    out.push(b'\r');
    if c.col > 0 {
        out.extend_from_slice(format!("\x1b[{}C", c.col).as_bytes());
    }
    Drawn {
        out,
        cursor_row: c.row,
        cursor_col: c.col,
        end_row: p.row,
        wrapped,
    }
}

/// Lays `items` out in columns, sorted down then across as `ls` does,
/// for a terminal `width` wide.
pub fn columns(items: &[Vec<u8>], width: usize) -> Vec<u8> {
    let mut out = Vec::new();
    if items.is_empty() {
        return out;
    }
    let max = items.iter().map(|s| text_width(s)).max().unwrap_or(0) + 2;
    let cols = (width / max).max(1);
    let rows = items.len().div_ceil(cols);
    for r in 0..rows {
        for c in 0..cols {
            let Some(item) = items.get(c * rows + r) else {
                continue;
            };
            out.extend_from_slice(item);
            let last = c + 1 == cols || (c + 1) * rows + r >= items.len();
            if !last {
                out.extend(std::iter::repeat_n(b' ', max - text_width(item)));
            }
        }
        out.extend_from_slice(b"\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_boundaries() {
        let s = "aé日🙂".as_bytes();
        assert_eq!(next_boundary(s, 0), 1);
        assert_eq!(next_boundary(s, 1), 3);
        assert_eq!(next_boundary(s, 3), 6);
        assert_eq!(next_boundary(s, 6), 10);
        assert_eq!(prev_boundary(s, 10), 6);
        assert_eq!(prev_boundary(s, 6), 3);
        assert_eq!(prev_boundary(s, 3), 1);
        assert_eq!(prev_boundary(b"a\xff", 2), 1);
    }

    #[test]
    fn widths() {
        assert_eq!(text_width("日本".as_bytes()), 4);
        assert_eq!(text_width("e\u{301}".as_bytes()), 1);
        assert_eq!(text_width(b"a\x01"), 3);
        assert_eq!(char_width('🙂'), 2);
    }

    #[test]
    fn prompt_markers_take_no_room() {
        let mut out = Vec::new();
        let p = walk_prompt(b"\x01\x1b[1m\x02ab\x1b[0m$ ", 80, &mut out);
        assert_eq!(p.col, 4);
        assert_eq!(out, b"\x1b[1mab\x1b[0m$ ");
        let p = walk_prompt(b"x\ny ", 80, &mut Vec::new());
        assert_eq!((p.row, p.col), (1, 2));
    }

    #[test]
    fn draw_places_cursor() {
        let d = draw(b"$ ", b"hello", 2, 80, 0);
        assert_eq!(d.out, b"\r\x1b[J$ hello\r\x1b[4C");
        assert_eq!((d.cursor_row, d.cursor_col), (0, 4));
    }

    #[test]
    fn draw_wraps() {
        // 4 columns: "$ ab" fills row 0, "cd" on row 1.
        let d = draw(b"$ ", b"abcd", 4, 4, 0);
        assert_eq!(d.end_row, 1);
        assert_eq!((d.cursor_row, d.cursor_col), (1, 2));
        // Exactly full: the cursor goes to the next row.
        let d = draw(b"$ ", b"ab", 2, 4, 0);
        assert_eq!(d.end_row, 1);
        assert_eq!((d.cursor_row, d.cursor_col), (1, 0));
        assert!(d.out.ends_with(b"ab\r\n\r"));
        // A wide character that does not fit moves down.
        let d = draw(b"$ a", "日".as_bytes(), 3, 4, 0);
        assert_eq!((d.cursor_row, d.cursor_col), (1, 2));
        // Going back up from a previous drawing.
        let d = draw(b"$ ", b"x", 1, 4, 2);
        assert!(d.out.starts_with(b"\x1b[2A\r\x1b[J"));
    }

    #[test]
    fn columns_layout() {
        let items: Vec<Vec<u8>> = ["a", "bb", "ccc", "d"]
            .iter()
            .map(|s| s.as_bytes().to_vec())
            .collect();
        assert_eq!(columns(&items, 10), b"a    ccc\r\nbb   d\r\n");
        assert_eq!(columns(&items, 3), b"a\r\nbb\r\nccc\r\nd\r\n");
    }
}
