//! Small applets scripts and Makefiles use: `cmp`, `comm`, `paste`,
//! `tac`, `mkfifo`, `nproc`, `printenv`, `tty`, `hostname`, `whoami`,
//! `logname`, `sync`.

use super::HasArg::{No, Yes};
use super::{LongOpt, err, fail, getenv, getopt, quote, read_input, usage_hint};
use crate::sys;

fn out(data: &[u8]) -> i32 {
    match sys::write_all(1, data) {
        Ok(()) => 0,
        Err(e) => {
            err("write error", sys::strerror(e));
            1
        }
    }
}

/// Handles `--help` (`0xfe`) and `--version` (`0xff`).
fn help_version(name: &str, opts: &[(u8, Option<Vec<u8>>)], usage: &str) -> Option<i32> {
    for (c, _) in opts {
        match c {
            0xfe => return Some(super::help(name, usage)),
            0xff => return Some(super::version(name)),
            _ => {}
        }
    }
    None
}

/// `extra operand 'x'` and the hint; returns 1.
fn extra(name: &str, op: &[u8]) -> i32 {
    err(name, format!("extra operand {}", quote(op)));
    usage_hint(name);
    1
}

/// Options with only `--help` and `--version`; `None` after an error.
fn no_options(name: &str, argv: &[Vec<u8>], usage: &str) -> Result<Vec<Vec<u8>>, i32> {
    const LONG: &[LongOpt] = &[("help", 0xfe, No), ("version", 0xff, No)];
    let Some((opts, ops)) = getopt(name, argv, "", LONG, false) else {
        return Err(1);
    };
    if let Some(r) = help_version(name, &opts, usage) {
        return Err(r);
    }
    Ok(ops)
}

// ---- cmp --------------------------------------------------------------------------

/// diffutils' usage error: `cmp: MSG` and `cmp: Try 'cmp --help'...`.
fn cmp_usage(msg: impl AsRef<str>) -> i32 {
    err("cmp", msg);
    err("cmp", "Try 'cmp --help' for more information.");
    2
}

/// A `-i`/`-n` count: digits and an optional size suffix (`K`, `kB`,
/// `MiB`...).
fn cmp_count(s: &[u8]) -> Option<u64> {
    let digits = s.iter().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let n: u64 = std::str::from_utf8(&s[..digits]).ok()?.parse().ok()?;
    let suffix = &s[digits..];
    if suffix.is_empty() {
        return Some(n);
    }
    let (unit, rest) = suffix.split_at(1);
    let exp = b"KMGTPEZY"
        .iter()
        .position(|&u| u == unit[0].to_ascii_uppercase())? as u32
        + 1;
    let base: u64 = match rest {
        b"" | b"iB" => 1024,
        b"B" => 1000,
        _ => return None,
    };
    if unit[0] == b'k' && rest.is_empty() {
        return n.checked_mul(1024);
    }
    n.checked_mul(base.checked_pow(exp)?)
}

/// A byte as `cmp -b` shows it: `cat -v` notation.
fn cmp_show(c: u8) -> String {
    let mut s = String::new();
    let mut c = c;
    if c >= 0x80 {
        s.push_str("M-");
        c -= 0x80;
    }
    match c {
        0x7f => s.push_str("^?"),
        c if c < 0x20 => {
            s.push('^');
            s.push((c + 0x40) as char);
        }
        c => s.push(c as char),
    }
    s
}

