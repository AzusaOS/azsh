//! Applets that filter text: tail, tee, tr, cut, sort, uniq, seq, yes.
//! Byte-oriented, as GNU coreutils in the C locale.

use super::{err, fail, number, qf, quote, read_input, split_lines};
use crate::sys;

/// The operands, or `-` (standard input) when there are none.
fn inputs(ops: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    if ops.is_empty() {
        vec![b"-".to_vec()]
    } else {
        ops
    }
}

/// Writes `out`; 1 when that failed.
fn emit(out: &[u8]) -> i32 {
    i32::from(sys::write_all(1, out).is_err())
}

/// Options and operands, GNU style: options may follow operands, and an
/// option taking a value (one of `with_value`) takes the rest of its
/// word or the next one. Long options are returned whole.
/// Options (letter and value; `-` for a long option) and operands.
type Parsed = (Vec<(u8, Vec<u8>)>, Vec<Vec<u8>>);

fn getopts(name: &str, argv: &[Vec<u8>], flags: &[u8], with_value: &[u8]) -> Option<Parsed> {
    let mut opts = Vec::new();
    let mut ops = Vec::new();
    let mut i = 1;
    while i < argv.len() {
        let a = &argv[i];
        i += 1;
        if a == b"--" {
            ops.extend(argv[i..].iter().cloned());
            break;
        }
        if a.starts_with(b"--") {
            opts.push((b'-', a[2..].to_vec()));
            continue;
        }
        if a.len() < 2 || a[0] != b'-' {
            ops.push(a.clone());
            continue;
        }
        let mut j = 1;
        while j < a.len() {
            let c = a[j];
            j += 1;
            if with_value.contains(&c) {
                let v = if j < a.len() {
                    a[j..].to_vec()
                } else if let Some(v) = argv.get(i) {
                    i += 1;
                    v.clone()
                } else {
                    err(
                        name,
                        format!("option requires an argument -- '{}'", c as char),
                    );
                    return None;
                };
                opts.push((c, v));
                break;
            }
            if !flags.contains(&c) {
                err(name, format!("invalid option -- '{}'", c as char));
                return None;
            }
            opts.push((c, Vec::new()));
        }
    }
    Some((opts, ops))
}

// ---- tail -------------------------------------------------------------------------

/// A `head`/`tail` count, `[+|-]N[SUFFIX]` (`b` 512, `kB` 1000, `K` 1024,
/// `MB`, `M`...): (leading `+`, leading `-`, value). Too big a value is
/// the largest one.
pub(super) fn parse_count(v: &[u8]) -> Option<(bool, bool, u64)> {
    let (plus, minus, rest) = match v.first() {
        Some(b'+') => (true, false, &v[1..]),
        Some(b'-') => (false, true, &v[1..]),
        _ => (false, false, v),
    };
    let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let mut n: u64 = 0;
    for &d in &rest[..digits] {
        n = n.saturating_mul(10).saturating_add(u64::from(d - b'0'));
    }
    let suffix = &rest[digits..];
    let mult: u64 = match suffix {
        b"" => 1,
        b"b" => 512,
        b"c" | b"w" => {
            if suffix == b"w" {
                2
            } else {
                1
            }
        }
        _ => {
            let (letter, tail) = (suffix[0], &suffix[1..]);
            let power = b"KMGTPEZYRQ"
                .iter()
                .position(|&c| c == letter.to_ascii_uppercase())?;
            let base: u64 = match tail {
                b"" | b"iB" => 1024,
                b"B" => 1000,
                _ => return None,
            };
            let mut m: u64 = 1;
            for _ in 0..=power {
                m = m.saturating_mul(base);
            }
            m
        }
    };
    Some((plus, minus, n.saturating_mul(mult)))
}

/// Borrows descriptor `fd` (open for as long as the borrow is used).
fn handle(fd: i32) -> oscall::BorrowedHandle<'static> {
    // SAFETY: descriptors are process-global; a closed one only makes a
    // call fail with EBADF.
    unsafe { oscall::BorrowedHandle::borrow_raw(fd) }
}

/// A file `tail` reads.
struct TailFile {
    name: Vec<u8>,
    fd: i32,
    /// What was read up to.
    pos: u64,
    /// Device and inode, for `--follow=name`.
    id: (u64, u64),
    regular: bool,
}

/// The start of the last `n` lines of the `size` first bytes of `fd`,
/// read backwards.
fn last_lines_start(fd: i32, size: u64, n: u64, delim: u8) -> Result<u64, sys::Error> {
    if n == 0 {
        return Ok(size);
    }
    let mut seen = 0;
    let mut end = size;
    let mut buf = vec![0u8; 64 * 1024];
    while end > 0 {
        let len = buf.len().min(end as usize);
        let start = end - len as u64;
        let mut got = 0;
        while got < len {
            match oscall::io::read_at(handle(fd), &mut buf[got..len], start + got as u64) {
                Ok(0) => break,
                Ok(k) => got += k,
                Err(e) => return Err(e),
            }
        }
        for i in (0..got).rev() {
            let off = start + i as u64;
            // A delimiter ending the file ends the last line, it does not
            // start one.
            if buf[i] == delim && off + 1 != size {
                seen += 1;
                if seen == n {
                    return Ok(off + 1);
                }
            }
        }
        end = start;
    }
    Ok(0)
}

/// Writes `data`; false (after reporting it) when that failed.
fn out(data: &[u8]) -> bool {
    match sys::write_all(1, data) {
        Ok(()) => true,
        Err(e) => {
            err(
                "tail",
                format!("error writing 'standard output': {}", sys::strerror(e)),
            );
            false
        }
    }
}

/// Copies `fd` from `from` (or its position, for a pipe) to the end,
/// skipping the first `skip` delimited records (`delim`) or bytes
/// (`None`). Returns where it ended, or `None` after an error.
fn copy_rest(f: &TailFile, from: u64, skip: u64, delim: Option<u8>) -> Option<u64> {
    let mut buf = vec![0u8; 64 * 1024];
    let mut pos = from;
    let mut skip = skip;
    loop {
        let r = if f.regular {
            oscall::io::read_at(handle(f.fd), &mut buf, pos)
        } else {
            sys::read(f.fd, &mut buf)
        };
        let n = match r {
            Ok(0) => return Some(pos),
            Ok(n) => n,
            Err(e) => {
                err(
                    "tail",
                    format!("error reading {}: {}", qf(&f.name), sys::strerror(e)),
                );
                return None;
            }
        };
        pos += n as u64;
        let mut chunk = &buf[..n];
        while skip > 0 && !chunk.is_empty() {
            match delim {
                None => {
                    let k = (skip as usize).min(chunk.len());
                    chunk = &chunk[k..];
                    skip -= k as u64;
                }
                Some(d) => match chunk.iter().position(|&b| b == d) {
                    Some(i) => {
                        chunk = &chunk[i + 1..];
                        skip -= 1;
                    }
                    None => chunk = &[],
                },
            }
        }
        if !chunk.is_empty() && !out(chunk) {
            return None;
        }
    }
}

