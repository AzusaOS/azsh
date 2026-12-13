//! Applets that filter text: tail, tee, tr, cut, sort, uniq, seq, yes.
//! Byte-oriented, as GNU coreutils in the C locale.

use super::{err, fail, number, qf, quote, read_input};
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
    use super::HasArg::{No, Optional};
    const LONG: &[super::LongOpt] = &[
        ("append", b'a', No),
        ("ignore-interrupts", b'i', No),
        ("output-error", b'o', Optional),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, ops)) = super::getopt("tee", argv, "aip", LONG, false) else {
        return 1;
    };
    if opts.iter().any(|o| o.0 == b'h') {
        return super::help("tee", "[OPTION]... [FILE]...");
    }
    if opts.iter().any(|o| o.0 == b'V') {
        return super::version("tee");
    }
    let flags: Vec<u8> = opts.iter().map(|o| o.0).collect();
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
            if rest.len() >= 5 && rest[1] == b'=' && rest[3] == b'=' && rest[4] == b']' {
                out.push((rest[2], None));
                i += 5;
                continue;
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
    use super::HasArg::No;
    const LONG: &[super::LongOpt] = &[
        ("complement", b'c', No),
        ("delete", b'd', No),
        ("squeeze-repeats", b's', No),
        ("truncate-set1", b't', No),
        ("help", b'h', No),
        ("version", b'V', No),
    ];
    let Some((opts, ops)) = super::getopt("tr", argv, "cCdst", LONG, false) else {
        return 1;
    };
    let has = |c: u8| opts.iter().any(|o| o.0 == c);
    if has(b'h') {
        return super::help("tr", "[OPTION]... STRING1 [STRING2]");
    }
    if has(b'V') {
        return super::version("tr");
    }
    let complement = has(b'c') || has(b'C');
    let delete = has(b'd');
    let squeeze = has(b's');
    let truncate = has(b't');
    let usage = |msg: String, more: Option<&str>| {
        err("tr", msg);
        if let Some(m) = more {
            let _ = sys::write_all(2, format!("{m}\n").as_bytes());
        }
        super::usage_hint("tr");
        1
    };
    let need = if delete == squeeze { 2 } else { 1 };
    if ops.is_empty() {
        return usage("missing operand".into(), None);
    }
    if ops.len() < need {
        let why = if delete {
            "Two strings must be given when both deleting and squeezing repeats."
        } else {
            "Two strings must be given when translating."
        };
        return usage(
            format!("missing operand after {}", quote(&ops[0])),
            Some(why),
        );
    }
    let max = if delete && !squeeze { 1 } else { 2 };
    if ops.len() > max {
        let why = (delete && !squeeze)
            .then_some("Only one string may be given when deleting without squeezing repeats.");
        return usage(format!("extra operand {}", quote(&ops[max])), why);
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
    if s1.iter().any(|x| x.1.is_some()) {
        err("tr", "the [c*] repeat construct may not appear in string1");
        return 1;
    }
    let translating = !delete && ops.len() > 1;
    if translating {
        let s2 = &ops[1];
        let mut k = 0;
        while let Some(p) = s2[k..].windows(2).position(|w| w == b"[:") {
            let start = k + p + 2;
            let Some(e) = s2[start..].windows(2).position(|w| w == b":]") else {
                break;
            };
            let name = &s2[start..start + e];
            if name != b"upper" && name != b"lower" {
                err(
                    "tr",
                    "when translating, the only character classes that may appear in\nstring2 are 'upper' and 'lower'",
                );
                return 1;
            }
            k = start + e + 2;
        }
        if s2.windows(2).any(|w| w == b"[=") && s2.windows(2).any(|w| w == b"=]") {
            err(
                "tr",
                "[=c=] expressions may not appear in string2 when translating",
            );
            return 1;
        }
    }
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
    if truncate && translating && set1.len() > set2.len() {
        set1.truncate(set2.len());
    }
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
fn ranges(s: &[u8], kind: u8) -> Result<Vec<(usize, usize)>, String> {
    let what = if kind == b'f' {
        "field"
    } else {
        "byte/character position"
    };
    let invalid = |p: &[u8]| format!("invalid {what} value {}", quote(p));
    let mut v = Vec::new();
    for part in s.split(|&b| b == b',' || b == b' ' || b == b'\t') {
        if part.is_empty() {
            return Err(format!(
                "{}s are numbered from 1",
                if kind == b'f' {
                    "field"
                } else {
                    "byte/character position"
                }
            ));
        }
        let num = |t: &[u8]| -> Result<usize, String> {
            if !t.iter().all(u8::is_ascii_digit) {
                return Err(if kind == b'f' {
                    invalid(t)
                } else {
                    format!("invalid byte/character position {}", quote(s))
                });
            }
            Ok(number::<u64>(t).map_or(usize::MAX, |n| usize::try_from(n).unwrap_or(usize::MAX)))
        };
        let (lo, hi) = match part.iter().position(|&b| b == b'-') {
            Some(i) => {
                if part.len() == 1 {
                    return Err("invalid range with no endpoint: -".into());
                }
                if part[i + 1..].contains(&b'-') {
                    return Err(format!("invalid {what} range"));
                }
                let lo = if i == 0 { 1 } else { num(&part[..i])? };
                let hi = if i + 1 == part.len() {
                    usize::MAX
                } else {
                    num(&part[i + 1..])?
                };
                if lo == 0 {
                    return Err(format!(
                        "{}s are numbered from 1",
                        if kind == b'f' {
                            "field"
                        } else {
                            "byte/character position"
                        }
                    ));
                }
                if hi < lo {
                    return Err("invalid decreasing range".into());
                }
                (lo, hi)
            }
            None => {
                let n = num(part)?;
                if n == 0 {
                    return Err(format!(
                        "{}s are numbered from 1",
                        if kind == b'f' {
                            "field"
                        } else {
                            "byte/character position"
                        }
                    ));
                }
                (n, n)
            }
        };
        v.push((lo, hi));
    }
    v.sort_unstable();
    Ok(v)
}

/// `cut -b|-c|-f LIST [-d DELIM] [-s] [-z] [--complement]
/// [--output-delimiter=S] [FILE]...`
pub fn cut(argv: &[Vec<u8>]) -> i32 {
    use super::HasArg::{No, Yes};
    const LONG: &[super::LongOpt] = &[
        ("bytes", b'b', Yes),
        ("characters", b'c', Yes),
        ("delimiter", b'd', Yes),
        ("fields", b'f', Yes),
        ("only-delimited", b's', No),
        ("complement", 0x80, No),
        ("output-delimiter", 0x81, Yes),
        ("zero-terminated", b'z', No),
        ("help", 0x82, No),
        ("version", 0x83, No),
    ];
    let Some((opts, ops)) = super::getopt("cut", argv, "b:c:d:f:nsz", LONG, false) else {
        return 1;
    };
    let usage = |msg: String| {
        err("cut", msg);
        super::usage_hint("cut");
        1
    };
    let mut list: Option<(u8, Vec<(usize, usize)>)> = None;
    let mut delim: Option<u8> = None;
    let mut only_delimited = false;
    let mut complement = false;
    let mut zero = false;
    let mut out_delim: Option<Vec<u8>> = None;
    for (c, v) in opts {
        let v = v.unwrap_or_default();
        match c {
            b'b' | b'c' | b'f' => {
                if list.is_some() {
                    return usage("only one list may be specified".into());
                }
                match ranges(&v, c) {
                    Ok(r) => list = Some((c, r)),
                    Err(e) => return usage(e),
                }
            }
            b'd' => {
                if v.len() > 1 {
                    return usage("the delimiter must be a single character".into());
                }
                delim = Some(v.first().copied().unwrap_or(0));
            }
            b's' => only_delimited = true,
            b'z' => zero = true,
            0x80 => complement = true,
            0x81 => out_delim = Some(v),
            0x82 => return super::help("cut", "OPTION... [FILE]..."),
            0x83 => return super::version("cut"),
            _ => {}
        }
    }
    let Some((kind, list)) = list else {
        return usage("you must specify a list of bytes, characters, or fields".into());
    };
    if kind != b'f' && delim.is_some() {
        return usage("an input delimiter makes sense\n\tonly when operating on fields".into());
    }
    if kind != b'f' && only_delimited {
        return usage(
            "suppressing non-delimited lines makes sense\n\tonly when operating on fields".into(),
        );
    }
    let delim = delim.unwrap_or(b'\t');
    let eol = if zero { 0 } else { b'\n' };
    let selected = |i: usize| list.iter().any(|&(lo, hi)| i >= lo && i <= hi) != complement;
    let mut status = 0;
    let mut out = Vec::new();
    for p in inputs(ops) {
        let Some(data) = read_input("cut", &p) else {
            status = 1;
            continue;
        };
        let mut lines: Vec<&[u8]> = data.split(|&b| b == eol).collect();
        if data.is_empty() || data.last() == Some(&eol) {
            lines.pop();
        }
        for line in lines {
            if kind == b'f' {
                if !line.contains(&delim) {
                    if !only_delimited {
                        out.extend_from_slice(line);
                        out.push(eol);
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
                            && out.last() != Some(&eol)
                            && !out.is_empty()
                        {
                            out.extend_from_slice(od);
                        }
                        out.push(b);
                    }
                    prev_sel = sel;
                }
            }
            out.push(eol);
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
    dictionary: bool,
    printable: bool,
    month: bool,
    version: bool,
    random: bool,
}

impl KeyOpts {
    fn any(&self) -> bool {
        self.numeric
            || self.general
            || self.human
            || self.reverse
            || self.fold
            || self.blanks
            || self.dictionary
            || self.printable
            || self.month
            || self.version
            || self.random
    }
}

/// `-k F[.C][OPTS][,F[.C][OPTS]]`, as GNU keeps it: 0-based `sword`
/// and `schar` (`None`: from the start of the line), 0-based `eword` and
/// the 1-based `echar` (0: to the end of the field; `None`: to the end
/// of the line).
struct Key {
    sword: Option<usize>,
    schar: usize,
    eword: Option<usize>,
    echar: usize,
    opts: KeyOpts,
    /// `b` given on the start (`skipsblanks`) and on the end (`skipeblanks`).
    sblanks: bool,
    eblanks: bool,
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
            b'd' => o.dictionary = true,
            b'i' => o.printable = true,
            b'M' => o.month = true,
            b'V' => o.version = true,
            b'R' => o.random = true,
            _ => return None,
        }
    }
    Some(())
}

fn parse_key(s: &[u8]) -> Option<Key> {
    let mut opts = KeyOpts::default();
    // A position: field, character, and whether it said `b`.
    let pos = |p: &[u8], opts: &mut KeyOpts| -> Option<(usize, Option<usize>, bool)> {
        let digits_end = p
            .iter()
            .position(|b| !b.is_ascii_digit() && *b != b'.')
            .unwrap_or(p.len());
        let flags = &p[digits_end..];
        key_opts(flags, opts)?;
        let p = &p[..digits_end];
        let b = flags.contains(&b'b');
        match p.iter().position(|&b| b == b'.') {
            Some(i) => Some((number(&p[..i])?, Some(number(&p[i + 1..])?), b)),
            None => Some((number(p)?, None, b)),
        }
    };
    let (a, b) = match s.iter().position(|&b| b == b',') {
        Some(i) => (&s[..i], Some(&s[i + 1..])),
        None => (s, None),
    };
    let (f, c, sblanks) = pos(a, &mut opts)?;
    if f == 0 || c == Some(0) {
        return None;
    }
    let (sword, schar) = (f - 1, c.map_or(0, |c| c - 1));
    let sword = (sword != 0 || schar != 0).then_some(sword);
    let (eword, echar, eblanks) = match b {
        Some(b) => {
            let (f, c, eb) = pos(b, &mut opts)?;
            if f == 0 {
                return None;
            }
            (Some(f - 1), c.unwrap_or(0), eb)
        }
        None => (None, 0, false),
    };
    if opts.blanks {
        // `b` anywhere sorts the key without leading blanks; where it
        // was given matters for the field positions.
        opts.blanks = sblanks || eblanks;
    }
    Some(Key {
        sword,
        schar,
        eword,
        echar,
        opts,
        sblanks,
        eblanks,
    })
}

fn is_blank(c: u8) -> bool {
    c == b' ' || c == b'\t'
}

/// Where key `k` starts in `line` (GNU's `begfield`).
fn begfield(line: &[u8], k: &Key, sep: Option<u8>) -> usize {
    let lim = line.len();
    let mut ptr = 0;
    let Some(mut sword) = k.sword else {
        return 0;
    };
    while ptr < lim && sword > 0 {
        sword -= 1;
        match sep {
            Some(t) => {
                ptr = line[ptr..]
                    .iter()
                    .position(|&c| c == t)
                    .map_or(lim, |i| ptr + i);
                if ptr < lim {
                    ptr += 1;
                }
            }
            None => {
                while ptr < lim && is_blank(line[ptr]) {
                    ptr += 1;
                }
                while ptr < lim && !is_blank(line[ptr]) {
                    ptr += 1;
                }
            }
        }
    }
    if k.sblanks {
        while ptr < lim && is_blank(line[ptr]) {
            ptr += 1;
        }
    }
    if k.schar < lim - ptr {
        ptr + k.schar
    } else {
        lim
    }
}

/// Where key `k` ends in `line` (GNU's `limfield`).
fn limfield(line: &[u8], k: &Key, sep: Option<u8>) -> usize {
    let lim = line.len();
    let Some(mut eword) = k.eword else {
        return lim;
    };
    let echar = k.echar;
    if echar == 0 {
        eword += 1;
    }
    let mut ptr = 0;
    while ptr < lim && eword > 0 {
        eword -= 1;
        match sep {
            Some(t) => {
                ptr = line[ptr..]
                    .iter()
                    .position(|&c| c == t)
                    .map_or(lim, |i| ptr + i);
                if ptr < lim && (eword > 0 || echar > 0) {
                    ptr += 1;
                }
            }
            None => {
                while ptr < lim && is_blank(line[ptr]) {
                    ptr += 1;
                }
                while ptr < lim && !is_blank(line[ptr]) {
                    ptr += 1;
                }
            }
        }
    }
    if echar != 0 {
        if k.eblanks {
            while ptr < lim && is_blank(line[ptr]) {
                ptr += 1;
            }
        }
        ptr = if echar < lim - ptr { ptr + echar } else { lim };
    }
    ptr
}

/// The bytes of key `k` in `line`.
fn key_bounds(line: &[u8], k: &Key, sep: Option<u8>) -> (usize, usize) {
    let beg = begfield(line, k, sep);
    (beg, limfield(line, k, sep).max(beg))
}

/// The text key `k` compares: a key from the start of the line skips
/// its blanks with `b` (GNU's `keycompare`).
fn key_text<'a>(line: &'a [u8], k: &Key, sep: Option<u8>) -> &'a [u8] {
    let (b, e) = key_bounds(line, k, sep);
    if k.sword.is_none() && k.sblanks {
        skip_blanks(&line[b..e])
    } else {
        &line[b..e]
    }
}