/// `cmp [-blsv] [-i SKIP1[:SKIP2]] [-n LIMIT] FILE1 [FILE2 [SKIP1
/// [SKIP2]]]`
pub fn cmp(argv: &[Vec<u8>]) -> i32 {
    let (mut bytes, mut list, mut silent) = (false, false, false);
    let mut skip = [0u64; 2];
    let mut limit: Option<u64> = None;
    let mut ops: Vec<Vec<u8>> = Vec::new();
    let mut i = 1;
    let mut only_ops = false;
    let set_skip = |v: &[u8], skip: &mut [u64; 2]| -> bool {
        let mut parts = v.splitn(2, |&c| c == b':');
        let a = parts.next().and_then(cmp_count);
        let b = match parts.next() {
            Some(b) => cmp_count(b),
            None => a,
        };
        match (a, b) {
            (Some(a), Some(b)) => {
                *skip = [a, b];
                true
            }
            _ => false,
        }
    };
    while i < argv.len() {
        let a = &argv[i];
        i += 1;
        if only_ops || a.len() < 2 || a[0] != b'-' {
            ops.push(a.clone());
            continue;
        }
        if a == b"--" {
            only_ops = true;
            continue;
        }
        if let Some(long) = a.strip_prefix(b"--") {
            let (name, val) = match long.iter().position(|&c| c == b'=') {
                Some(p) => (&long[..p], Some(long[p + 1..].to_vec())),
                None => (long, None),
            };
            const NAMES: [&[u8]; 9] = [
                b"print-bytes",
                b"verbose",
                b"quiet",
                b"silent",
                b"ignore-initial",
                b"bytes",
                b"help",
                b"version",
                b"print-chars",
            ];
            let hits: Vec<&[u8]> = NAMES
                .iter()
                .copied()
                .filter(|n| n.starts_with(name))
                .collect();
            let full = match hits.iter().find(|n| **n == name) {
                Some(n) => *n,
                None if hits.len() == 1 => hits[0],
                _ => {
                    return cmp_usage(format!(
                        "unrecognized option '{}'",
                        String::from_utf8_lossy(a)
                    ));
                }
            };
            let needs = matches!(full, b"ignore-initial" | b"bytes");
            let val = if needs {
                match val.or_else(|| {
                    let v = argv.get(i).cloned();
                    i += 1;
                    v
                }) {
                    Some(v) => Some(v),
                    None => {
                        return cmp_usage(format!(
                            "option '--{}' requires an argument",
                            String::from_utf8_lossy(full)
                        ));
                    }
                }
            } else {
                val
            };
            match full {
                b"print-bytes" | b"print-chars" => bytes = true,
                b"verbose" => list = true,
                b"quiet" | b"silent" => silent = true,
                b"ignore-initial" => {
                    let v = val.unwrap_or_default();
                    if !set_skip(&v, &mut skip) {
                        return cmp_usage(format!("invalid --ignore-initial value {}", quote(&v)));
                    }
                }
                b"bytes" => {
                    let v = val.unwrap_or_default();
                    match cmp_count(&v) {
                        Some(n) => limit = Some(limit.map_or(n, |l| l.min(n))),
                        None => return cmp_usage(format!("invalid --bytes value {}", quote(&v))),
                    }
                }
                b"help" => return super::help("cmp", "[OPTION]... FILE1 [FILE2 [SKIP1 [SKIP2]]]"),
                _ => return super::version("cmp"),
            }
            continue;
        }
        let mut k = 1;
        while k < a.len() {
            let c = a[k];
            k += 1;
            match c {
                b'b' | b'c' => bytes = true,
                b'l' => list = true,
                b's' => silent = true,
                b'i' | b'n' => {
                    let v = if k < a.len() {
                        let v = a[k..].to_vec();
                        k = a.len();
                        v
                    } else {
                        match argv.get(i) {
                            Some(v) => {
                                i += 1;
                                v.clone()
                            }
                            None => {
                                return cmp_usage(format!(
                                    "option requires an argument -- '{}'",
                                    c as char
                                ));
                            }
                        }
                    };
                    if c == b'i' {
                        if !set_skip(&v, &mut skip) {
                            return cmp_usage(format!(
                                "invalid --ignore-initial value {}",
                                quote(&v)
                            ));
                        }
                    } else {
                        match cmp_count(&v) {
                            Some(n) => limit = Some(limit.map_or(n, |l| l.min(n))),
                            None => {
                                return cmp_usage(format!("invalid --bytes value {}", quote(&v)));
                            }
                        }
                    }
                }
                b'v' => return super::version("cmp"),
                _ => return cmp_usage(format!("invalid option -- '{}'", c as char)),
            }
        }
    }
    if ops.is_empty() {
        return cmp_usage("missing operand after 'cmp'");
    }
    if ops.len() > 4 {
        return cmp_usage(format!("extra operand {}", quote(&ops[4])));
    }
    for (k, s) in ops.iter().skip(2).enumerate() {
        match cmp_count(s) {
            Some(n) => skip[k] = n,
            None => {
                return cmp_usage(format!("invalid --ignore-initial value {}", quote(s)));
            }
        }
    }
    let names = [
        ops[0].clone(),
        ops.get(1).cloned().unwrap_or_else(|| b"-".to_vec()),
    ];
    if names[0] == names[1] && skip[0] == skip[1] {
        return 0;
    }
    let mut data: Vec<Vec<u8>> = Vec::new();
    for n in &names {
        let d = if n == b"-" {
            let mut v = Vec::new();
            match sys::read_to_end(0, &mut v) {
                Ok(()) => Some(v),
                Err(e) => {
                    fail("cmp", n, e);
                    None
                }
            }
        } else {
            match sys::open(n, sys::OpenMode::Read) {
                Ok(fd) => {
                    let mut v = Vec::new();
                    let r = sys::read_to_end(fd, &mut v);
                    sys::close(fd);
                    match r {
                        Ok(()) => Some(v),
                        Err(e) => {
                            fail("cmp", n, e);
                            None
                        }
                    }
                }
                Err(e) => {
                    fail("cmp", n, e);
                    None
                }
            }
        };
        match d {
            Some(d) => data.push(d),
            None => return 2,
        }
    }
    let view = |k: usize| -> &[u8] {
        let d = &data[k];
        let s = &d[(skip[k] as usize).min(d.len())..];
        match limit {
            Some(l) => &s[..(l as usize).min(s.len())],
            None => s,
        }
    };
    let (a, b) = (view(0), view(1));
    let common = a.len().min(b.len());
    let width = {
        let regular = names.iter().all(|n| n != b"-");
        let max = if regular {
            common as u64
        } else {
            limit.unwrap_or(i64::MAX as u64)
        };
        max.to_string().len()
    };
    let mut status = 0;
    let mut text = Vec::new();
    let mut line = 1u64;
    for k in 0..common {
        if a[k] != b[k] {
            status = 1;
            if silent {
                break;
            }
            if !list {
                let msg = if bytes {
                    format!(
                        "{} {} differ: byte {}, line {line} is {:3o} {} {:3o} {}\n",
                        String::from_utf8_lossy(&names[0]),
                        String::from_utf8_lossy(&names[1]),
                        k + 1,
                        a[k],
                        cmp_show(a[k]),
                        b[k],
                        cmp_show(b[k])
                    )
                } else {
                    format!(
                        "{} {} differ: char {}, line {line}\n",
                        String::from_utf8_lossy(&names[0]),
                        String::from_utf8_lossy(&names[1]),
                        k + 1
                    )
                };
                text.extend_from_slice(msg.as_bytes());
                break;
            }
            let row = if bytes {
                format!(
                    "{:>width$} {:3o} {:<4} {:3o} {}\n",
                    k + 1,
                    a[k],
                    cmp_show(a[k]),
                    b[k],
                    cmp_show(b[k])
                )
            } else {
                format!("{:>width$} {:3o} {:3o}\n", k + 1, a[k], b[k])
            };
            text.extend_from_slice(row.as_bytes());
        }
        if a[k] == b'\n' {
            line += 1;
        }
    }
    if out(&text) != 0 {
        return 2;
    }
    if a.len() != b.len() && (status == 0 || list) {
        status = 1;
        if !silent {
            let short = if a.len() < b.len() { 0 } else { 1 };
            let name = quote(&names[short]);
            if common == 0 {
                err("cmp", format!("EOF on {name} which is empty"));
            } else if list {
                err("cmp", format!("EOF on {name} after byte {common}"));
            } else {
                let v = view(short);
                let nl = v[..common].iter().filter(|&&c| c == b'\n').count();
                let whole = v[common - 1] == b'\n';
                let lines = 1 + nl - usize::from(whole);
                let at = if whole { "" } else { "in " };
                err(
                    "cmp",
                    format!("EOF on {name} after byte {common}, {at}line {lines}"),
                );
            }
        }
    }
    status
}