/// `tail [-n [+]N | -c [+]N | -N] [-f|-F] [-q|-v] [-z] [-s SECS] [--pid=PID] [FILE]...`
pub fn tail(argv: &[Vec<u8>]) -> i32 {
    use super::HasArg::{No, Optional, Yes};
    const LONG: &[super::LongOpt] = &[
        ("bytes", b'c', Yes),
        ("follow", b'f', Optional),
        ("lines", b'n', Yes),
        ("max-unchanged-stats", b'M', Yes),
        ("pid", b'p', Yes),
        ("quiet", b'q', No),
        ("silent", b'q', No),
        ("retry", b'R', No),
        ("sleep-interval", b's', Yes),
        ("verbose", b'v', No),
        ("zero-terminated", b'z', No),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    // The obsolete forms: `-N[bcl][f]`, `+N[bcl][f]` alone before at most
    // one file.
    let mut args = argv.to_vec();
    if let Some(a) = args.get(1).cloned()
        && a.len() > 1
        && (a[0] == b'-' || a[0] == b'+')
        && a[1].is_ascii_digit()
        && (args.len() == 2 || (args.len() == 3 && !args[2].starts_with(b"-")))
    {
        let digits = a[1..].iter().take_while(|b| b.is_ascii_digit()).count();
        let mut rest = &a[1 + digits..];
        let mut letter = b'n';
        let mut n = a[1..1 + digits].to_vec();
        if let Some(&l) = rest.first()
            && b"bcl".contains(&l)
        {
            letter = if l == b'l' { b'n' } else { b'c' };
            if l == b'b' {
                n.push(b'b');
            }
            rest = &rest[1..];
        }
        if rest.is_empty() || rest == b"f" {
            if a[0] == b'+' {
                n.insert(0, b'+');
            }
            let mut new = vec![vec![b'-', letter], n];
            if rest == b"f" {
                new.push(b"-f".to_vec());
            }
            args.splice(1..2, new);
        }
    }
    let Some((opts, ops)) = super::getopt("tail", &args, "c:n:fFqvs:z", LONG, false) else {
        return 1;
    };
    let mut bytes = false;
    let mut count = (false, 10u64);
    let mut follow = false;
    let mut by_name = false;
    let mut retry = false;
    let mut headers: Option<bool> = None;
    let mut delim = b'\n';
    let mut interval = std::time::Duration::from_millis(200);
    let mut pid: Option<i32> = None;
    for (c, v) in &opts {
        let v = v.clone().unwrap_or_default();
        match c {
            b'h' => return super::help("tail", "[OPTION]... [FILE]..."),
            b'V' => return super::version("tail"),
            b'n' | b'c' => {
                bytes = *c == b'c';
                let Some((plus, _, n)) = parse_count(&v) else {
                    let what = if bytes { "bytes" } else { "lines" };
                    err("tail", format!("invalid number of {what}: {}", quote(&v)));
                    return 1;
                };
                count = (plus, n);
            }
            b'f' => {
                follow = true;
                match v.as_slice() {
                    b"" | b"descriptor" => by_name = false,
                    b"name" => by_name = true,
                    _ => {
                        err(
                            "tail",
                            format!("invalid argument {} for {}", quote(&v), quote(b"--follow")),
                        );
                        let valid = format!(
                            "Valid arguments are:\n  - {}\n  - {}\n",
                            quote(b"descriptor"),
                            quote(b"name")
                        );
                        let _ = sys::write_all(2, valid.as_bytes());
                        super::usage_hint("tail");
                        return 1;
                    }
                }
            }
            b'F' => {
                follow = true;
                by_name = true;
                retry = true;
            }
            b'R' => retry = true,
            b'q' => headers = Some(false),
            b'v' => headers = Some(true),
            b'z' => delim = 0,
            b's' => match std::str::from_utf8(&v)
                .ok()
                .and_then(|s| s.parse::<f64>().ok())
            {
                Some(s) if s >= 0.0 && s.is_finite() => {
                    interval = std::time::Duration::from_secs_f64(s);
                }
                _ => {
                    err("tail", format!("invalid number of seconds: {}", quote(&v)));
                    return 1;
                }
            },
            b'p' => match number::<i32>(&v) {
                Some(p) => pid = Some(p),
                None => {
                    err("tail", format!("invalid PID: {}", quote(&v)));
                    return 1;
                }
            },
            _ => {}
        }
    }
    let names = inputs(ops);
    let headers = headers.unwrap_or(names.len() > 1);
    let mut status = 0;
    let mut first_header = true;
    let mut files: Vec<Option<TailFile>> = Vec::new();
    let show = |name: &[u8]| -> String {
        if name == b"-" {
            "standard input".into()
        } else {
            String::from_utf8_lossy(name).into_owned()
        }
    };
    for name in &names {
        let fd = if name == b"-" {
            0
        } else {
            match sys::open(name, sys::OpenMode::Read) {
                Ok(fd) => fd,
                Err(e) => {
                    err(
                        "tail",
                        format!("cannot open {} for reading: {}", qf(name), sys::strerror(e)),
                    );
                    status = 1;
                    files.push(None);
                    continue;
                }
            }
        };
        let meta = oscall::fs::handle_metadata(handle(fd)).ok();
        let regular = meta.as_ref().is_some_and(oscall::fs::Metadata::is_file);
        let id = meta.as_ref().map_or((0, 0), |m| (m.device(), m.inode()));
        let size = meta.as_ref().map_or(0, oscall::fs::Metadata::len);
        if headers {
            let h = format!(
                "{}==> {} <==\n",
                if first_header { "" } else { "\n" },
                show(name)
            );
            first_header = false;
            if !out(h.as_bytes()) {
                return 1;
            }
        }
        let mut f = TailFile {
            name: name.clone(),
            fd,
            pos: 0,
            id,
            regular,
        };
        // Regular files are read from their current offset (`tail < f`).
        let base = if regular {
            oscall::io::seek(handle(fd), oscall::io::SeekFrom::Current(0)).unwrap_or(0)
        } else {
            0
        };
        let end = match (bytes, count, regular) {
            (_, (true, n), _) => {
                let skip = n.saturating_sub(1);
                if bytes {
                    copy_rest(&f, base, skip, None)
                } else {
                    copy_rest(&f, base, skip, Some(delim))
                }
            }
            (true, (false, n), true) => {
                let start = size.saturating_sub(n).max(base);
                copy_rest(&f, start, 0, None)
            }
            (false, (false, n), true) => match last_lines_start(fd, size, n, delim) {
                Ok(start) => copy_rest(&f, start.max(base), 0, None),
                Err(e) => {
                    err(
                        "tail",
                        format!("error reading {}: {}", qf(name), sys::strerror(e)),
                    );
                    None
                }
            },
            (_, (false, n), false) => {
                let mut data = Vec::new();
                match sys::read_to_end(fd, &mut data) {
                    Ok(()) => {
                        let start = if bytes {
                            data.len()
                                .saturating_sub(usize::try_from(n).unwrap_or(usize::MAX))
                        } else {
                            last_start_in(&data, n, delim)
                        };
                        if out(&data[start..]) {
                            Some(data.len() as u64)
                        } else {
                            None
                        }
                    }
                    Err(e) => {
                        err(
                            "tail",
                            format!("error reading {}: {}", qf(name), sys::strerror(e)),
                        );
                        None
                    }
                }
            }
        };
        match end {
            Some(e) => f.pos = e,
            None => {
                status = 1;
                if fd != 0 {
                    sys::close(fd);
                }
                files.push(None);
                continue;
            }
        }
        // Pipes and terminals are not followed.
        let followable = f.regular || (by_name && name != b"-");
        if follow && followable {
            files.push(Some(f));
        } else {
            if fd != 0 {
                sys::close(fd);
            }
            files.push(None);
        }
    }
    if !follow {
        return status;
    }
    if files.iter().all(Option::is_none) && !(by_name && retry) {
        if names.iter().any(|n| n != b"-") {
            err("tail", "no files remaining");
            return 1;
        }
        return status;
    }
    // As GNU, the last file counts as the one shown last.
    let last = Some(names.len() - 1);
    follow_files(
        &names, &mut files, by_name, retry, interval, pid, headers, last,
    )
}

/// The start of the last `n` records of `data`.
fn last_start_in(data: &[u8], n: u64, delim: u8) -> usize {
    if n == 0 {
        return data.len();
    }
    let body = data.strip_suffix(&[delim]).unwrap_or(data);
    let mut seen = 0;
    for i in (0..body.len()).rev() {
        if body[i] == delim {
            seen += 1;
            if seen == n {
                return i + 1;
            }
        }
    }
    0
}

/// Whether process `pid` runs: it exists (no ESRCH) and is not a zombie
/// (a child of the shell running this applet, not reaped yet).
fn process_alive(pid: i32) -> bool {
    if let Err(e) = sys::kill(pid, 0) {
        return e.raw_os_error() != 3;
    }
    let Ok(stat) = std::fs::read(format!("/proc/{pid}/stat")) else {
        return true;
    };
    // `pid (comm) S ...`: the state follows the last `)`.
    let state = stat
        .iter()
        .rposition(|&b| b == b')')
        .and_then(|i| stat.get(i + 2));
    state != Some(&b'Z')
}

/// `tail -f`: prints what is appended to the files until interrupted
/// (or until process `pid` is gone).
#[allow(clippy::too_many_arguments)]
fn follow_files(
    names: &[Vec<u8>],
    files: &mut [Option<TailFile>],
    by_name: bool,
    retry: bool,
    interval: std::time::Duration,
    pid: Option<i32>,
    headers: bool,
    mut last_shown: Option<usize>,
) -> i32 {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        for s in [sys::sig::SIGINT, 15] {
            if crate::trap::is_pending(s) {
                return 128 + s;
            }
        }
        let alive = pid.is_none_or(process_alive);
        for (k, slot) in files.iter_mut().enumerate() {
            if by_name {
                let name = &names[k];
                let now = oscall::fs::metadata(&name[..])
                    .ok()
                    .map(|m| (m.device(), m.inode()));
                match (slot.as_ref().map(|f| f.id), now) {
                    (Some(old), Some(new)) if old != new => {
                        err(
                            "tail",
                            format!("{} has been replaced;  following new file", qf(name)),
                        );
                        if let Some(f) = slot.take() {
                            sys::close(f.fd);
                        }
                    }
                    (Some(_), None) => {
                        err(
                            "tail",
                            format!(
                                "{} has become inaccessible: No such file or directory",
                                qf(name)
                            ),
                        );
                        if let Some(f) = slot.take() {
                            sys::close(f.fd);
                        }
                        continue;
                    }
                    (None, Some(_)) if retry => {
                        err(
                            "tail",
                            format!("{} has appeared;  following new file", qf(name)),
                        );
                    }
                    _ => {}
                }
                if slot.is_none()
                    && now.is_some()
                    && let Ok(fd) = sys::open(name, sys::OpenMode::Read)
                {
                    let m = oscall::fs::handle_metadata(handle(fd)).ok();
                    *slot = Some(TailFile {
                        name: name.clone(),
                        fd,
                        pos: 0,
                        id: m.as_ref().map_or((0, 0), |m| (m.device(), m.inode())),
                        regular: m.as_ref().is_some_and(oscall::fs::Metadata::is_file),
                    });
                }
            }
            let Some(f) = slot.as_mut() else {
                continue;
            };
            let size = oscall::fs::handle_metadata(handle(f.fd)).map_or(f.pos, |m| m.len());
            if f.regular && size < f.pos {
                err(
                    "tail",
                    format!("{}: file truncated", String::from_utf8_lossy(&f.name)),
                );
                f.pos = 0;
            }
            loop {
                let r = if f.regular {
                    oscall::io::read_at(handle(f.fd), &mut buf, f.pos)
                } else {
                    sys::read(f.fd, &mut buf)
                };
                let n = match r {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                if headers && last_shown != Some(k) {
                    let h = format!("\n==> {} <==\n", String::from_utf8_lossy(&f.name));
                    if !out(h.as_bytes()) {
                        return 1;
                    }
                    last_shown = Some(k);
                }
                if !out(&buf[..n]) {
                    return 1;
                }
                f.pos += n as u64;
            }
        }
        if !alive {
            return 0;
        }
        let _ = oscall::time::sleep(interval);
    }
}

// ---- tee --------------------------------------------------------------------------

/// `tee [-a] [FILE]...`
pub fn tee(argv: &[Vec<u8>]) -> i32 {
    let Some((flags, ops)) = super::parse_flags("tee", argv, b"ai") else {
        return 1;
    };
    let mode = if flags.contains(&b'a') {
        sys::OpenMode::Append
    } else {
        sys::OpenMode::Truncate
    };
    let mut status = 0;
    let mut fds = Vec::new();
    for p in &ops {
        match sys::open(p, mode) {
            Ok(fd) => fds.push(fd),
            Err(e) => {
                fail("tee", p, e);
                status = 1;
            }
        }
    }
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match sys::read(0, &mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if sys::write_all(1, &buf[..n]).is_err() {
                    status = 1;
                }
                for &fd in &fds {
                    if sys::write_all(fd, &buf[..n]).is_err() {
                        status = 1;
                    }
                }
            }
            Err(e) => {
                fail("tee", b"standard input", e);
                status = 1;
                break;
            }
        }
    }
    for fd in fds {
        sys::close(fd);
    }
    status
}

