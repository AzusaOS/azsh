//! Applets that read and print: cat, head, wc, basename, dirname, sleep.

use super::{base, err, fail, parse_flags};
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
                write_err = sys::write_all(1, c).is_err();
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
            write_err = sys::write_all(1, &out).is_err();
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
            let _ = sys::write_all(1, hdr.as_bytes());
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

pub fn wc(argv: &[Vec<u8>]) -> i32 {
    let Some((mut flags, ops)) = parse_flags("wc", argv, b"lwc") else {
        return 1;
    };
    if flags.is_empty() {
        flags = b"lwc".to_vec();
    }
    let show_name = !ops.is_empty();
    let files = operands_or_stdin(ops);
    // One count of one input is printed unpadded, as GNU wc does.
    let width = if files.len() == 1 && flags.len() == 1 {
        1
    } else {
        7
    };
    let mut total = [0u64; 3];
    let mut status = 0;
    let print = |c: &[u64; 3], name: &[u8]| {
        let mut line = String::new();
        for (k, f) in b"lwc".iter().enumerate() {
            if flags.contains(f) {
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(&format!("{:>width$}", c[k]));
            }
        }
        if show_name {
            line.push(' ');
            line.push_str(&String::from_utf8_lossy(name));
        }
        line.push('\n');
        let _ = sys::write_all(1, line.as_bytes());
    };
    for p in &files {
        let mut c = [0u64; 3];
        let mut in_word = false;
        let ok = each_chunk("wc", p, |buf| {
            c[2] += buf.len() as u64;
            for &b in buf {
                if b == b'\n' {
                    c[0] += 1;
                }
                let ws = b.is_ascii_whitespace();
                if !ws && !in_word {
                    c[1] += 1;
                }
                in_word = !ws;
            }
            true
        });
        if !ok {
            status = 1;
            continue;
        }
        for k in 0..3 {
            total[k] += c[k];
        }
        print(&c, p);
    }
    if files.len() > 1 {
        print(&total, b"total");
    }
    status
}

pub fn basename(argv: &[Vec<u8>]) -> i32 {
    let Some(path) = argv.get(1) else {
        err("basename", "missing operand");
        return 1;
    };
    let mut b = base(path).to_vec();
    if let Some(suffix) = argv.get(2)
        && b.len() > suffix.len()
        && b.ends_with(suffix)
    {
        b.truncate(b.len() - suffix.len());
    }
    b.push(b'\n');
    let _ = sys::write_all(1, &b);
    0
}

pub fn dirname(argv: &[Vec<u8>]) -> i32 {
    let Some(path) = argv.get(1) else {
        err("dirname", "missing operand");
        return 1;
    };
    let mut p = path.as_slice();
    while p.len() > 1 && p.ends_with(b"/") {
        p = &p[..p.len() - 1];
    }
    let mut d = match p.iter().rposition(|&b| b == b'/') {
        None => b".".to_vec(),
        Some(0) => b"/".to_vec(),
        Some(i) => {
            let mut d = &p[..i];
            while d.len() > 1 && d.ends_with(b"/") {
                d = &d[..d.len() - 1];
            }
            d.to_vec()
        }
    };
    d.push(b'\n');
    let _ = sys::write_all(1, &d);
    0
}

pub fn sleep(argv: &[Vec<u8>]) -> i32 {
    let mut total = 0f64;
    if argv.len() < 2 {
        err("sleep", "missing operand");
        return 1;
    }
    for a in &argv[1..] {
        let s = String::from_utf8_lossy(a);
        let (num, mult) = match s.chars().last() {
            Some('s') => (&s[..s.len() - 1], 1.0),
            Some('m') => (&s[..s.len() - 1], 60.0),
            Some('h') => (&s[..s.len() - 1], 3600.0),
            Some('d') => (&s[..s.len() - 1], 86400.0),
            _ => (&s[..], 1.0),
        };
        match num.parse::<f64>() {
            Ok(v) if v >= 0.0 => total += v * mult,
            _ => {
                err("sleep", format!("invalid time interval '{s}'"));
                return 1;
            }
        }
    }
    match oscall::time::sleep(std::time::Duration::from_secs_f64(total)) {
        Ok(()) => 0,
        Err(e) => {
            err("sleep", sys::strerror(e));
            1
        }
    }
}