// ---- comm -------------------------------------------------------------------------

/// `comm [-123] [--check-order|--nocheck-order] [--output-delimiter=S]
/// [-z] [--total] FILE1 FILE2`
pub fn comm(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("check-order", 0x80, No),
        ("nocheck-order", 0x81, No),
        ("output-delimiter", 0x82, Yes),
        ("total", 0x83, No),
        ("zero-terminated", b'z', No),
        ("help", 0xfe, No),
        ("version", 0xff, No),
    ];
    let Some((opts, ops)) = getopt("comm", argv, "123z", LONG, false) else {
        return 1;
    };
    if let Some(r) = help_version("comm", &opts, "[OPTION]... FILE1 FILE2") {
        return r;
    }
    let mut show = [true; 3];
    let mut check: Option<bool> = None;
    let mut delim: Option<Vec<u8>> = None;
    let mut total = false;
    let mut eol = b'\n';
    for (c, v) in &opts {
        match c {
            b'1' => show[0] = false,
            b'2' => show[1] = false,
            b'3' => show[2] = false,
            b'z' => eol = 0,
            0x80 => check = Some(true),
            0x81 => check = Some(false),
            0x82 => {
                let v = v.clone().unwrap_or_default();
                if delim.as_ref().is_some_and(|d| *d != v) {
                    err("comm", "multiple output delimiters specified");
                    return 1;
                }
                delim = Some(v);
            }
            0x83 => total = true,
            _ => {}
        }
    }
    match ops.len() {
        0 => {
            err("comm", "missing operand");
            usage_hint("comm");
            return 1;
        }
        1 => {
            err("comm", format!("missing operand after {}", quote(&ops[0])));
            usage_hint("comm");
            return 1;
        }
        2 => {}
        _ => return extra("comm", &ops[2]),
    }
    let mut files = Vec::new();
    for p in &ops {
        let Some(d) = read_input("comm", p) else {
            return 1;
        };
        files.push(d);
    }
    let lines = |d: &[u8]| -> Vec<Vec<u8>> {
        let mut v: Vec<Vec<u8>> = d.split(|&c| c == eol).map(<[u8]>::to_vec).collect();
        if v.last().is_some_and(Vec::is_empty) {
            v.pop();
        }
        v
    };
    let (a, b) = (lines(&files[0]), lines(&files[1]));
    let delim = delim.unwrap_or_else(|| b"\t".to_vec());
    let delim: &[u8] = if delim.is_empty() { b"\0" } else { &delim };
    let mut buf = Vec::new();
    let mut counts = [0u64; 3];
    let emit = |col: usize, line: &[u8], buf: &mut Vec<u8>| {
        if !show[col] {
            return;
        }
        for _ in show[..col].iter().filter(|&&s| s) {
            buf.extend_from_slice(delim);
        }
        buf.extend_from_slice(line);
        buf.push(eol);
    };
    let (mut i, mut j) = (0, 0);
    let mut warned = [false; 2];
    let mut disorder = false;
    let mut status = 0;
    // As GNU: the order is checked on the lines that are not paired, by
    // default only when some are.
    let mut check_order =
        |k: usize, prev: Option<&Vec<u8>>, cur: &Vec<u8>, buf: &mut Vec<u8>| -> bool {
            if check == Some(false) {
                return true;
            }
            if let Some(p) = prev
                && p > cur
                && !warned[k]
            {
                warned[k] = true;
                disorder = true;
                let _ = sys::write_all(1, buf);
                buf.clear();
                err("comm", format!("file {} is not in sorted order", k + 1));
                if check == Some(true) {
                    return false;
                }
            }
            true
        };
    while i < a.len() || j < b.len() {
        let ord = match (a.get(i), b.get(j)) {
            (Some(x), Some(y)) => x.cmp(y),
            (Some(_), None) => std::cmp::Ordering::Less,
            _ => std::cmp::Ordering::Greater,
        };
        match ord {
            std::cmp::Ordering::Less => {
                if !check_order(0, i.checked_sub(1).map(|p| &a[p]), &a[i], &mut buf) {
                    status = 1;
                    break;
                }
                emit(0, &a[i], &mut buf);
                counts[0] += 1;
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                if !check_order(1, j.checked_sub(1).map(|p| &b[p]), &b[j], &mut buf) {
                    status = 1;
                    break;
                }
                emit(1, &b[j], &mut buf);
                counts[1] += 1;
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                emit(2, &a[i], &mut buf);
                counts[2] += 1;
                i += 1;
                j += 1;
            }
        }
    }
    if total && status == 0 {
        let d = String::from_utf8_lossy(delim);
        buf.extend_from_slice(
            format!("{}{d}{}{d}{}{d}total", counts[0], counts[1], counts[2]).as_bytes(),
        );
        buf.push(eol);
    }
    if out(&buf) != 0 {
        return 1;
    }
    if disorder && status == 0 {
        err("comm", "input is not in sorted order");
        status = 1;
    }
    status
}