// ---- tr ---------------------------------------------------------------------------

/// The bytes of a `tr` set: escapes, ranges `a-z`, classes `[:alpha:]`,
/// repeats `[c*n]` (`[c*]` fills: `n` is 0).
fn tr_set(s: &[u8]) -> Result<Vec<(u8, Option<usize>)>, String> {
    let mut chars: Vec<(u8, bool)> = Vec::new(); // (byte, escaped)
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'\\' && i + 1 < s.len() {
            i += 1;
            let c = s[i];
            let v = match c {
                b'n' => b'\n',
                b't' => b'\t',
                b'r' => b'\r',
                b'a' => 7,
                b'b' => 8,
                b'f' => 12,
                b'v' => 11,
                b'0'..=b'7' => {
                    let mut v = 0u32;
                    let mut k = 0;
                    while k < 3 && i < s.len() && (b'0'..=b'7').contains(&s[i]) {
                        v = v * 8 + u32::from(s[i] - b'0');
                        i += 1;
                        k += 1;
                    }
                    i -= 1;
                    v as u8
                }
                other => other,
            };
            chars.push((v, true));
        } else {
            chars.push((s[i], false));
        }
        i += 1;
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let (c, esc) = chars[i];
        if c == b'[' && !esc {
            let rest: Vec<u8> = chars[i..].iter().map(|x| x.0).collect();
            if rest.starts_with(b"[:")
                && let Some(end) = rest.windows(2).position(|w| w == b":]")
            {
                let name = &rest[2..end];
                let class = crate::glob::Named::parse(name);
                if !matches!(class, crate::glob::Named::Invalid) {
                    for b in 0..=255u8 {
                        if b < 128 && class.matches(u32::from(b)) {
                            out.push((b, None));
                        }
                    }
                    i += end + 2;
                    continue;
                }
                return Err(format!(
                    "invalid character class '{}'",
                    String::from_utf8_lossy(name)
                ));
            }
            if rest.len() >= 4
                && rest[2] == b'*'
                && let Some(end) = rest.iter().position(|&b| b == b']')
                && end >= 3
            {
                let n = if end == 3 {
                    0
                } else {
                    let digits = &rest[3..end];
                    let r = if digits.starts_with(b"0") {
                        usize::from_str_radix(std::str::from_utf8(digits).unwrap_or("x"), 8)
                    } else {
                        std::str::from_utf8(digits).unwrap_or("x").parse()
                    };
                    r.map_err(|_| "invalid repeat count".to_string())?
                };
                out.push((rest[1], Some(n)));
                i += end + 1;
                continue;
            }
        }
        if i + 2 < chars.len() && chars[i + 1] == (b'-', false) {
            let hi = chars[i + 2].0;
            if hi < c {
                return Err(format!(
                    "range-endpoints of '{}-{}' are in reverse collating sequence order",
                    c as char, hi as char
                ));
            }
            for b in c..=hi {
                out.push((b, None));
            }
            i += 3;
            continue;
        }
        out.push((c, None));
        i += 1;
    }
    Ok(out)
}