fn skip_blanks(s: &[u8]) -> &[u8] {
    let i = s.iter().position(|&b| !is_blank(b)).unwrap_or(s.len());
    &s[i..]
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
    if let Some(v) = hex_float(s) {
        return v.0;
    }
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

/// `-M`: the month a key names (0 for none).
fn month_value(s: &[u8]) -> u8 {
    let s = skip_blanks(s);
    const M: [&[u8]; 12] = [
        b"JAN", b"FEB", b"MAR", b"APR", b"MAY", b"JUN", b"JUL", b"AUG", b"SEP", b"OCT", b"NOV",
        b"DEC",
    ];
    if s.len() < 3 {
        return 0;
    }
    let up: Vec<u8> = s[..3].iter().map(u8::to_ascii_uppercase).collect();
    M.iter()
        .position(|m| *m == up.as_slice())
        .map_or(0, |i| i as u8 + 1)
}

/// The key bytes `-d`/`-i`/`-f` compare.
fn filtered(s: &[u8], o: &KeyOpts) -> Vec<u8> {
    s.iter()
        .filter(|&&c| !o.dictionary || c.is_ascii_alphanumeric() || c == b' ' || c == b'\t')
        .filter(|&&c| !o.printable || (0x20..0x7f).contains(&c))
        .map(|&c| if o.fold { c.to_ascii_uppercase() } else { c })
        .collect()
}

/// The random key of `-R`: a hash of the text with this run's seed.
fn random_key(s: &[u8]) -> u64 {
    static SEED: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let seed = *SEED.get_or_init(|| {
        let mut b = [0u8; 8];
        let _ = oscall::rand::fill(&mut b);
        u64::from_ne_bytes(b)
    });
    let mut h = seed ^ 0xcbf2_9ce4_8422_2325;
    for &c in s {
        h ^= u64::from(c);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn compare_with(a: &[u8], b: &[u8], o: &KeyOpts) -> std::cmp::Ordering {
    let ord = if o.random {
        random_key(a).cmp(&random_key(b))
    } else if o.month {
        month_value(a).cmp(&month_value(b))
    } else if o.version {
        super::ls::filevercmp(a, b)
    } else if o.dictionary || o.printable {
        filtered(a, o).cmp(&filtered(b, o))
    } else if o.numeric {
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

/// GNU's `default_key_compare`: no option but `-r` changes the key.
fn default_compare(o: &KeyOpts) -> bool {
    !(o.dictionary
        || o.printable
        || o.fold
        || o.blanks
        || o.numeric
        || o.general
        || o.human
        || o.month
        || o.version
        || o.random)
}

/// The width `--debug` gives `s`: a tab counts one, other control
/// characters none.
fn debug_width(s: &[u8]) -> usize {
    if super::utf8_locale() {
        String::from_utf8_lossy(s)
            .chars()
            .filter(|&c| c == '\t' || !c.is_control())
            .count()
    } else {
        s.iter()
            .filter(|&&c| c == b'\t' || (0x20..0x7f).contains(&c))
            .count()
    }
}

/// The length of the number GNU's `traverse_raw_number` reads at the
/// start of `s`, if it has a digit.
fn raw_number_len(s: &[u8]) -> Option<usize> {
    let mut i = 0;
    let mut digit = false;
    while i < s.len() && s[i].is_ascii_digit() {
        i += 1;
        digit = true;
    }
    if s.get(i) == Some(&b'.') {
        let mut j = i + 1;
        while j < s.len() && s[j].is_ascii_digit() {
            j += 1;
            digit = true;
        }
        i = j;
    }
    digit.then_some(i)
}

/// A hexadecimal float (`0x1.8p3`) at the start of `s`, as `strtold`
/// reads it: its value and length.
fn hex_float(s: &[u8]) -> Option<(f64, usize)> {
    let neg = s.first() == Some(&b'-');
    let mut i = usize::from(matches!(s.first(), Some(b'+' | b'-')));
    if !(s.get(i) == Some(&b'0') && matches!(s.get(i + 1), Some(b'x' | b'X'))) {
        return None;
    }
    i += 2;
    let (mut v, mut digits, mut scale) = (0f64, false, 0i32);
    let mut frac = false;
    while let Some(&c) = s.get(i) {
        if c == b'.' && !frac {
            frac = true;
        } else if let Some(d) = (c as char).to_digit(16) {
            v = v * 16.0 + f64::from(d);
            digits = true;
            if frac {
                scale -= 4;
            }
        } else {
            break;
        }
        i += 1;
    }
    if !digits {
        return None;
    }
    if matches!(s.get(i), Some(b'p' | b'P')) {
        let mut j = i + 1;
        let eneg = s.get(j) == Some(&b'-');
        if matches!(s.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        let st = j;
        let mut e = 0i32;
        while let Some(c) = s.get(j).filter(|c| c.is_ascii_digit()) {
            e = e.saturating_mul(10).saturating_add(i32::from(c - b'0'));
            j += 1;
        }
        if j > st {
            scale += if eneg { -e } else { e };
            i = j;
        }
    }
    let v = v * 2f64.powi(scale);
    Some((if neg { -v } else { v }, i))
}

/// The length of the float `strtold` reads at the start of `s`.
fn float_len(s: &[u8]) -> usize {
    if let Some((_, n)) = hex_float(s) {
        return n;
    }
    let mut i = usize::from(matches!(s.first(), Some(b'+' | b'-')));
    let rest = &s[i..];
    let lower: Vec<u8> = rest.iter().take(8).map(u8::to_ascii_lowercase).collect();
    if lower.starts_with(b"infinity") {
        return i + 8;
    }
    if lower.starts_with(b"inf") || lower.starts_with(b"nan") {
        return i + 3;
    }
    let start = i;
    while i < s.len() && s[i].is_ascii_digit() {
        i += 1;
    }
    let mut digits = i > start;
    if s.get(i) == Some(&b'.') {
        let mut j = i + 1;
        while j < s.len() && s[j].is_ascii_digit() {
            j += 1;
        }
        digits |= j > i + 1;
        if digits {
            i = j;
        }
    }
    if !digits {
        return 0;
    }
    if matches!(s.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        if matches!(s.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        if s.get(j).is_some_and(u8::is_ascii_digit) {
            while j < s.len() && s[j].is_ascii_digit() {
                j += 1;
            }
            i = j;
        }
    }
    i
}

/// The underline of key `k` (`None`: the whole line) under `line`, as
/// GNU's `debug_key`.
fn debug_key(line: &[u8], k: Option<&Key>, sep: Option<u8>, out: &mut Vec<u8>) {
    let mut beg = 0;
    let mut lim = line.len();
    if let Some(k) = k {
        if k.sword.is_some() {
            beg = begfield(line, k, sep);
        }
        if k.eword.is_some() {
            lim = limfield(line, k, sep).max(beg);
        }
        let o = &k.opts;
        if (k.sblanks && k.sword.is_none()) || o.month || o.numeric || o.general || o.human {
            while beg < lim && is_blank(line[beg]) {
                beg += 1;
            }
            let field = &line[beg..lim];
            let len = if o.month {
                if month_value(field) > 0 { 3 } else { 0 }
            } else if o.general {
                float_len(field)
            } else if o.numeric || o.human {
                let neg = usize::from(field.first() == Some(&b'-'));
                match raw_number_len(&field[neg..]) {
                    Some(n) => {
                        let unit = o.human
                            && matches!(
                                field.get(neg + n),
                                Some(
                                    b'K' | b'k'
                                        | b'M'
                                        | b'G'
                                        | b'T'
                                        | b'P'
                                        | b'E'
                                        | b'Z'
                                        | b'Y'
                                        | b'R'
                                        | b'Q'
                                )
                            );
                        neg + n + usize::from(unit)
                    }
                    None => 0,
                }
            } else {
                field.len()
            };
            lim = beg + len;
        }
    }
    out.resize(out.len() + debug_width(&line[..beg]), b' ');
    match debug_width(&line[beg..lim]) {
        0 => out.extend_from_slice(b"^ no match for key\n"),
        w => {
            out.resize(out.len() + w, b'_');
            out.push(b'\n');
        }
    }
}

/// A line as `--debug` shows it (tabs as `>`), then its keys, then the
/// whole line for the last-resort comparison.
fn debug_line(line: &[u8], keys: &[&Key], sep: Option<u8>, no_last: bool, out: &mut Vec<u8>) {
    out.extend(line.iter().map(|&c| if c == b'\t' { b'>' } else { c }));
    out.push(b'\n');
    for k in keys {
        debug_key(line, Some(k), sep, out);
    }
    if keys.is_empty() || !no_last {
        debug_key(line, None, sep, out);
    }
}

/// The warnings of `--debug` (GNU's `key_warnings`), after the locale.
fn debug_warnings(
    keys: &[&Key],
    global: &KeyOpts,
    gkey_only: bool,
    sep: Option<u8>,
    no_last: bool,
) {
    let locale = [&b"LC_ALL"[..], b"LC_COLLATE", b"LANG"]
        .iter()
        .find_map(|n| super::getenv(n).filter(|v| !v.is_empty()))
        .unwrap_or_else(|| b"C".to_vec());
    if locale == b"C" || locale == b"POSIX" {
        err(
            "sort",
            "text ordering performed using simple byte comparison",
        );
    } else {
        err(
            "sort",
            format!(
                "text ordering performed using {} sorting rules",
                quote(&locale)
            ),
        );
    }
    let mut ug = *global;
    let (mut basic, mut general, mut basic_span, mut general_span) = (false, false, false, false);
    for (n, k) in keys.iter().enumerate() {
        let n = n + 1;
        let o = &k.opts;
        let numeric = o.numeric || o.general || o.human;
        if numeric {
            if o.general {
                general = true;
            } else {
                basic = true;
            }
        }
        let zero_width = matches!((k.sword, k.eword), (Some(s), Some(e)) if e < s);
        if zero_width {
            err(
                "sort",
                format!("key {n} has zero width and will be ignored"),
            );
        }
        let implicit = numeric || o.month;
        let line_offset = k.eword == Some(0) && k.echar != 0;
        if !zero_width
            && !gkey_only
            && sep.is_none()
            && !line_offset
            && ((!k.sblanks && !implicit)
                || (!k.sblanks && k.schar != 0)
                || (!k.eblanks && k.echar != 0))
        {
            err(
                "sort",
                format!("leading blanks are significant in key {n}; consider also specifying 'b'"),
            );
        }
        if !gkey_only && numeric {
            let sw = k.sword.map_or(1, |s| s + 1);
            if k.eword.is_none_or(|e| sw < e + 1) {
                err(
                    "sort",
                    format!("key {n} is numeric and spans multiple fields"),
                );
                if o.general {
                    general_span = true;
                } else {
                    basic_span = true;
                }
            }
        }
        ug.dictionary &= !o.dictionary;
        ug.printable &= !o.printable;
        ug.fold &= !o.fold;
        ug.blanks &= !(k.sblanks || k.eblanks);
        ug.month &= !o.month;
        ug.numeric &= !o.numeric;
        ug.general &= !o.general;
        ug.human &= !o.human;
        ug.random &= !o.random;
        ug.version &= !o.version;
        ug.reverse &= !o.reverse;
    }
    let mut warned = false;
    if basic_span || general_span {
        match sep {
            Some(b'.') => {
                err(
                    "sort",
                    format!(
                        "field separator {} is treated as a decimal point in numbers",
                        quote(b".")
                    ),
                );
                warned = true;
            }
            Some(b'-') if basic_span || general_span => err(
                "sort",
                format!(
                    "field separator {} is treated as a minus sign in numbers",
                    quote(b"-")
                ),
            ),
            Some(b'+') if general_span => err(
                "sort",
                format!(
                    "field separator {} is treated as a plus sign in numbers",
                    quote(b"+")
                ),
            ),
            _ => {}
        }
    }
    if (basic || general) && !warned {
        err(
            "sort",
            format!(
                "numbers use {} as a decimal point in this locale",
                quote(b".")
            ),
        );
    }
    let has_keys = !keys.is_empty();
    if !default_compare(&ug) || (ug.reverse && no_last && has_keys) {
        let mut opts = String::new();
        for (on, c) in [
            (ug.blanks, 'b'),
            (ug.dictionary, 'd'),
            (ug.fold, 'f'),
            (ug.general, 'g'),
            (ug.human, 'h'),
            (ug.printable, 'i'),
            (ug.month, 'M'),
            (ug.numeric, 'n'),
            (ug.random, 'R'),
            (ug.reverse && no_last, 'r'),
            (ug.version, 'V'),
        ] {
            if on {
                opts.push(c);
            }
        }
        if opts.len() == 1 {
            err("sort", format!("option '-{opts}' is ignored"));
        } else {
            err("sort", format!("options '-{opts}' are ignored"));
        }
    }
    if ug.reverse && !no_last && has_keys {
        err("sort", "option '-r' only applies to last-resort comparison");
    }
}

/// `sort [-bcCdfghiMmnRrsuVz] [-k KEY]... [-t SEP] [-o FILE] [FILE]...`
pub fn sort(argv: &[Vec<u8>]) -> i32 {
    use super::HasArg::{No, Optional, Yes};
    const LONG: &[super::LongOpt] = &[
        ("ignore-leading-blanks", b'b', No),
        ("check", 0x80, Optional),
        ("dictionary-order", b'd', No),
        ("ignore-case", b'f', No),
        ("general-numeric-sort", b'g', No),
        ("human-numeric-sort", b'h', No),
        ("ignore-nonprinting", b'i', No),
        ("key", b'k', Yes),
        ("merge", b'm', No),
        ("month-sort", b'M', No),
        ("numeric-sort", b'n', No),
        ("output", b'o', Yes),
        ("random-sort", b'R', No),
        ("random-source", 0x81, Yes),
        ("reverse", b'r', No),
        ("sort", 0x82, Yes),
        ("stable", b's', No),
        ("buffer-size", b'S', Yes),
        ("field-separator", b't', Yes),
        ("temporary-directory", b'T', Yes),
        ("unique", b'u', No),
        ("version-sort", b'V', No),
        ("zero-terminated", b'z', No),
        ("parallel", 0x83, Yes),
        ("batch-size", 0x84, Yes),
        ("compress-program", 0x85, Yes),
        ("debug", 0x86, No),
        ("files0-from", 0x87, Yes),
        ("help", 0x88, No),
        ("version", 0x89, No),
    ];
    let Some((opts, ops)) = super::getopt("sort", argv, "bcCdfghik:mMno:rRsS:t:T:uVz", LONG, false)
    else {
        return 2;
    };
    let mut global = KeyOpts::default();
    let mut keys: Vec<Key> = Vec::new();
    let mut sep: Option<u8> = None;
    let mut unique = false;
    let mut stable = false;
    let mut output: Option<Vec<u8>> = None;
    let mut zero = false;
    // 0: no check, 1: -c, 2: -C.
    let mut check = 0;
    let mut ops = ops;
    let mut merge = false;
    let mut debug = false;
    for (c, v) in opts {
        let v = v.unwrap_or_default();
        match c {
            b'm' => merge = true,
            b'k' => {
                let fields = v.split(|&b| b == b',').collect::<Vec<_>>();
                if fields.iter().any(|f| {
                    f.split(|&b| b == b'.')
                        .next()
                        .is_some_and(|n| !n.is_empty() && n.iter().all(|&b| b == b'0'))
                }) {
                    err(
                        "sort",
                        format!(
                            "field number is zero: invalid field specification {}",
                            quote(&v)
                        ),
                    );
                    return 2;
                }
                match parse_key(&v) {
                    Some(k) => keys.push(k),
                    None => {
                        err(
                            "sort",
                            format!(
                                "invalid number at field start: invalid count at start of {}",
                                quote(&v)
                            ),
                        );
                        return 2;
                    }
                }
            }
            b't' => {
                if v.is_empty() {
                    err("sort", "empty tab");
                    return 2;
                }
                if v.len() != 1 && v != b"\\0" {
                    err("sort", format!("multi-character tab {}", quote(&v)));
                    return 2;
                }
                sep = Some(if v.len() == 1 { v[0] } else { 0 });
            }
            b'o' => output = Some(v),
            b'u' => unique = true,
            b's' => stable = true,
            b'z' => zero = true,
            b'c' => check = 1,
            b'C' => check = 2,
            0x80 => {
                check = match v.as_slice() {
                    b"" | b"diagnose-first" => 1,
                    b"quiet" | b"silent" => 2,
                    _ => {
                        err(
                            "sort",
                            format!("invalid argument {} for {}", quote(&v), quote(b"--check")),
                        );
                        return 2;
                    }
                }
            }
            0x82 => {
                let c = match v.as_slice() {
                    b"general-numeric" => b'g',
                    b"human-numeric" => b'h',
                    b"month" => b'M',
                    b"numeric" => b'n',
                    b"random" => b'R',
                    b"version" => b'V',
                    _ => {
                        err(
                            "sort",
                            format!("invalid argument {} for {}", quote(&v), quote(b"--sort")),
                        );
                        return 2;
                    }
                };
                let _ = key_opts(&[c], &mut global);
            }
            0x87 => {
                let Some(list) = read_input("sort", &v) else {
                    return 2;
                };
                ops = list
                    .split(|&b| b == 0)
                    .filter(|n| !n.is_empty())
                    .map(<[u8]>::to_vec)
                    .collect();
            }
            0x88 => return super::help("sort", "[OPTION]... [FILE]..."),
            0x89 => return super::version("sort"),
            0x86 => debug = true,
            b'S' | b'T' | 0x81 | 0x83 | 0x84 | 0x85 => {}
            c => {
                let _ = key_opts(&[c], &mut global);
            }
        }
    }
    for k in &mut keys {
        if !k.opts.any() {
            k.opts = global;
            k.sblanks = global.blanks;
            k.eblanks = global.blanks;
        }
    }
    // The keys `--debug` shows: with none, the whole line when an option
    // changes how it compares.
    let mut debug_keys: Vec<&Key> = keys.iter().collect();
    let gkey = Key {
        sword: None,
        schar: 0,
        eword: None,
        echar: 0,
        opts: global,
        sblanks: global.blanks,
        eblanks: global.blanks,
    };
    let gkey_only = keys.is_empty() && !default_compare(&global);
    if gkey_only {
        debug_keys.push(&gkey);
    }
    if debug {
        if check > 0 || output.is_some() {
            let o = if check == 2 {
                'C'
            } else if check == 1 {
                'c'
            } else {
                'o'
            };
            err("sort", format!("options '-{o} --debug' are incompatible"));
            return 2;
        }
        debug_warnings(&debug_keys, &global, gkey_only, sep, unique || stable);
    }
    let eol = if zero { 0 } else { b'\n' };
    let mut data = Vec::new();
    let mut status = 0;
    let names = inputs(ops);
    // Where each file's lines start (for `-c` messages).
    let mut starts: Vec<(usize, Vec<u8>)> = Vec::new();
    for p in &names {
        let d = if p == b"-" {
            let mut d = Vec::new();
            sys::read_to_end(0, &mut d).map(|()| d)
        } else {
            std::fs::read(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(p))
                .map_err(|e| sys::Error::from_raw_os_error(e.raw_os_error().unwrap_or(0)))
        };
        match d {
            Ok(mut d) => {
                if !d.is_empty() && d.last() != Some(&eol) {
                    d.push(eol);
                }
                starts.push((data.len(), p.clone()));
                data.extend_from_slice(&d);
            }
            Err(e) => {
                err(
                    "sort",
                    format!(
                        "cannot read: {}: {}",
                        String::from_utf8_lossy(p),
                        sys::strerror(e)
                    ),
                );
                status = 2;
            }
        }
    }
    if status != 0 {
        return status;
    }
    let mut lines: Vec<&[u8]> = data.split(|&b| b == eol).collect();
    lines.pop();
    let cmp_keys = |a: &[u8], b: &[u8]| -> std::cmp::Ordering {
        if keys.is_empty() {
            return compare_with(key_text(a, &gkey, sep), key_text(b, &gkey, sep), &global);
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
        if o != std::cmp::Ordering::Equal || unique || stable || global.random {
            return o;
        }
        // The last resort: the whole lines, bytewise.
        let o = a.cmp(b);
        if global.reverse { o.reverse() } else { o }
    };
    if check > 0 {
        if names.len() > 1 {
            err(
                "sort",
                format!("extra operand {} not allowed with -c", quote(&names[1])),
            );
            return 2;
        }
        for (k, w) in lines.windows(2).enumerate() {
            let o = full(w[0], w[1]);
            if o == std::cmp::Ordering::Greater || (unique && o == std::cmp::Ordering::Equal) {
                if check == 1 {
                    let _ = &starts;
                    err(
                        "sort",
                        format!(
                            "{}:{}: disorder: {}",
                            String::from_utf8_lossy(&names[0]),
                            k + 2,
                            String::from_utf8_lossy(w[1])
                        ),
                    );
                }
                return 1;
            }
        }
        return 0;
    }
    if merge {
        // The inputs are sorted: take the least head each time, the
        // first file's on ties.
        let mut runs: Vec<&[&[u8]]> = Vec::new();
        let mut at = 0;
        for (k, (start, _)) in starts.iter().enumerate() {
            let end = starts.get(k + 1).map_or(data.len(), |s| s.0);
            let n = data[*start..end].iter().filter(|&&b| b == eol).count();
            runs.push(&lines[at..at + n]);
            at += n;
        }
        let mut merged: Vec<&[u8]> = Vec::with_capacity(lines.len());
        loop {
            let mut best: Option<usize> = None;
            for (k, r) in runs.iter().enumerate() {
                if let Some(h) = r.first()
                    && best.is_none_or(|b| full(h, runs[b][0]) == std::cmp::Ordering::Less)
                {
                    best = Some(k);
                }
            }
            let Some(b) = best else {
                break;
            };
            merged.push(runs[b][0]);
            runs[b] = &runs[b][1..];
        }
        lines = merged;
    } else {
        lines.sort_by(|a, b| full(a, b));
    }
    if unique {
        lines.dedup_by(|b, a| cmp_keys(a, b) == std::cmp::Ordering::Equal);
    }
    let mut out = Vec::with_capacity(data.len());
    for l in lines {
        if debug {
            debug_line(l, &debug_keys, sep, unique || stable, &mut out);
            continue;
        }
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
    use super::HasArg::{No, Optional, Yes};
    const LONG: &[super::LongOpt] = &[
        ("count", b'c', No),
        ("repeated", b'd', No),
        ("all-repeated", b'D', Optional),
        ("group", 0x80, Optional),
        ("ignore-case", b'i', No),
        ("unique", b'u', No),
        ("skip-fields", b'f', Yes),
        ("skip-chars", b's', Yes),
        ("check-chars", b'w', Yes),
        ("zero-terminated", b'z', No),
        ("help", 0x81, No),
        ("version", 0x82, No),
    ];
    let Some((opts, ops)) = super::getopt("uniq", argv, "cdD::f:is:uw:z", LONG, false) else {
        return 1;
    };
    let (mut count, mut dups, mut uniques, mut icase, mut zero) =
        (false, false, false, false, false);
    let (mut skip_f, mut skip_c, mut width) = (0usize, 0usize, None::<usize>);
    // -D: 0 none, 1 none-separated, 2 prepend, 3 separate.
    let mut all_rep = 0u8;
    // --group: 0 off, else separate/prepend/append/both as 1..4.
    let mut group = 0u8;
    for (c, v) in &opts {
        let v = v.clone().unwrap_or_default();
        let num = |what: &str| -> Result<usize, i32> {
            match std::str::from_utf8(&v)
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
            {
                Some(n) => Ok(usize::try_from(n).unwrap_or(usize::MAX)),
                None => {
                    err(
                        "uniq",
                        format!("{}: invalid number of {what}", String::from_utf8_lossy(&v)),
                    );
                    Err(1)
                }
            }
        };
        match c {
            b'c' => count = true,
            b'd' => dups = true,
            b'u' => uniques = true,
            b'i' => icase = true,
            b'z' => zero = true,
            b'f' => match num("fields to skip") {
                Ok(n) => skip_f = n,
                Err(e) => return e,
            },
            b's' => match num("bytes to skip") {
                Ok(n) => skip_c = n,
                Err(e) => return e,
            },
            b'w' => match num("bytes to compare") {
                Ok(n) => width = Some(n),
                Err(e) => return e,
            },
            b'D' => {
                all_rep = match v.as_slice() {
                    b"" | b"none" => 1,
                    b"prepend" => 2,
                    b"separate" => 3,
                    _ => {
                        err(
                            "uniq",
                            format!(
                                "invalid argument {} for {}",
                                quote(&v),
                                quote(b"--all-repeated")
                            ),
                        );
                        return 1;
                    }
                }
            }
            0x80 => {
                group = match v.as_slice() {
                    b"" | b"separate" => 1,
                    b"prepend" => 2,
                    b"append" => 3,
                    b"both" => 4,
                    _ => {
                        err(
                            "uniq",
                            format!("invalid argument {} for {}", quote(&v), quote(b"--group")),
                        );
                        return 1;
                    }
                }
            }
            0x81 => return super::help("uniq", "[OPTION]... [INPUT [OUTPUT]]"),
            0x82 => return super::version("uniq"),
            _ => {}
        }
    }
    if ops.len() > 2 {
        err("uniq", format!("extra operand {}", quote(&ops[2])));
        super::usage_hint("uniq");
        return 1;
    }
    if group > 0 && (count || dups || uniques || all_rep > 0) {
        err("uniq", "--group is mutually exclusive with -c/-d/-D/-u");
        super::usage_hint("uniq");
        return 1;
    }
    if count && all_rep > 0 {
        err(
            "uniq",
            "printing all duplicated lines and repeat counts is meaningless",
        );
        super::usage_hint("uniq");
        return 1;
    }
    let eol = if zero { 0 } else { b'\n' };
    let input = ops.first().cloned().unwrap_or_else(|| b"-".to_vec());
    let Some(data) = read_input("uniq", &input) else {
        return 1;
    };
    let key = |l: &[u8]| -> Vec<u8> {
        let mut s = l;
        for _ in 0..skip_f {
            let i = s
                .iter()
                .position(|&b| b != b' ' && b != b'\t')
                .unwrap_or(s.len());
            s = &s[i..];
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
    let mut lines: Vec<&[u8]> = data.split(|&b| b == eol).collect();
    if data.is_empty() || data.last() == Some(&eol) {
        lines.pop();
    }
    let mut out = Vec::new();
    let mut i = 0;
    let mut first_group = true;
    while i < lines.len() {
        let k = key(lines[i]);
        let mut j = i + 1;
        while j < lines.len() && key(lines[j]) == k {
            j += 1;
        }
        let n = j - i;
        if group > 0 {
            // A delimiter between groups, and before the first
            // (prepend, both) and after the last (append, both).
            if !first_group || matches!(group, 2 | 4) {
                out.push(eol);
            }
            for l in &lines[i..j] {
                out.extend_from_slice(l);
                out.push(eol);
            }
            if matches!(group, 3 | 4) && j == lines.len() {
                out.push(eol);
            }
            first_group = false;
        } else if all_rep > 0 {
            if n > 1 {
                if (all_rep == 3 && !first_group) || all_rep == 2 {
                    out.push(eol);
                }
                for l in &lines[i..j] {
                    out.extend_from_slice(l);
                    out.push(eol);
                }
                first_group = false;
            }
        } else if (!dups || n > 1) && (!uniques || n == 1) {
            if count {
                out.extend_from_slice(format!("{n:>7} ").as_bytes());
            }
            out.extend_from_slice(lines[i]);
            out.push(eol);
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
    let usage = |msg: String| {
        err("seq", msg);
        super::usage_hint("seq");
        1
    };
    let (first, step, last) = match nums.as_slice() {
        [l] => (b"1".to_vec(), b"1".to_vec(), l.clone()),
        [f, l] => (f.clone(), b"1".to_vec(), l.clone()),
        [f, s, l] => (f.clone(), s.clone(), l.clone()),
        [] => return usage("missing operand".into()),
        _ => return usage(format!("extra operand {}", quote(&nums[3]))),
    };
    let parse = |s: &[u8]| -> Option<f64> {
        let t = std::str::from_utf8(s).ok()?.trim();
        let ok = !t.is_empty()
            && !t.eq_ignore_ascii_case("nan")
            && t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b));
        if !ok {
            return None;
        }
        t.parse::<f64>().ok()
    };
    for s in [&first, &step, &last] {
        if parse(s).is_none() {
            return usage(format!("invalid floating point argument: {}", quote(s)));
        }
    }
    let (f, st, l) = (
        parse(&first).unwrap_or(0.0),
        parse(&step).unwrap_or(1.0),
        parse(&last).unwrap_or(0.0),
    );
    if st == 0.0 {
        return usage(format!("invalid Zero increment value: {}", quote(&step)));
    }
    if let Some(fm) = &fmt {
        if width {
            err(
                "seq",
                "format string may not be specified when printing equal width strings",
            );
            super::usage_hint("seq");
            return 1;
        }
        // Exactly one floating-point directive.
        let mut count = 0;
        let mut i = 0;
        while i < fm.len() {
            if fm[i] == b'%' {
                if fm.get(i + 1) == Some(&b'%') {
                    i += 2;
                    continue;
                }
                let mut j = i + 1;
                while j < fm.len() && b"-+ #0'123456789.".contains(&fm[j]) {
                    j += 1;
                }
                match fm.get(j) {
                    Some(c) if b"aAeEfFgG".contains(c) => count += 1,
                    Some(c) => {
                        err(
                            "seq",
                            format!("format {} has unknown %{} directive", quote(fm), *c as char),
                        );
                        return 1;
                    }
                    None => {
                        err("seq", format!("format {} ends in %", quote(fm)));
                        return 1;
                    }
                }
                i = j + 1;
                continue;
            }
            i += 1;
        }
        if count == 0 {
            err("seq", format!("format {} has no % directive", quote(fm)));
            return 1;
        }
        if count > 1 {
            err(
                "seq",
                format!("format {} has too many % directives", quote(fm)),
            );
            return 1;
        }
    }
    let prec = decimals(&first).max(decimals(&step));
    let mut sh = fmt
        .as_ref()
        .map(|_| crate::Shell::new(b"seq".to_vec(), true));
    let render = |v: f64, sh: &mut Option<crate::Shell>| -> Vec<u8> {
        match (&fmt, sh.as_mut()) {
            (Some(fm), Some(sh)) => {
                let mut buf = Vec::new();
                crate::printf::format(sh, fm, &[format!("{v}").into_bytes()], &mut buf);
                buf
            }
            _ => format!("{v:.prec$}").into_bytes(),
        }
    };
    // -w: as wide as the widest of the ends.
    let w = if width {
        render(f, &mut sh).len().max(render(l, &mut sh).len())
    } else {
        0
    };
    let mut out = Vec::new();
    let mut k = 0u64;
    let mut any = false;
    loop {
        let v = f + st * k as f64;
        if (st > 0.0 && v > l + 1e-10 * st.abs()) || (st < 0.0 && v < l - 1e-10 * st.abs()) {
            break;
        }
        if any {
            out.extend_from_slice(&sep);
        }
        any = true;
        let mut t = render(v, &mut sh);
        if width && t.len() < w {
            let neg = t.first() == Some(&b'-');
            let body = if neg { t[1..].to_vec() } else { t.clone() };
            let mut n = if neg { b"-".to_vec() } else { Vec::new() };
            n.resize(w - body.len(), b'0');
            if neg {
                n[0] = b'-';
            }
            n.extend_from_slice(&body);
            t = n;
        }
        out.extend_from_slice(&t);
        if out.len() > 1 << 16 {
            if emit(&out) != 0 {
                return 1;
            }
            out.clear();
        }
        k += 1;
        if st.is_infinite() || (k > 0 && v.is_infinite()) {
            break;
        }
    }
    if any {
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
        assert_eq!(k.sword, Some(1));
        assert!(k.opts.numeric);
        assert_eq!(key_text(b"a 10 x", &k, None), b" 10");
        let k = parse_key(b"2").unwrap();
        assert_eq!(key_text(b"a:b:c", &k, Some(b':')), b"b:c");
        assert_eq!(num_prefix(b" -1.5x"), -1.5);
    }

    #[test]
    fn cut_ranges() {
        assert_eq!(
            ranges(b"1,3-4,6-", b'f'),
            Ok(vec![(1, 1), (3, 4), (6, usize::MAX)])
        );
        assert_eq!(ranges(b"-2", b'f'), Ok(vec![(1, 2)]));
        assert!(ranges(b"0", b'f').is_err());
    }
}