// ---- paste ------------------------------------------------------------------------

/// The delimiters of `paste -d`: `\n`, `\t`, `\\`, `\0` (none).
fn paste_delims(s: &[u8]) -> Result<Vec<Vec<u8>>, ()> {
    let mut v = Vec::new();
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'\\' {
            i += 1;
            match s.get(i) {
                None => return Err(()),
                Some(b'n') => v.push(b"\n".to_vec()),
                Some(b't') => v.push(b"\t".to_vec()),
                Some(b'0') => v.push(Vec::new()),
                Some(b'b') => v.push(b"\x08".to_vec()),
                Some(b'f') => v.push(b"\x0c".to_vec()),
                Some(b'r') => v.push(b"\r".to_vec()),
                Some(b'v') => v.push(b"\x0b".to_vec()),
                Some(&c) => v.push(vec![c]),
            }
        } else {
            v.push(vec![s[i]]);
        }
        i += 1;
    }
    Ok(v)
}

/// `paste [-s] [-d LIST] [-z] [FILE]...`
pub fn paste(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("serial", b's', No),
        ("delimiters", b'd', Yes),
        ("zero-terminated", b'z', No),
        ("help", 0xfe, No),
        ("version", 0xff, No),
    ];
    let Some((opts, mut ops)) = getopt("paste", argv, "sd:z", LONG, false) else {
        return 1;
    };
    if let Some(r) = help_version("paste", &opts, "[OPTION]... [FILE]...") {
        return r;
    }
    let serial = opts.iter().any(|o| o.0 == b's');
    let eol = if opts.iter().any(|o| o.0 == b'z') {
        0
    } else {
        b'\n'
    };
    let spec = opts
        .iter()
        .rev()
        .find(|o| o.0 == b'd')
        .and_then(|o| o.1.clone())
        .unwrap_or_else(|| b"\t".to_vec());
    let Ok(mut delims) = paste_delims(&spec) else {
        err(
            "paste",
            format!(
                "delimiter list ends with an unescaped backslash: {}",
                quote(&spec)
            ),
        );
        return 1;
    };
    if delims.is_empty() {
        delims.push(Vec::new());
    }
    if ops.is_empty() {
        ops.push(b"-".to_vec());
    }
    // Standard input is read once; its lines go round the `-` operands.
    let mut stdin: Option<std::collections::VecDeque<Vec<u8>>> = None;
    let split = |d: &[u8]| -> std::collections::VecDeque<Vec<u8>> {
        let mut v: std::collections::VecDeque<Vec<u8>> =
            d.split(|&c| c == eol).map(<[u8]>::to_vec).collect();
        if v.back().is_some_and(Vec::is_empty) {
            v.pop_back();
        }
        v
    };
    let mut status = 0;
    let mut inputs: Vec<Option<std::collections::VecDeque<Vec<u8>>>> = Vec::new();
    for p in &ops {
        if p == b"-" {
            if stdin.is_none() {
                let mut d = Vec::new();
                let _ = sys::read_to_end(0, &mut d);
                stdin = Some(split(&d));
            }
            inputs.push(None);
        } else {
            match read_input("paste", p) {
                Some(d) => inputs.push(Some(split(&d))),
                None => return 1,
            }
        }
    }
    let mut buf = Vec::new();
    let mut take =
        |k: usize, stdin: &mut Option<std::collections::VecDeque<Vec<u8>>>| -> Option<Vec<u8>> {
            match &mut inputs[k] {
                Some(q) => q.pop_front(),
                None => stdin.as_mut().and_then(|q| q.pop_front()),
            }
        };
    if serial {
        for k in 0..ops.len() {
            let mut first = true;
            let mut n = 0;
            while let Some(l) = take(k, &mut stdin) {
                if !first {
                    buf.extend_from_slice(&delims[(n - 1) % delims.len()]);
                }
                buf.extend_from_slice(&l);
                first = false;
                n += 1;
            }
            buf.push(eol);
        }
    } else {
        loop {
            let mut row = Vec::new();
            let mut any = false;
            for k in 0..ops.len() {
                let l = take(k, &mut stdin);
                any |= l.is_some();
                row.extend_from_slice(&l.unwrap_or_default());
                if k + 1 < ops.len() {
                    row.extend_from_slice(&delims[k % delims.len()]);
                }
            }
            if !any {
                break;
            }
            buf.extend_from_slice(&row);
            buf.push(eol);
        }
    }
    if out(&buf) != 0 {
        status = 1;
    }
    status
}