/// Expands repeats: `[c*n]` is `n` copies, `[c*]` fills up to `len`.
fn tr_expand(set: &[(u8, Option<usize>)], len: usize) -> Vec<u8> {
    let fixed: usize = set.iter().map(|&(_, n)| n.unwrap_or(1)).sum();
    let mut out = Vec::new();
    for &(c, n) in set {
        match n {
            None => out.push(c),
            Some(0) => out.extend(std::iter::repeat_n(c, len.saturating_sub(fixed))),
            Some(n) => out.extend(std::iter::repeat_n(c, n)),
        }
    }
    out
}

/// `tr [-cdsC] SET1 [SET2]`
pub fn tr(argv: &[Vec<u8>]) -> i32 {
    let Some((flags, ops)) = super::parse_flags("tr", argv, b"cCds") else {
        return 1;
    };
    let complement = flags.contains(&b'c') || flags.contains(&b'C');
    let delete = flags.contains(&b'd');
    let squeeze = flags.contains(&b's');
    let need = if delete && squeeze || !delete && !squeeze {
        2
    } else {
        1
    };
    if ops.len() < need || (ops.is_empty()) {
        err("tr", "missing operand");
        return 1;
    }
    if ops.len() > need && !(need == 1 && squeeze && !delete) {
        err(
            "tr",
            format!("extra operand '{}'", String::from_utf8_lossy(&ops[need])),
        );
        return 1;
    }
    let parse = |s: &[u8]| match tr_set(s) {
        Ok(v) => Some(v),
        Err(e) => {
            err("tr", e);
            None
        }
    };
    let Some(s1) = parse(&ops[0]) else {
        return 1;
    };
    let mut set1 = tr_expand(&s1, 0);
    if complement {
        set1 = (0..=255u8).filter(|b| !set1.contains(b)).collect();
    }
    let set2 = match ops.get(1) {
        Some(s) => {
            let Some(s2) = parse(s) else {
                return 1;
            };
            tr_expand(&s2, set1.len())
        }
        None => Vec::new(),
    };
    let mut in1 = [false; 256];
    for &b in &set1 {
        in1[usize::from(b)] = true;
    }
    let translate = !delete && ops.len() > 1;
    if translate && set2.is_empty() {
        err("tr", "when not truncating set1, string2 must be non-empty");
        return 1;
    }
    let mut map: [u8; 256] = std::array::from_fn(|i| i as u8);
    if translate {
        for (k, &b) in set1.iter().enumerate() {
            map[usize::from(b)] = *set2.get(k).unwrap_or(set2.last().unwrap_or(&b));
        }
    }
    // The set squeezing applies to: SET2 when translating or deleting,
    // else SET1.
    let mut sq = [false; 256];
    let sq_set: &[u8] = if ops.len() > 1 { &set2 } else { &set1 };
    for &b in sq_set {
        sq[usize::from(b)] = true;
    }
    let mut last: Option<u8> = None;
    let mut out = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = match sys::read(0, &mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                fail("tr", b"read error", e);
                return 1;
            }
        };
        out.clear();
        for &b in &buf[..n] {
            if delete && in1[usize::from(b)] {
                continue;
            }
            let c = map[usize::from(b)];
            if squeeze && sq[usize::from(c)] && last == Some(c) {
                continue;
            }
            last = Some(c);
            out.push(c);
        }
        if emit(&out) != 0 {
            return 1;
        }
    }
    0
}

