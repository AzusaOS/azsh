//! Applets that read and print: cat, head, wc, basename, dirname, sleep.

use super::{base, err, fail};
use crate::sys;

/// Calls `f` with each chunk of `path` (`-` or none: standard input).
fn each_chunk(name: &str, path: &[u8], mut f: impl FnMut(&[u8]) -> bool) -> bool {
    let fd = if path == b"-" {
        0
    } else {
        match sys::open(path, sys::OpenMode::Read) {
            Ok(fd) => fd,
            Err(e) => {
                fail(name, path, e);
                return false;
            }
        }
    };
    let mut buf = vec![0u8; 64 * 1024];
    let mut ok = true;
    loop {
        match sys::read(fd, &mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if !f(&buf[..n]) {
                    break;
                }
            }
            Err(e) => {
                fail(name, path, e);
                ok = false;
                break;
            }
        }
    }
    if fd != 0 {
        sys::close(fd);
    }
    ok
}

fn operands_or_stdin(ops: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    if ops.is_empty() {
        vec![b"-".to_vec()]
    } else {
        ops
    }
}

/// `cat [-AbeEnstTuv] [FILE]...`
pub fn cat(argv: &[Vec<u8>]) -> i32 {
    use super::HasArg::No;
    const LONG: &[super::LongOpt] = &[
        ("show-all", b'A', No),
        ("number-nonblank", b'b', No),
        ("show-ends", b'E', No),
        ("number", b'n', No),
        ("squeeze-blank", b's', No),
        ("show-tabs", b'T', No),
        ("show-nonprinting", b'v', No),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, ops)) = super::getopt("cat", argv, "AbeEnstTuv", LONG, false) else {
        return 1;
    };
    let (mut number, mut nonblank, mut ends, mut squeeze, mut tabs, mut nonprint) =
        (false, false, false, false, false, false);
    for (c, _) in &opts {
        match c {
            b'h' => return super::help("cat", "[OPTION]... [FILE]..."),
            b'V' => return super::version("cat"),
            b'A' => (nonprint, ends, tabs) = (true, true, true),
            b'b' => nonblank = true,
            b'e' => (nonprint, ends) = (true, true),
            b'E' => ends = true,
            b'n' => number = true,
            b's' => squeeze = true,
            b't' => (nonprint, tabs) = (true, true),
            b'T' => tabs = true,
            b'v' => nonprint = true,
            _ => {}
        }
    }
    let plain = !(number || nonblank || ends || squeeze || tabs || nonprint);
    let mut status = 0;
    // Line state, carried across files as GNU does.
    let mut line_no = 0u64;
    let mut at_start = true;
    let mut blanks = 0u32;
    for p in operands_or_stdin(ops) {
        let mut write_err = false;
        let ok = each_chunk("cat", &p, |c| {
            if plain {
                write_err = !super::write_output("cat", c);
                return !write_err;
            }
            let mut out = Vec::with_capacity(c.len() + c.len() / 8);
            for &b in c {
                if at_start {
                    if b == b'\n' {
                        blanks += 1;
                        if squeeze && blanks > 1 {
                            continue;
                        }
                    } else {
                        blanks = 0;
                    }
                    if (number && !nonblank) || (nonblank && b != b'\n') {
                        line_no += 1;
                        out.extend_from_slice(format!("{line_no:>6}\t").as_bytes());
                    }
                }
                at_start = b == b'\n';
                match b {
                    b'\n' => {
                        if ends {
                            out.push(b'$');
                        }
                        out.push(b'\n');
                    }
                    b'\t' if tabs => out.extend_from_slice(b"^I"),
                    b'\t' => out.push(b),
                    _ if nonprint => {
                        let mut c = b;
                        if c >= 128 {
                            out.extend_from_slice(b"M-");
                            c -= 128;
                        }
                        if c < 32 {
                            out.push(b'^');
                            out.push(c + 64);
                        } else if c == 127 {
                            out.extend_from_slice(b"^?");
                        } else {
                            out.push(c);
                        }
                    }
                    _ => out.push(b),
                }
            }
            write_err = !super::write_output("cat", &out);
            !write_err
        });
        if !ok || write_err {
            status = 1;
        }
    }
    status
}