// ---- tac --------------------------------------------------------------------------

/// `tac [-b] [-s SEP] [FILE]...`
pub fn tac(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("before", b'b', No),
        ("separator", b's', Yes),
        ("help", 0xfe, No),
        ("version", 0xff, No),
    ];
    let Some((opts, mut ops)) = getopt("tac", argv, "bs:", LONG, false) else {
        return 1;
    };
    if let Some(r) = help_version("tac", &opts, "[OPTION]... [FILE]...") {
        return r;
    }
    let before = opts.iter().any(|o| o.0 == b'b');
    let sep = opts
        .iter()
        .rev()
        .find(|o| o.0 == b's')
        .and_then(|o| o.1.clone())
        .unwrap_or_else(|| b"\n".to_vec());
    if sep.is_empty() {
        err("tac", "separator cannot be empty");
        return 1;
    }
    if ops.is_empty() {
        ops.push(b"-".to_vec());
    }
    let mut status = 0;
    let mut buf = Vec::new();
    for p in &ops {
        let Some(d) = read_input("tac", p) else {
            status = 1;
            continue;
        };
        // The records, each with its separator (after, or before with -b).
        let mut cuts = vec![0];
        let mut i = 0;
        while let Some(k) = d[i..].windows(sep.len()).position(|w| w == sep.as_slice()) {
            let at = i + k;
            cuts.push(if before { at } else { at + sep.len() });
            i = at + sep.len();
            if i > d.len() {
                break;
            }
        }
        cuts.push(d.len());
        cuts.dedup();
        for w in cuts.windows(2).rev() {
            buf.extend_from_slice(&d[w[0]..w[1]]);
        }
    }
    if out(&buf) != 0 {
        status = 1;
    }
    status
}