// ---- cut --------------------------------------------------------------------------

/// A list of ranges (`1,3-5,7-`), 1-based, inclusive.
fn ranges(s: &[u8]) -> Option<Vec<(usize, usize)>> {
    let mut v = Vec::new();
    for part in s.split(|&b| b == b',' || b == b' ') {
        let (lo, hi) = match part.iter().position(|&b| b == b'-') {
            Some(i) => {
                let lo = if i == 0 { 1 } else { number(&part[..i])? };
                let hi = if i + 1 == part.len() {
                    usize::MAX
                } else {
                    number(&part[i + 1..])?
                };
                (lo, hi)
            }
            None => {
                let n = number(part)?;
                (n, n)
            }
        };
        if lo == 0 || hi < lo {
            return None;
        }
        v.push((lo, hi));
    }
    Some(v)
}

/// `cut -b|-c|-f LIST [-d DELIM] [-s] [--complement]
/// [--output-delimiter=S] [FILE]...`
pub fn cut(argv: &[Vec<u8>]) -> i32 {
    let Some((opts, ops)) = getopts("cut", argv, b"sn", b"bcfd") else {
        return 1;
    };
    let mut list: Option<(u8, Vec<(usize, usize)>)> = None;
    let mut delim = b'\t';
    let mut only_delimited = false;
    let mut complement = false;
    let mut out_delim: Option<Vec<u8>> = None;
    for (c, v) in opts {
        match c {
            b'b' | b'c' | b'f' => {
                let Some(r) = ranges(&v) else {
                    err("cut", "invalid field range");
                    return 1;
                };
                list = Some((c, r));
            }
            b'd' => {
                if v.len() != 1 {
                    err("cut", "the delimiter must be a single character");
                    return 1;
                }
                delim = v[0];
            }
            b's' => only_delimited = true,
            b'-' if v == b"complement" => complement = true,
            b'-' if v.starts_with(b"output-delimiter=") => out_delim = Some(v[17..].to_vec()),
            b'-' => {
                err(
                    "cut",
                    format!("unrecognized option '--{}'", String::from_utf8_lossy(&v)),
                );
                return 1;
            }
            _ => {}
        }
    }
    let Some((kind, list)) = list else {
        err(
            "cut",
            "you must specify a list of bytes, characters, or fields",
        );
        return 1;
    };
    let selected = |i: usize| list.iter().any(|&(lo, hi)| i >= lo && i <= hi) != complement;
    let mut status = 0;
    let mut out = Vec::new();
    for p in inputs(ops) {
        let Some(data) = read_input("cut", &p) else {
            status = 1;
            continue;
        };
        for line in split_lines(&data) {
            if kind == b'f' {
                if !line.contains(&delim) {
                    if !only_delimited {
                        out.extend_from_slice(line);
                        out.push(b'\n');
                    }
                    continue;
                }
                let od = out_delim.clone().unwrap_or_else(|| vec![delim]);
                let mut first = true;
                for (k, f) in line.split(|&b| b == delim).enumerate() {
                    if selected(k + 1) {
                        if !first {
                            out.extend_from_slice(&od);
                        }
                        out.extend_from_slice(f);
                        first = false;
                    }
                }
            } else {
                let mut prev_sel = false;
                for (k, &b) in line.iter().enumerate() {
                    let sel = selected(k + 1);
                    if sel {
                        if let Some(od) = &out_delim
                            && !prev_sel
                            && k > 0
                            && out.last() != Some(&b'\n')
                            && !out.is_empty()
                        {
                            out.extend_from_slice(od);
                        }
                        out.push(b);
                    }
                    prev_sel = sel;
                }
            }
            out.push(b'\n');
        }
    }
    if emit(&out) != 0 {
        return 1;
    }
    status
}

// ---- sort -------------------------------------------------------------------------

/// How a key (or the whole line) compares.
#[derive(Clone, Copy, Default)]
struct KeyOpts {
    numeric: bool,
    general: bool,
    human: bool,
    reverse: bool,
    fold: bool,
    blanks: bool,
}

impl KeyOpts {
    fn any(&self) -> bool {
        self.numeric || self.general || self.human || self.reverse || self.fold || self.blanks
    }
}

/// `-k F[.C][OPTS][,F[.C][OPTS]]`
struct Key {
    start: (usize, usize),
    end: Option<(usize, usize)>,
    opts: KeyOpts,
}

fn key_opts(s: &[u8], o: &mut KeyOpts) -> Option<()> {
    for &c in s {
        match c {
            b'n' => o.numeric = true,
            b'g' => o.general = true,
            b'h' => o.human = true,
            b'r' => o.reverse = true,
            b'f' => o.fold = true,
            b'b' => o.blanks = true,
            _ => return None,
        }
    }
    Some(())
}