/// `head [-n [-]N | -c [-]N | -N] [-q|-v] [-z] [FILE]...`
pub fn head(argv: &[Vec<u8>]) -> i32 {
    use super::HasArg::{No, Yes};
    const LONG: &[super::LongOpt] = &[
        ("bytes", b'c', Yes),
        ("lines", b'n', Yes),
        ("quiet", b'q', No),
        ("silent", b'q', No),
        ("verbose", b'v', No),
        ("zero-terminated", b'z', No),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    // The obsolete `-N[bcklmqvz]...` as the first argument.
    let mut args = argv.to_vec();
    if let Some(a) = args.get(1).cloned()
        && a.len() > 1
        && a[0] == b'-'
        && a[1].is_ascii_digit()
    {
        let digits = a[1..].iter().take_while(|b| b.is_ascii_digit()).count();
        let mut n = a[1..1 + digits].to_vec();
        let mut letter = b'n';
        let mut extra = Vec::new();
        for &c in &a[1 + digits..] {
            match c {
                b'c' => letter = b'c',
                b'l' => letter = b'n',
                b'b' | b'k' | b'm' => {
                    letter = b'c';
                    n.push(if c == b'm' {
                        b'M'
                    } else if c == b'k' {
                        b'K'
                    } else {
                        b'b'
                    });
                }
                _ => extra.push(c),
            }
        }
        let mut new = vec![vec![b'-', letter], n];
        if !extra.is_empty() {
            let mut e = vec![b'-'];
            e.extend_from_slice(&extra);
            new.push(e);
        }
        args.splice(1..2, new);
    }
    let Some((opts, ops)) = super::getopt("head", &args, "c:n:qvz", LONG, false) else {
        return 1;
    };
    let mut bytes = false;
    let mut count = (false, 10u64);
    let mut headers = None;
    let mut delim = b'\n';
    for (c, v) in &opts {
        let v = v.clone().unwrap_or_default();
        match c {
            b'h' => return super::help("head", "[OPTION]... [FILE]..."),
            b'V' => return super::version("head"),
            b'c' | b'n' => {
                bytes = *c == b'c';
                let Some((_, minus, n)) = super::textproc::parse_count(&v) else {
                    let what = if bytes { "bytes" } else { "lines" };
                    err(
                        "head",
                        format!("invalid number of {what}: {}", super::quote(&v)),
                    );
                    return 1;
                };
                count = (minus, n);
            }
            b'q' => headers = Some(false),
            b'v' => headers = Some(true),
            b'z' => delim = 0,
            _ => {}
        }
    }
    let files = operands_or_stdin(ops);
    let headers = headers.unwrap_or(files.len() > 1);
    let mut status = 0;
    let mut first = true;
    for p in &files {
        let fd = if p == b"-" {
            0
        } else {
            match sys::open(p, sys::OpenMode::Read) {
                Ok(fd) => fd,
                Err(e) => {
                    err(
                        "head",
                        format!(
                            "cannot open {} for reading: {}",
                            super::qf(p),
                            sys::strerror(e)
                        ),
                    );
                    status = 1;
                    continue;
                }
            }
        };
        if headers {
            let name = if p == b"-" {
                "standard input".into()
            } else {
                String::from_utf8_lossy(p)
            };
            let hdr = format!("{}==> {name} <==\n", if first { "" } else { "\n" });
            first = false;
            if !super::write_output("head", hdr.as_bytes()) {
                if fd != 0 {
                    sys::close(fd);
                }
                return 1;
            }
        }
        if let Err(e) = head_fd(fd, bytes, count, delim) {
            match e {
                HeadErr::Read(e) => err(
                    "head",
                    format!("error reading {}: {}", super::qf(p), sys::strerror(e)),
                ),
                HeadErr::Write(e) => {
                    err(
                        "head",
                        format!("error writing 'standard output': {}", sys::strerror(e)),
                    );
                    return 1;
                }
            }
            status = 1;
        }
        if fd != 0 {
            sys::close(fd);
        }
    }
    status
}

enum HeadErr {
    Read(sys::Error),
    Write(sys::Error),
}

/// Prints the head of `fd`: the first `n` lines or bytes, or (`all_but`)
/// all but the last `n`. A seekable input is left just after what was
/// printed, as GNU does (`{ head -n1; cat; } < file`).
fn head_fd(fd: i32, bytes: bool, (all_but, n): (bool, u64), delim: u8) -> Result<(), HeadErr> {
    if all_but {
        let mut data = Vec::new();
        sys::read_to_end(fd, &mut data).map_err(HeadErr::Read)?;
        let keep = if bytes {
            data.len()
                .saturating_sub(usize::try_from(n).unwrap_or(usize::MAX))
        } else {
            let mut seen = 0u64;
            let mut end;
            let body = if data.last() == Some(&delim) {
                &data[..data.len() - 1]
            } else {
                &data[..]
            };
            if n == 0 {
                end = data.len();
            } else {
                end = 0;
                for i in (0..body.len()).rev() {
                    if body[i] == delim {
                        seen += 1;
                        if seen == n {
                            end = i + 1;
                            break;
                        }
                    }
                }
            }
            end
        };
        return sys::write_all(1, &data[..keep]).map_err(HeadErr::Write);
    }
    let mut left = n;
    let mut buf = vec![0u8; 64 * 1024];
    while left > 0 {
        let got = sys::read(fd, &mut buf).map_err(HeadErr::Read)?;
        if got == 0 {
            break;
        }
        let chunk = &buf[..got];
        let end = if bytes {
            let k = usize::try_from(left).unwrap_or(usize::MAX).min(got);
            left -= k as u64;
            k
        } else {
            let mut end = got;
            for (j, &b) in chunk.iter().enumerate() {
                if b == delim {
                    left -= 1;
                    if left == 0 {
                        end = j + 1;
                        break;
                    }
                }
            }
            end
        };
        sys::write_all(1, &chunk[..end]).map_err(HeadErr::Write)?;
        if end < got {
            // Give back what was read past the end, when possible.
            // SAFETY: descriptors are process-global; a closed one only
            // makes the call fail.
            let h = unsafe { oscall::BorrowedHandle::borrow_raw(fd) };
            let _ = oscall::io::seek(h, oscall::io::SeekFrom::Current(end as i64 - got as i64));
        }
    }
    Ok(())
}

/// `wc [-clmwL] [--total=WHEN] [--files0-from=F] [FILE]...`
pub fn wc(argv: &[Vec<u8>]) -> i32 {
    use super::HasArg::{No, Yes};
    const LONG: &[super::LongOpt] = &[
        ("bytes", b'c', No),
        ("chars", b'm', No),
        ("lines", b'l', No),
        ("words", b'w', No),
        ("max-line-length", b'L', No),
        ("total", 0x80, Yes),
        ("files0-from", 0x81, Yes),
        ("help", 0x82, No),
        ("version", 0x83, No),
    ];
    let Some((opts, mut ops)) = super::getopt("wc", argv, "clmwL", LONG, false) else {
        return 1;
    };
    // Columns: lines, words, chars, bytes, max line length.
    let mut show = [false; 5];
    let mut total_mode = b'a';
    for (c, v) in &opts {
        let v = v.clone().unwrap_or_default();
        match c {
            b'l' => show[0] = true,
            b'w' => show[1] = true,
            b'm' => show[2] = true,
            b'c' => show[3] = true,
            b'L' => show[4] = true,
            0x80 => {
                total_mode = match v.as_slice() {
                    b"auto" => b'a',
                    b"always" => b'y',
                    b"only" => b'o',
                    b"never" => b'n',
                    _ => {
                        err(
                            "wc",
                            format!(
                                "invalid argument {} for {}",
                                super::quote(&v),
                                super::quote(b"--total")
                            ),
                        );
                        let valid = format!(
                            "Valid arguments are:\n  - {}\n  - {}\n  - {}\n  - {}\n",
                            super::quote(b"auto"),
                            super::quote(b"always"),
                            super::quote(b"only"),
                            super::quote(b"never")
                        );
                        let _ = sys::write_all(2, valid.as_bytes());
                        super::usage_hint("wc");
                        return 1;
                    }
                }
            }
            0x81 => {
                if !ops.is_empty() {
                    err("wc", format!("extra operand {}", super::quote(&ops[0])));
                    let _ =
                        sys::write_all(2, b"file operands cannot be combined with --files0-from\n");
                    super::usage_hint("wc");
                    return 1;
                }
                let Some(list) = super::read_input("wc", &v) else {
                    return 1;
                };
                ops = list
                    .split(|&b| b == 0)
                    .filter(|n| !n.is_empty())
                    .map(<[u8]>::to_vec)
                    .collect();
                if ops.is_empty() {
                    return 0;
                }
            }
            0x82 => return super::help("wc", "[OPTION]... [FILE]..."),
            0x83 => return super::version("wc"),
            _ => {}
        }
    }
    if !show.iter().any(|&s| s) {
        show = [true, true, false, true, false];
    }
    let utf8 = super::utf8_locale();
    let show_name = !ops.is_empty();
    let files = operands_or_stdin(ops);
    // The width: digits of the total size of the regular files; 7 with
    // anything else; none for one count of one file.
    let mut size_sum: u64 = 0;
    let mut irregular = false;
    for p in &files {
        if p == b"-" {
            match oscall::fs::handle_metadata(super::fd_handle(0)) {
                Ok(m) if m.is_file() => size_sum += m.len(),
                _ => irregular = true,
            }
        } else if let Ok(m) = oscall::fs::metadata(&p[..]) {
            if m.is_file() {
                size_sum += m.len();
            } else {
                irregular = true;
            }
        }
    }
    let ncols = show.iter().filter(|&&s| s).count();
    let width = if (ncols == 1 && files.len() == 1 && total_mode != b'y') || total_mode == b'o' {
        1
    } else if irregular {
        7
    } else {
        size_sum.to_string().len()
    };
    let mut total = [0u64; 5];
    let mut status = 0;
    let print = |c: &[u64; 5], name: Option<&[u8]>, width: usize| {
        let mut line = String::new();
        for k in 0..5 {
            if show[k] {
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(&format!("{:>width$}", c[k]));
            }
        }
        if let Some(n) = name {
            line.push(' ');
            line.push_str(&String::from_utf8_lossy(n));
        }
        line.push('\n');
        super::write_output("wc", line.as_bytes())
    };
    for p in &files {
        let mut c = [0u64; 5];
        let mut in_word = false;
        let mut col = 0u64;
        // A UTF-8 sequence cut between two reads.
        let mut pending: Vec<u8> = Vec::new();
        if p != b"-" && oscall::fs::metadata(&p[..]).is_ok_and(|m| m.is_dir()) {
            if total_mode != b'o' && !print(&c, show_name.then_some(p), width) {
                return 1;
            }
            err(
                "wc",
                format!("{}: Is a directory", String::from_utf8_lossy(p)),
            );
            status = 1;
            continue;
        }
        let ok = each_chunk("wc", p, |buf| {
            c[3] += buf.len() as u64;
            let data: Vec<u8>;
            let buf = if pending.is_empty() {
                buf
            } else {
                pending.extend_from_slice(buf);
                data = std::mem::take(&mut pending);
                &data[..]
            };
            let mut i = 0;
            while i < buf.len() {
                let b = buf[i];
                let (len, valid) = if utf8 && b >= 0x80 {
                    let need = match b {
                        0xc2..=0xdf => 2,
                        0xe0..=0xef => 3,
                        0xf0..=0xf4 => 4,
                        _ => 1,
                    };
                    if i + need > buf.len() && need > 1 {
                        pending.extend_from_slice(&buf[i..]);
                        break;
                    }
                    let ok = need > 1 && std::str::from_utf8(&buf[i..i + need]).is_ok();
                    if ok { (need, true) } else { (1, false) }
                } else {
                    (1, true)
                };
                if valid {
                    c[2] += 1;
                }
                match b {
                    b'\n' => {
                        c[0] += 1;
                        c[4] = c[4].max(col);
                        col = 0;
                    }
                    b'\t' => col = (col / 8 + 1) * 8,
                    b'\r' | 0x0c => {
                        c[4] = c[4].max(col);
                        col = 0;
                    }
                    0x20..=0x7e => col += 1,
                    _ if b >= 0x80 && valid && utf8 => col += 1,
                    _ => {}
                }
                let ws = matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r');
                if !ws && !in_word {
                    c[1] += 1;
                }
                in_word = !ws;
                i += len;
            }
            true
        });
        c[4] = c[4].max(col);
        if !utf8 {
            c[2] = c[3];
        }
        if !ok {
            status = 1;
            continue;
        }
        for k in 0..4 {
            total[k] += c[k];
        }
        total[4] = total[4].max(c[4]);
        if total_mode != b'o' && !print(&c, show_name.then_some(p), width) {
            return 1;
        }
    }
    let written = match total_mode {
        b'y' => print(&total, Some(b"total"), width),
        b'o' => print(&total, None, width),
        b'a' if files.len() > 1 => print(&total, Some(b"total"), width),
        _ => true,
    };
    if written { status } else { 1 }
}

/// `basename NAME [SUFFIX]`, `basename -a [-s SUFFIX] [-z] NAME...`
pub fn basename(argv: &[Vec<u8>]) -> i32 {
    use super::HasArg::{No, Yes};
    const LONG: &[super::LongOpt] = &[
        ("multiple", b'a', No),
        ("suffix", b's', Yes),
        ("zero", b'z', No),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, ops)) = super::getopt("basename", argv, "as:z", LONG, true) else {
        return 1;
    };
    let mut multiple = false;
    let mut suffix: Option<Vec<u8>> = None;
    let mut eol = b'\n';
    for (c, v) in &opts {
        match c {
            b'a' => multiple = true,
            b's' => {
                multiple = true;
                suffix = v.clone();
            }
            b'z' => eol = 0,
            b'h' => return super::help("basename", "NAME [SUFFIX]"),
            b'V' => return super::version("basename"),
            _ => {}
        }
    }
    if ops.is_empty() {
        err("basename", "missing operand");
        super::usage_hint("basename");
        return 1;
    }
    let names: Vec<Vec<u8>> = if multiple {
        ops.clone()
    } else {
        if ops.len() > 2 {
            err(
                "basename",
                format!("extra operand {}", super::quote(&ops[2])),
            );
            super::usage_hint("basename");
            return 1;
        }
        suffix = ops.get(1).cloned();
        vec![ops[0].clone()]
    };
    let mut out = Vec::new();
    for n in names {
        let mut b = if n.is_empty() {
            Vec::new()
        } else {
            base(&n).to_vec()
        };
        if let Some(s) = &suffix
            && b.len() > s.len()
            && b.ends_with(s)
            && b != b"/"
        {
            b.truncate(b.len() - s.len());
        }
        out.extend_from_slice(&b);
        out.push(eol);
    }
    i32::from(!super::write_output("basename", &out))
}