// ---- mkfifo -----------------------------------------------------------------------

/// `mkfifo [-m MODE] NAME...`
pub fn mkfifo(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("mode", b'm', Yes),
        ("context", b'Z', super::HasArg::Optional),
        ("help", 0xfe, No),
        ("version", 0xff, No),
    ];
    let Some((opts, ops)) = getopt("mkfifo", argv, "m:Z", LONG, false) else {
        return 1;
    };
    if let Some(r) = help_version("mkfifo", &opts, "[OPTION]... NAME...") {
        return r;
    }
    let mut mode = None;
    if let Some(spec) = opts
        .iter()
        .rev()
        .find(|o| o.0 == b'm')
        .and_then(|o| o.1.clone())
    {
        match super::fs::apply_mode(&spec, 0o666, false) {
            Some(m) => mode = Some(m),
            None => {
                err("mkfifo", "invalid mode");
                return 1;
            }
        }
    }
    if ops.is_empty() {
        err("mkfifo", "missing operand");
        usage_hint("mkfifo");
        return 1;
    }
    let mut status = 0;
    for p in &ops {
        match oscall::fs::unix::mkfifo(&p[..], mode.unwrap_or(0o666)) {
            Ok(()) => {
                if let Some(m) = mode {
                    let _ =
                        oscall::fs::set_permissions(&p[..], oscall::fs::Permissions::from_mode(m));
                }
            }
            Err(e) => {
                err(
                    "mkfifo",
                    format!("cannot create fifo {}: {}", quote(p), sys::strerror(e)),
                );
                status = 1;
            }
        }
    }
    status
}