fn parse_key(s: &[u8]) -> Option<Key> {
    let mut opts = KeyOpts::default();
    let pos = |p: &[u8], opts: &mut KeyOpts| -> Option<(usize, usize)> {
        let digits_end = p
            .iter()
            .position(|b| !b.is_ascii_digit() && *b != b'.')
            .unwrap_or(p.len());
        key_opts(&p[digits_end..], opts)?;
        let p = &p[..digits_end];
        match p.iter().position(|&b| b == b'.') {
            Some(i) => Some((number(&p[..i])?, number(&p[i + 1..])?)),
            None => Some((number(p)?, 0)),
        }
    };
    let (a, b) = match s.iter().position(|&b| b == b',') {
        Some(i) => (&s[..i], Some(&s[i + 1..])),
        None => (s, None),
    };
    let start = pos(a, &mut opts)?;
    if start.0 == 0 {
        return None;
    }
    let end = match b {
        Some(b) => Some(pos(b, &mut opts)?),
        None => None,
    };
    Some(Key { start, end, opts })
}

/// The `(start, end)` byte offsets of field `n` (1-based) in `line`:
/// with a separator, between separators; without, a field is a run of
/// blanks then non-blanks.
fn field_bounds(line: &[u8], sep: Option<u8>, n: usize) -> Vec<(usize, usize)> {
    let mut v = Vec::new();
    match sep {
        Some(t) => {
            let mut s = 0;
            for (i, &b) in line.iter().enumerate() {
                if b == t {
                    v.push((s, i));
                    s = i + 1;
                }
            }
            v.push((s, line.len()));
        }
        None => {
            let mut i = 0;
            while i < line.len() {
                let s = i;
                while i < line.len() && (line[i] == b' ' || line[i] == b'\t') {
                    i += 1;
                }
                while i < line.len() && line[i] != b' ' && line[i] != b'\t' {
                    i += 1;
                }
                v.push((s, i));
                if v.len() > n {
                    break;
                }
            }
        }
    }
    v
}

fn skip_blanks(s: &[u8]) -> &[u8] {
    let i = s
        .iter()
        .position(|&b| b != b' ' && b != b'\t')
        .unwrap_or(s.len());
    &s[i..]
}

fn key_text<'a>(line: &'a [u8], k: &Key, sep: Option<u8>) -> &'a [u8] {
    let need = k.end.map_or(k.start.0, |e| e.0.max(k.start.0));
    let f = field_bounds(line, sep, need);
    let start = match f.get(k.start.0 - 1) {
        None => return b"",
        Some(&(s, e)) => {
            let field = &line[s..e];
            let field = if k.opts.blanks {
                skip_blanks(field)
            } else {
                field
            };
            let off = e - field.len();
            if k.start.1 > 0 {
                (off + k.start.1 - 1).min(e)
            } else {
                off
            }
        }
    };
    let end = match k.end {
        None => line.len(),
        Some((n, c)) => match f.get(n - 1) {
            None => line.len(),
            Some(&(s, e)) => {
                if c == 0 {
                    e
                } else {
                    let field = &line[s..e];
                    let field = if k.opts.blanks {
                        skip_blanks(field)
                    } else {
                        field
                    };
                    (e - field.len() + c).min(e)
                }
            }
        },
    };
    if end <= start { b"" } else { &line[start..end] }
}

/// The value of a number at the start of `s` (`-n`): blanks, a sign,
/// digits, a decimal point.
fn num_prefix(s: &[u8]) -> f64 {
    let s = skip_blanks(s);
    let mut end = 0;
    if s.first() == Some(&b'-') {
        end = 1;
    }
    while end < s.len() && s[end].is_ascii_digit() {
        end += 1;
    }
    if end < s.len() && s[end] == b'.' {
        end += 1;
        while end < s.len() && s[end].is_ascii_digit() {
            end += 1;
        }
    }
    std::str::from_utf8(&s[..end])
        .ok()
        .and_then(|t| t.parse().ok())
        .unwrap_or(0.0)
}

/// `-h`: a number with a suffix `K`, `M`, `G`...
fn human_value(s: &[u8]) -> f64 {
    let s = skip_blanks(s);
    let v = num_prefix(s);
    let mut end = usize::from(s.first() == Some(&b'-'));
    while end < s.len() && (s[end].is_ascii_digit() || s[end] == b'.') {
        end += 1;
    }
    let exp = match s.get(end) {
        Some(b'K' | b'k') => 1,
        Some(b'M') => 2,
        Some(b'G') => 3,
        Some(b'T') => 4,
        Some(b'P') => 5,
        Some(b'E') => 6,
        _ => 0,
    };
    // Sorted by suffix first, then value, as GNU does.
    let sign = if v < 0.0 { -1.0 } else { 1.0 };
    sign * (f64::from(exp) * 1e300 / 1e290 + v.abs())
}

/// `-g`: a general float (`1e3`, `inf`); not a number sorts first.
fn general_value(s: &[u8]) -> f64 {
    let s = skip_blanks(s);
    let mut best = f64::NEG_INFINITY;
    for end in (1..=s.len()).rev() {
        if let Some(v) = std::str::from_utf8(&s[..end])
            .ok()
            .and_then(|t| t.parse::<f64>().ok())
        {
            best = v;
            break;
        }
    }
    best
}

fn compare_with(a: &[u8], b: &[u8], o: &KeyOpts) -> std::cmp::Ordering {
    let (a, b) = if o.blanks {
        (skip_blanks(a), skip_blanks(b))
    } else {
        (a, b)
    };
    let ord = if o.numeric {
        num_prefix(a).total_cmp(&num_prefix(b))
    } else if o.general {
        general_value(a).total_cmp(&general_value(b))
    } else if o.human {
        human_value(a).total_cmp(&human_value(b))
    } else if o.fold {
        a.iter()
            .map(u8::to_ascii_uppercase)
            .cmp(b.iter().map(u8::to_ascii_uppercase))
    } else {
        a.cmp(b)
    };
    if o.reverse { ord.reverse() } else { ord }
}

