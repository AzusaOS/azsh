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

pub fn cat(argv: &[Vec<u8>]) -> i32 {
    let Some((_, ops)) = parse_flags("cat", argv, b"u") else {
        return 1;
    };
    let mut status = 0;
    for p in operands_or_stdin(ops) {
        let mut write_err = false;
        let ok = each_chunk("cat", &p, |c| {
            write_err = sys::write_all(1, c).is_err();
            !write_err
        });
        if !ok || write_err {
            status = 1;
        }
    }
    status
}

pub fn head(argv: &[Vec<u8>]) -> i32 {
    let mut lines: usize = 10;
    let mut files = Vec::new();
    let mut i = 1;
    while i < argv.len() {
        let a = &argv[i];
        let num = if a == b"-n" {
            i += 1;
            argv.get(i).cloned()
        } else if let Some(n) = a.strip_prefix(b"-n") {
            Some(n.to_vec())
        } else if a.len() > 1 && a[0] == b'-' && a[1..].iter().all(u8::is_ascii_digit) {
            Some(a[1..].to_vec())
        } else {
            files.push(a.clone());
            None
        };
        if let Some(n) = num {
            match std::str::from_utf8(&n).ok().and_then(|s| s.parse().ok()) {
                Some(v) => lines = v,
                None => {
                    err(
                        "head",
                        format!("invalid number of lines: '{}'", String::from_utf8_lossy(&n)),
                    );
                    return 1;
                }
            }
        }
        i += 1;
    }
    let files = operands_or_stdin(files);
    let multi = files.len() > 1;
    let mut status = 0;
    for (k, p) in files.iter().enumerate() {
        if multi {
            let hdr = format!(
                "{}==> {} <==\n",
                if k > 0 { "\n" } else { "" },
                String::from_utf8_lossy(p)
            );
            let _ = sys::write_all(1, hdr.as_bytes());
        }
        let mut left = lines;
        if left == 0 {
            continue;
        }
        let ok = each_chunk("head", p, |c| {
            let mut end = c.len();
            for (j, &b) in c.iter().enumerate() {
                if b == b'\n' {
                    left -= 1;
                    if left == 0 {
                        end = j + 1;
                        break;
                    }
                }
            }
            let _ = sys::write_all(1, &c[..end]);
            left > 0
        });
        if !ok {
            status = 1;
        }
    }
    status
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