// ---- nproc, printenv, tty, hostname, whoami, logname, sync ------------------------

/// The CPUs of the machine (`nproc --all`).
fn cpus_all() -> usize {
    if let Ok(s) = std::fs::read_to_string("/sys/devices/system/cpu/present") {
        let n: usize = s
            .trim()
            .split(',')
            .filter_map(|r| {
                let mut p = r.split('-');
                let a: usize = p.next()?.parse().ok()?;
                let b: usize = p.next().map_or(Some(a), |b| b.parse().ok())?;
                Some(b - a + 1)
            })
            .sum();
        if n > 0 {
            return n;
        }
    }
    oscall::thread::available_parallelism().unwrap_or(1)
}

/// `nproc [--all] [--ignore=N]`
pub fn nproc(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("all", 0x80, No),
        ("ignore", 0x81, Yes),
        ("help", 0xfe, No),
        ("version", 0xff, No),
    ];
    let Some((opts, ops)) = getopt("nproc", argv, "", LONG, false) else {
        return 1;
    };
    if let Some(r) = help_version("nproc", &opts, "[OPTION]...") {
        return r;
    }
    if let Some(op) = ops.first() {
        return extra("nproc", op);
    }
    let mut all = false;
    let mut ignore = 0usize;
    for (c, v) in &opts {
        match c {
            0x80 => all = true,
            0x81 => {
                let v = v.clone().unwrap_or_default();
                match super::number::<usize>(&v) {
                    Some(n) => ignore = n,
                    None => {
                        err("nproc", format!("invalid number: {}", quote(&v)));
                        return 1;
                    }
                }
            }
            _ => {}
        }
    }
    let mut n = if all {
        cpus_all()
    } else {
        let env_n = |name: &[u8]| -> Option<usize> {
            let v = getenv(name)?;
            let first = v.split(|&c| c == b',').next()?;
            super::number::<usize>(first.trim_ascii()).filter(|&n| n > 0)
        };
        let mut n = env_n(b"OMP_NUM_THREADS")
            .unwrap_or_else(|| oscall::thread::available_parallelism().unwrap_or(1));
        if let Some(limit) = env_n(b"OMP_THREAD_LIMIT") {
            n = n.min(limit);
        }
        n
    };
    n = n.saturating_sub(ignore).max(1);
    out(format!("{n}\n").as_bytes())
}

/// `printenv [-0] [NAME]...`
pub fn printenv(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("null", b'0', No),
        ("help", 0xfe, No),
        ("version", 0xff, No),
    ];
    let Some((opts, ops)) = getopt("printenv", argv, "0", LONG, false) else {
        return 2;
    };
    if let Some(r) = help_version("printenv", &opts, "[OPTION]... [VARIABLE]...") {
        return r;
    }
    let eol = if opts.iter().any(|o| o.0 == b'0') {
        0
    } else {
        b'\n'
    };
    let mut buf = Vec::new();
    if ops.is_empty() {
        for e in super::environ() {
            buf.extend_from_slice(&e);
            buf.push(eol);
        }
        return out(&buf);
    }
    let mut missing = 0;
    for name in &ops {
        match getenv(name).filter(|_| !name.contains(&b'=')) {
            Some(v) => {
                buf.extend_from_slice(&v);
                buf.push(eol);
            }
            None => missing += 1,
        }
    }
    if out(&buf) != 0 {
        return 2;
    }
    i32::from(missing > 0)
}