/// `sort [-bfghnrsu] [-k KEY]... [-t SEP] [-o FILE] [FILE]...`
pub fn sort(argv: &[Vec<u8>]) -> i32 {
    let Some((opts, ops)) = getopts("sort", argv, b"bfghnrsuzcC", b"kto") else {
        return 2;
    };
    let mut global = KeyOpts::default();
    let mut keys: Vec<Key> = Vec::new();
    let mut sep: Option<u8> = None;
    let mut unique = false;
    let mut stable = false;
    let mut output: Option<Vec<u8>> = None;
    let mut zero = false;
    let mut check = false;
    for (c, v) in opts {
        match c {
            b'k' => match parse_key(&v) {
                Some(k) => keys.push(k),
                None => {
                    err(
                        "sort",
                        format!(
                            "invalid key specification '{}'",
                            String::from_utf8_lossy(&v)
                        ),
                    );
                    return 2;
                }
            },
            b't' => {
                if v.len() != 1 {
                    err("sort", "multi-character tab");
                    return 2;
                }
                sep = Some(v[0]);
            }
            b'o' => output = Some(v),
            b'u' => unique = true,
            b's' => stable = true,
            b'z' => zero = true,
            b'c' | b'C' => check = true,
            b'-' => {}
            c => {
                let _ = key_opts(&[c], &mut global);
            }
        }
    }
    for k in &mut keys {
        if !k.opts.any() {
            k.opts = global;
        }
    }
    let eol = if zero { 0 } else { b'\n' };
    let mut data = Vec::new();
    let mut status = 0;
    for p in inputs(ops) {
        match read_input("sort", &p) {
            Some(mut d) => {
                if !d.is_empty() && d.last() != Some(&eol) {
                    d.push(eol);
                }
                data.extend_from_slice(&d);
            }
            None => status = 2,
        }
    }
    if status != 0 {
        return status;
    }
    let mut lines: Vec<&[u8]> = data.split(|&b| b == eol).collect();
    lines.pop();
    let cmp_keys = |a: &[u8], b: &[u8]| -> std::cmp::Ordering {
        if keys.is_empty() {
            return compare_with(a, b, &global);
        }
        for k in &keys {
            let o = compare_with(key_text(a, k, sep), key_text(b, k, sep), &k.opts);
            if o != std::cmp::Ordering::Equal {
                return o;
            }
        }
        std::cmp::Ordering::Equal
    };
    let full = |a: &[u8], b: &[u8]| -> std::cmp::Ordering {
        let o = cmp_keys(a, b);
        if o != std::cmp::Ordering::Equal || unique || stable {
            return o;
        }
        // The last resort: the whole lines, bytewise.
        let o = a.cmp(b);
        if global.reverse { o.reverse() } else { o }
    };
    if check {
        for w in lines.windows(2) {
            let o = full(w[0], w[1]);
            if o == std::cmp::Ordering::Greater || (unique && o == std::cmp::Ordering::Equal) {
                return 1;
            }
        }
        return 0;
    }
    lines.sort_by(|a, b| full(a, b));
    if unique {
        lines.dedup_by(|b, a| cmp_keys(a, b) == std::cmp::Ordering::Equal);
    }
    let mut out = Vec::with_capacity(data.len());
    for l in lines {
        out.extend_from_slice(l);
        out.push(eol);
    }
    if let Some(path) = output {
        return match sys::open(&path, sys::OpenMode::Truncate) {
            Ok(fd) => {
                let r = sys::write_all(fd, &out);
                sys::close(fd);
                if r.is_err() { 2 } else { 0 }
            }
            Err(e) => {
                fail("sort", &path, e);
                2
            }
        };
    }
    if emit(&out) != 0 { 2 } else { 0 }
}

// ---- uniq -------------------------------------------------------------------------

/// `uniq [-cdiu] [-f N] [-s N] [INPUT [OUTPUT]]`
pub fn uniq(argv: &[Vec<u8>]) -> i32 {
    let Some((opts, ops)) = getopts("uniq", argv, b"cdiuD", b"fsw") else {
        return 1;
    };
    let has = |c: u8| opts.iter().any(|(o, _)| *o == c);
    let val = |c: u8| {
        opts.iter()
            .rev()
            .find(|(o, _)| *o == c)
            .and_then(|(_, v)| number::<usize>(v))
    };
    let (count, dups, uniques, icase) = (has(b'c'), has(b'd'), has(b'u'), has(b'i'));
    let (skip_f, skip_c, width) = (val(b'f').unwrap_or(0), val(b's').unwrap_or(0), val(b'w'));
    let input = ops.first().cloned().unwrap_or_else(|| b"-".to_vec());
    let Some(data) = read_input("uniq", &input) else {
        return 1;
    };
    let key = |l: &[u8]| -> Vec<u8> {
        let mut s = l;
        for _ in 0..skip_f {
            s = skip_blanks(s);
            let i = s
                .iter()
                .position(|&b| b == b' ' || b == b'\t')
                .unwrap_or(s.len());
            s = &s[i..];
        }
        let s = &s[skip_c.min(s.len())..];
        let s = &s[..width.unwrap_or(s.len()).min(s.len())];
        if icase {
            s.to_ascii_lowercase()
        } else {
            s.to_vec()
        }
    };
    let lines = split_lines(&data);
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let k = key(lines[i]);
        let mut j = i + 1;
        while j < lines.len() && key(lines[j]) == k {
            j += 1;
        }
        let n = j - i;
        if (!dups || n > 1) && (!uniques || n == 1) {
            if count {
                out.extend_from_slice(format!("{n:>7} ").as_bytes());
            }
            out.extend_from_slice(lines[i]);
            out.push(b'\n');
        }
        i = j;
    }
    if let Some(path) = ops.get(1) {
        return match sys::open(path, sys::OpenMode::Truncate) {
            Ok(fd) => {
                let r = sys::write_all(fd, &out);
                sys::close(fd);
                i32::from(r.is_err())
            }
            Err(e) => {
                fail("uniq", path, e);
                1
            }
        };
    }
    emit(&out)
}

// ---- seq --------------------------------------------------------------------------

/// Digits after the decimal point of a number as written.
fn decimals(s: &[u8]) -> usize {
    match s.iter().position(|&b| b == b'.') {
        Some(i) => s[i + 1..].iter().take_while(|b| b.is_ascii_digit()).count(),
        None => 0,
    }
}