/// `dirname [-z] NAME...`
pub fn dirname(argv: &[Vec<u8>]) -> i32 {
    use super::HasArg::No;
    const LONG: &[super::LongOpt] = &[
        ("zero", b'z', No),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, ops)) = super::getopt("dirname", argv, "z", LONG, false) else {
        return 1;
    };
    let mut eol = b'\n';
    for (c, _) in &opts {
        match c {
            b'z' => eol = 0,
            b'h' => return super::help("dirname", "[OPTION] NAME..."),
            b'V' => return super::version("dirname"),
            _ => {}
        }
    }
    if ops.is_empty() {
        err("dirname", "missing operand");
        super::usage_hint("dirname");
        return 1;
    }
    let mut out = Vec::new();
    for path in &ops {
        let mut p = path.as_slice();
        while p.len() > 1 && p.ends_with(b"/") {
            p = &p[..p.len() - 1];
        }
        let d: &[u8] = match p.iter().rposition(|&b| b == b'/') {
            None => b".",
            Some(i) => {
                let mut d = &p[..i];
                while d.len() > 1 && d.ends_with(b"/") {
                    d = &d[..d.len() - 1];
                }
                if d.is_empty() { b"/" } else { d }
            }
        };
        out.extend_from_slice(d);
        out.push(eol);
    }
    i32::from(!super::write_output("dirname", &out))
}