/// `tty [-s]`
pub fn tty(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("silent", b's', No),
        ("quiet", b's', No),
        ("help", 0xfe, No),
        ("version", 0xff, No),
    ];
    let Some((opts, ops)) = getopt("tty", argv, "s", LONG, false) else {
        return 2;
    };
    if let Some(r) = help_version("tty", &opts, "[OPTION]...") {
        return r;
    }
    if let Some(op) = ops.first() {
        err("tty", format!("extra operand {}", quote(op)));
        usage_hint("tty");
        return 2;
    }
    let silent = opts.iter().any(|o| o.0 == b's');
    if !sys::isatty(0) {
        if !silent {
            out(b"not a tty\n");
        }
        return 1;
    }
    if silent {
        return 0;
    }
    match oscall::fs::read_link_vec("/proc/self/fd/0") {
        Ok(mut p) => {
            p.push(b'\n');
            if out(&p) != 0 { 2 } else { 0 }
        }
        Err(e) => {
            err("tty", sys::strerror(e));
            1
        }
    }
}

/// `hostname`: the name of the machine (it is not set here).
pub fn hostname(argv: &[Vec<u8>]) -> i32 {
    let ops = match no_options("hostname", argv, "[NAME]") {
        Ok(o) => o,
        Err(r) => return r,
    };
    if !ops.is_empty() {
        err("hostname", "you must be root to change the host name");
        return 1;
    }
    match std::fs::read("/proc/sys/kernel/hostname") {
        Ok(mut h) => {
            while h.last() == Some(&b'\n') {
                h.pop();
            }
            h.push(b'\n');
            out(&h)
        }
        Err(_) => {
            err("hostname", "cannot determine the host name");
            1
        }
    }
}

/// `whoami`: the name of the effective user.
pub fn whoami(argv: &[Vec<u8>]) -> i32 {
    let ops = match no_options("whoami", argv, "[OPTION]...") {
        Ok(o) => o,
        Err(r) => return r,
    };
    if let Some(op) = ops.first() {
        return extra("whoami", op);
    }
    let uid = oscall::process::linux::effective_user_id();
    match super::sysinfo_id_name("/etc/passwd", uid) {
        Some(mut n) => {
            n.push(b'\n');
            out(&n)
        }
        None => {
            err("whoami", format!("cannot find name for user ID {uid}"));
            1
        }
    }
}

/// `logname`: the user who logged in (the audit login uid).
pub fn logname(argv: &[Vec<u8>]) -> i32 {
    let ops = match no_options("logname", argv, "[OPTION]") {
        Ok(o) => o,
        Err(r) => return r,
    };
    if let Some(op) = ops.first() {
        return extra("logname", op);
    }
    let name = std::fs::read_to_string("/proc/self/loginuid")
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|&u| u != u32::MAX)
        .and_then(|u| super::sysinfo_id_name("/etc/passwd", u));
    match name {
        Some(mut n) => {
            n.push(b'\n');
            out(&n)
        }
        None => {
            err("logname", "no login name");
            1
        }
    }
}

/// `sync [FILE]...`: writes what the system holds to the disks.
pub fn sync(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("data", b'd', No),
        ("file-system", b'f', No),
        ("help", 0xfe, No),
        ("version", 0xff, No),
    ];
    let Some((opts, ops)) = getopt("sync", argv, "df", LONG, false) else {
        return 1;
    };
    if let Some(r) = help_version("sync", &opts, "[OPTION] [FILE]...") {
        return r;
    }
    if ops.is_empty() {
        // SAFETY: sync takes no arguments.
        let _ = unsafe { oscall::raw::linux::syscall!(SYNC) };
        return 0;
    }
    let mut status = 0;
    for p in &ops {
        match sys::open(p, sys::OpenMode::Read) {
            Ok(fd) => {
                // SAFETY: fsync on a descriptor we own.
                let _ = unsafe { oscall::raw::linux::syscall!(FSYNC, fd as usize) };
                sys::close(fd);
            }
            Err(e) => {
                err(
                    "sync",
                    format!("error opening {}: {}", quote(p), sys::strerror(e)),
                );
                status = 1;
            }
        }
    }
    status
}