/// `seq [-w] [-s SEP] [-f FMT] [FIRST [STEP]] LAST`
pub fn seq(argv: &[Vec<u8>]) -> i32 {
    let mut sep = b"\n".to_vec();
    let mut fmt: Option<Vec<u8>> = None;
    let mut width = false;
    let mut nums = Vec::new();
    let mut i = 1;
    while let Some(a) = argv.get(i) {
        let is_num = a.len() > 1 && a[0] == b'-' && (a[1].is_ascii_digit() || a[1] == b'.');
        match a.as_slice() {
            b"-w" | b"--equal-width" => width = true,
            b"-s" | b"-f" => {
                i += 1;
                let Some(v) = argv.get(i) else {
                    err("seq", "option requires an argument");
                    return 1;
                };
                if a == b"-s" {
                    sep = v.clone();
                } else {
                    fmt = Some(v.clone());
                }
            }
            b"--" => {
                nums.extend(argv[i + 1..].iter().cloned());
                break;
            }
            _ if a.starts_with(b"-s") && !is_num => sep = a[2..].to_vec(),
            _ if a.starts_with(b"-f") && !is_num => fmt = Some(a[2..].to_vec()),
            _ if a.starts_with(b"--separator=") => sep = a[12..].to_vec(),
            _ if a.starts_with(b"--format=") => fmt = Some(a[9..].to_vec()),
            _ => nums.push(a.clone()),
        }
        i += 1;
    }
    let (first, step, last) = match nums.as_slice() {
        [l] => (b"1".to_vec(), b"1".to_vec(), l.clone()),
        [f, l] => (f.clone(), b"1".to_vec(), l.clone()),
        [f, s, l] => (f.clone(), s.clone(), l.clone()),
        [] => {
            err("seq", "missing operand");
            return 1;
        }
        _ => {
            err(
                "seq",
                format!("extra operand '{}'", String::from_utf8_lossy(&nums[3])),
            );
            return 1;
        }
    };
    let parse = |s: &[u8]| -> Option<f64> {
        let t = std::str::from_utf8(s).ok()?.trim();
        t.parse::<f64>().ok().filter(|_| !t.is_empty())
    };
    let (Some(f), Some(st), Some(l)) = (parse(&first), parse(&step), parse(&last)) else {
        let bad = [&first, &step, &last]
            .into_iter()
            .find(|s| parse(s).is_none())
            .cloned()
            .unwrap_or_default();
        err(
            "seq",
            format!(
                "invalid floating point argument: '{}'",
                String::from_utf8_lossy(&bad)
            ),
        );
        return 1;
    };
    if st == 0.0 {
        err("seq", "invalid Zero increment value: '0'");
        return 1;
    }
    let prec = decimals(&first).max(decimals(&step));
    let mut values = Vec::new();
    let mut k = 0u64;
    loop {
        let v = f + st * k as f64;
        if (st > 0.0 && v > l + 1e-10 * st.abs()) || (st < 0.0 && v < l - 1e-10 * st.abs()) {
            break;
        }
        values.push(v);
        k += 1;
    }
    let mut texts: Vec<Vec<u8>> = match &fmt {
        Some(fm) => {
            let mut sh = crate::Shell::new(b"seq".to_vec(), true);
            values
                .iter()
                .map(|v| {
                    let mut buf = Vec::new();
                    crate::printf::format(&mut sh, fm, &[format!("{v}").into_bytes()], &mut buf);
                    buf
                })
                .collect()
        }
        None => values
            .iter()
            .map(|v| format!("{v:.prec$}").into_bytes())
            .collect(),
    };
    if width && fmt.is_none() {
        let w = texts
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .max(format!("{l:.prec$}").len());
        for t in &mut texts {
            let neg = t.first() == Some(&b'-');
            let body = if neg { t[1..].to_vec() } else { t.clone() };
            let mut n = if neg { b"-".to_vec() } else { Vec::new() };
            n.resize(w - body.len(), b'0');
            if neg {
                n[0] = b'-';
            }
            n.extend_from_slice(&body);
            *t = n;
        }
    }
    let mut out = texts.join(sep.as_slice());
    if !texts.is_empty() {
        out.push(b'\n');
    }
    emit(&out)
}

// ---- yes --------------------------------------------------------------------------

/// `yes [STRING]...`: until the output is closed (or an interrupt).
pub fn yes(argv: &[Vec<u8>]) -> i32 {
    let mut line = if argv.len() > 1 {
        argv[1..].join(&b' ')
    } else {
        b"y".to_vec()
    };
    line.push(b'\n');
    let mut chunk = Vec::with_capacity(8192);
    while chunk.len() + line.len() <= 8192 {
        chunk.extend_from_slice(&line);
    }
    loop {
        if sys::write_all(1, &chunk).is_err()
            || crate::trap::is_pending(sys::sig::SIGINT)
            || crate::trap::is_pending(15)
        {
            return 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tr_sets() {
        let s = tr_set(b"a-c\\n[:digit:]").unwrap();
        let b: Vec<u8> = s.iter().map(|x| x.0).collect();
        assert_eq!(b, b"abc\n0123456789");
        assert_eq!(tr_expand(&tr_set(b"[x*]").unwrap(), 3), b"xxx");
        assert_eq!(tr_expand(&tr_set(b"[x*2]y").unwrap(), 0), b"xxy");
    }

    #[test]
    fn tail_offsets() {
        assert_eq!(last_start_in(b"a\nb\nc\n", 2, b'\n'), 2);
        assert_eq!(last_start_in(b"a\nb\nc", 1, b'\n'), 4);
        assert_eq!(last_start_in(b"a\n", 5, b'\n'), 0);
        assert_eq!(parse_count(b"+2K"), Some((true, false, 2048)));
        assert_eq!(parse_count(b"1kB"), Some((false, false, 1000)));
        assert_eq!(parse_count(b"x"), None);
    }

    #[test]
    fn sort_keys() {
        let k = parse_key(b"2,2n").unwrap();
        assert!(k.opts.numeric);
        assert_eq!(key_text(b"a 10 x", &k, None), b" 10");
        let k = parse_key(b"2").unwrap();
        assert_eq!(key_text(b"a:b:c", &k, Some(b':')), b"b:c");
        assert_eq!(num_prefix(b" -1.5x"), -1.5);
    }

    #[test]
    fn cut_ranges() {
        assert_eq!(
            ranges(b"1,3-4,6-"),
            Some(vec![(1, 1), (3, 4), (6, usize::MAX)])
        );
        assert_eq!(ranges(b"-2"), Some(vec![(1, 2)]));
        assert_eq!(ranges(b"0"), None);
    }
}