/// `sleep NUMBER[SUFFIX]...` (`inf` sleeps until interrupted).
pub fn sleep(argv: &[Vec<u8>]) -> i32 {
    use super::HasArg::No;
    const LONG: &[super::LongOpt] = &[("help", b'h', No), ("version", b'V', No)];
    let Some((opts, ops)) = super::getopt("sleep", argv, "", LONG, false) else {
        return 1;
    };
    if opts.iter().any(|o| o.0 == b'h') {
        return super::help("sleep", "NUMBER[SUFFIX]...");
    }
    if opts.iter().any(|o| o.0 == b'V') {
        return super::version("sleep");
    }
    if ops.is_empty() {
        err("sleep", "missing operand");
        super::usage_hint("sleep");
        return 1;
    }
    let mut total = 0f64;
    let mut bad = false;
    for a in &ops {
        let s = String::from_utf8_lossy(a);
        let (num, mult) = match s.chars().last() {
            Some('s') => (&s[..s.len() - 1], 1.0),
            Some('m') => (&s[..s.len() - 1], 60.0),
            Some('h') => (&s[..s.len() - 1], 3600.0),
            Some('d') => (&s[..s.len() - 1], 86400.0),
            _ => (&s[..], 1.0),
        };
        let ok = !num.is_empty()
            && !num.eq_ignore_ascii_case("nan")
            && num
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b));
        match num.parse::<f64>() {
            Ok(v) if ok && v >= 0.0 => total += v * mult,
            _ => {
                err(
                    "sleep",
                    format!("invalid time interval {}", super::quote(a)),
                );
                bad = true;
            }
        }
    }
    if bad {
        super::usage_hint("sleep");
        return 1;
    }
    // In steps, so that an interrupt is seen (and `inf` works).
    let mut left = total;
    while left > 0.0 {
        if crate::trap::is_pending(sys::sig::SIGINT) || crate::trap::is_pending(15) {
            return 130;
        }
        let step = left.min(1.0);
        if let Err(e) = oscall::time::sleep(std::time::Duration::from_secs_f64(step)) {
            err("sleep", sys::strerror(e));
            return 1;
        }
        left -= step;
    }
    0
}
