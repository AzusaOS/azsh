//! Applets about disk space: du, df, as GNU coreutils.

use super::HasArg::{No, Optional, Yes};
use super::{LongOpt, err, getopt, join, qf, quote, usage_hint};
use crate::sys;
use oscall::fs;
use oscall::fs::unix::MetadataExt as _;

/// A size as `-h` (`unit` 1024) or `--si` (1000) shows it: rounded up,
/// one decimal under 10.
fn human(n: u64, unit: u64) -> String {
    if n < unit {
        return n.to_string();
    }
    let units: &[char] = if unit == 1000 {
        &['k', 'M', 'G', 'T', 'P', 'E']
    } else {
        &['K', 'M', 'G', 'T', 'P', 'E']
    };
    let unit_f = unit as f64;
    let mut v = n as f64;
    let mut u = 0;
    loop {
        v /= unit_f;
        if v < unit_f || u == units.len() - 1 {
            break;
        }
        u += 1;
    }
    let tenths = (v * 10.0).ceil() / 10.0;
    if tenths < 10.0 {
        format!("{tenths:.1}{}", units[u])
    } else {
        let whole = v.ceil();
        if whole >= unit_f && u < units.len() - 1 {
            format!("1.0{}", units[u + 1])
        } else {
            format!("{whole:.0}{}", units[u])
        }
    }
}

/// How sizes are shown: in blocks of `block` bytes (`suffix` after
/// them), or human-readable.
struct Units {
    block: u64,
    suffix: Option<String>,
    human: Option<u64>,
}

impl Units {
    fn show(&self, bytes: u64) -> String {
        if let Some(u) = self.human {
            return human(bytes, u);
        }
        let v = bytes.div_ceil(self.block.max(1));
        match &self.suffix {
            Some(s) => format!("{v}{s}"),
            None => v.to_string(),
        }
    }
}

/// A `-B`/`--block-size` value: bytes, and the suffix shown after sizes.
fn block_size(v: &[u8]) -> Option<(u64, Option<String>)> {
    let digits = v.iter().take_while(|b| b.is_ascii_digit()).count();
    let n: u64 = if digits == 0 {
        1
    } else {
        std::str::from_utf8(&v[..digits]).ok()?.parse().ok()?
    };
    let suffix = &v[digits..];
    let mult = if suffix.is_empty() {
        1
    } else {
        let mut t = b"1".to_vec();
        t.extend_from_slice(suffix);
        super::textproc::parse_count(&t)?.2
    };
    (n > 0).then(|| {
        (
            n * mult,
            (digits == 0).then(|| String::from_utf8_lossy(suffix).into_owned()),
        )
    })
}

// ---- du ---------------------------------------------------------------------------

struct Du {
    all: bool,
    max_depth: Option<usize>,
    apparent: bool,
    count_links: bool,
    deref: bool,
    deref_args: bool,
    one_fs: bool,
    separate: bool,
    eol: u8,
    units: Units,
    exclude: Vec<Vec<u8>>,
    seen: std::collections::HashSet<(u64, u64)>,
    status: i32,
    out: Vec<u8>,
}

impl Du {
    fn print(&mut self, bytes: u64, path: &[u8]) {
        self.out
            .extend_from_slice(self.units.show(bytes).as_bytes());
        self.out.push(b'\t');
        self.out.extend_from_slice(path);
        self.out.push(self.eol);
        if self.out.len() > 1 << 16 {
            self.flush();
        }
    }

    fn flush(&mut self) {
        if !super::write_output("du", &self.out) {
            self.status = 1;
        }
        self.out.clear();
    }

    fn complain(&mut self, msg: String) {
        self.flush();
        err("du", msg);
        self.status = 1;
    }

    /// The size of `path` and what is under it; prints as asked.
    fn walk(&mut self, path: &[u8], depth: usize, top: bool, dev: Option<u64>) -> u64 {
        let m = if self.deref || (top && self.deref_args) {
            fs::metadata(path)
        } else {
            fs::symlink_metadata(path)
        };
        let m = match m {
            Ok(m) => m,
            Err(e) => {
                self.complain(format!("cannot access {}: {}", qf(path), sys::strerror(e)));
                return 0;
            }
        };
        if !top
            && self.exclude.iter().any(|p| {
                crate::glob::matches(p, super::base(path)) || crate::glob::matches(p, path)
            })
        {
            return 0;
        }
        if self.one_fs && dev.is_some_and(|d| d != m.device()) {
            return 0;
        }
        let id = (m.device(), m.inode());
        if !self.count_links && (m.is_dir() || m.links() > 1) && !self.seen.insert(id) {
            return 0;
        }
        // GNU counts a directory itself as nothing in apparent sizes.
        let own = if self.apparent {
            if m.is_dir() { 0 } else { m.len() }
        } else {
            m.blocks() * 512
        };
        let shown = self.max_depth.is_none_or(|d| depth <= d);
        if !m.is_dir() {
            if top || (self.all && shown) {
                self.print(own, path);
            }
            return own;
        }
        let mut names = Vec::new();
        match fs::Dir::open(path) {
            Ok(mut d) => {
                while let Ok(Some(e)) = d.next() {
                    if e.name() != b"." && e.name() != b".." {
                        names.push(e.name().to_vec());
                    }
                }
            }
            Err(e) => {
                self.complain(format!(
                    "cannot read directory {}: {}",
                    qf(path),
                    sys::strerror(e)
                ));
            }
        }
        let mut total = own;
        let mut sub_dirs = 0;
        for n in names {
            let p = join(path, &n);
            let child = self.walk(&p, depth + 1, false, Some(m.device()));
            if self.separate && fs::symlink_metadata(&p[..]).is_ok_and(|c| c.is_dir()) {
                sub_dirs += child;
            }
            total += child;
        }
        if shown {
            let size = if self.separate {
                total - sub_dirs
            } else {
                total
            };
            self.print(size, path);
        }
        total
    }
}

/// `du [-abchklmsxLP0] [-d N] [-B SIZE] [--apparent-size] [--exclude=PAT] [FILE]...`
pub fn du(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("all", b'a', No),
        ("apparent-size", 0x80, No),
        ("block-size", b'B', Yes),
        ("bytes", b'b', No),
        ("total", b'c', No),
        ("dereference-args", b'D', No),
        ("max-depth", b'd', Yes),
        ("human-readable", b'h', No),
        ("si", 0x81, No),
        ("count-links", b'l', No),
        ("dereference", b'L', No),
        ("no-dereference", b'P', No),
        ("null", b'0', No),
        ("separate-dirs", b'S', No),
        ("summarize", b's', No),
        ("one-file-system", b'x', No),
        ("exclude", 0x82, Yes),
        ("exclude-from", b'X', Yes),
        ("help", 0x83, No),
        ("version", 0x84, No),
    ];
    let Some((opts, ops)) = getopt("du", argv, "0abB:cd:DhHklLmPsSxX:", LONG, false) else {
        return 1;
    };
    let mut d = Du {
        all: false,
        max_depth: None,
        apparent: false,
        count_links: false,
        deref: false,
        deref_args: false,
        one_fs: false,
        separate: false,
        eol: b'\n',
        units: Units {
            block: 1024,
            suffix: None,
            human: None,
        },
        exclude: Vec::new(),
        seen: std::collections::HashSet::new(),
        status: 0,
        out: Vec::new(),
    };
    let (mut total, mut summarize) = (false, false);
    for (c, v) in &opts {
        let v = v.clone().unwrap_or_default();
        match c {
            b'a' => d.all = true,
            0x80 => d.apparent = true,
            b'B' => match block_size(&v) {
                Some((n, s)) => {
                    d.units = Units {
                        block: n,
                        suffix: s,
                        human: None,
                    }
                }
                None => {
                    err("du", format!("invalid -B argument {}", quote(&v)));
                    return 1;
                }
            },
            b'b' => {
                d.apparent = true;
                d.units = Units {
                    block: 1,
                    suffix: None,
                    human: None,
                };
            }
            b'c' => total = true,
            b'D' | b'H' => d.deref_args = true,
            b'd' => match super::number::<usize>(&v) {
                Some(n) => d.max_depth = Some(n),
                None => {
                    err("du", format!("invalid maximum depth {}", quote(&v)));
                    return 1;
                }
            },
            b'h' => d.units.human = Some(1024),
            0x81 => d.units.human = Some(1000),
            b'k' => {
                d.units = Units {
                    block: 1024,
                    suffix: None,
                    human: None,
                }
            }
            b'm' => {
                d.units = Units {
                    block: 1 << 20,
                    suffix: None,
                    human: None,
                }
            }
            b'l' => d.count_links = true,
            b'L' => d.deref = true,
            b'P' => d.deref = false,
            b'0' => d.eol = 0,
            b'S' => d.separate = true,
            b's' => summarize = true,
            b'x' => d.one_fs = true,
            0x82 => d.exclude.push(v),
            b'X' => match super::read_input("du", &v) {
                Some(data) => d
                    .exclude
                    .extend(super::split_lines(&data).into_iter().map(<[u8]>::to_vec)),
                None => return 1,
            },
            0x83 => return super::help("du", "[OPTION]... [FILE]..."),
            0x84 => return super::version("du"),
            _ => {}
        }
    }
    if summarize {
        if d.max_depth.is_some_and(|n| n > 0) {
            err("du", "cannot both summarize and show all entries");
            usage_hint("du");
            return 1;
        }
        d.max_depth = Some(0);
    }
    if summarize && d.all {
        err("du", "cannot both summarize and show all entries");
        usage_hint("du");
        return 1;
    }
    let ops = if ops.is_empty() {
        vec![b".".to_vec()]
    } else {
        ops
    };
    let mut sum = 0;
    for p in &ops {
        sum += d.walk(p, 0, true, None);
    }
    if total {
        d.print(sum, b"total");
    }
    d.flush();
    d.status
}

// ---- df ---------------------------------------------------------------------------

/// A mounted filesystem.
struct Mount {
    source: Vec<u8>,
    target: Vec<u8>,
    kind: Vec<u8>,
}

/// The mounts in `/proc/self/mounts`.
fn mounts() -> Vec<Mount> {
    let Ok(data) = std::fs::read("/proc/self/mounts") else {
        return Vec::new();
    };
    let unescape = |f: &[u8]| {
        let mut v = Vec::new();
        let mut k = 0;
        while k < f.len() {
            if f[k] == b'\\'
                && k + 3 < f.len()
                && let Ok(c) = u8::from_str_radix(&String::from_utf8_lossy(&f[k + 1..k + 4]), 8)
            {
                v.push(c);
                k += 4;
                continue;
            }
            v.push(f[k]);
            k += 1;
        }
        v
    };
    data.split(|&b| b == b'\n')
        .filter_map(|l| {
            let f: Vec<&[u8]> = l.split(|&b| b == b' ').collect();
            (f.len() >= 3).then(|| Mount {
                source: unescape(f[0]),
                target: unescape(f[1]),
                kind: f[2].to_vec(),
            })
        })
        .collect()
}

/// `df [-ahHikPT] [-B SIZE] [-t TYPE] [-x TYPE] [--output[=FIELDS]] [FILE]...`
pub fn df(argv: &[Vec<u8>]) -> i32 {
    const LONG: &[LongOpt] = &[
        ("all", b'a', No),
        ("block-size", b'B', Yes),
        ("human-readable", b'h', No),
        ("si", b'H', No),
        ("inodes", b'i', No),
        ("local", b'l', No),
        ("output", 0x80, Optional),
        ("portability", b'P', No),
        ("print-type", b'T', No),
        ("type", b't', Yes),
        ("exclude-type", b'x', Yes),
        ("total", 0x81, No),
        ("sync", 0x82, No),
        ("no-sync", 0x83, No),
        ("help", 0x84, No),
        ("version", 0x85, No),
    ];
    let Some((opts, ops)) = getopt("df", argv, "aB:hHiklmPTt:vx:", LONG, false) else {
        return 1;
    };
    let mut units = Units {
        block: 1024,
        suffix: None,
        human: None,
    };
    let (mut all, mut inodes, mut posix, mut print_type, mut grand_total) =
        (false, false, false, false, false);
    let mut only: Vec<Vec<u8>> = Vec::new();
    let mut except: Vec<Vec<u8>> = Vec::new();
    let mut output: Option<Vec<Vec<u8>>> = None;
    for (c, v) in &opts {
        let v = v.clone().unwrap_or_default();
        match c {
            b'a' => all = true,
            b'B' => match block_size(&v) {
                Some((n, s)) => {
                    units = Units {
                        block: n,
                        suffix: s,
                        human: None,
                    }
                }
                None => {
                    err("df", format!("invalid -B argument {}", quote(&v)));
                    return 1;
                }
            },
            b'h' => units.human = Some(1024),
            b'H' => units.human = Some(1000),
            b'i' => inodes = true,
            b'k' => {
                units = Units {
                    block: 1024,
                    suffix: None,
                    human: None,
                }
            }
            b'm' => {
                units = Units {
                    block: 1 << 20,
                    suffix: None,
                    human: None,
                }
            }
            b'P' => posix = true,
            b'T' => print_type = true,
            b't' => only.push(v),
            b'x' => except.push(v),
            0x80 => {
                let list = if v.is_empty() {
                    b"source,fstype,itotal,iused,iavail,ipcent,size,used,avail,pcent,file,target"
                        .to_vec()
                } else {
                    v
                };
                let fields: Vec<Vec<u8>> = list.split(|&b| b == b',').map(<[u8]>::to_vec).collect();
                for f in &fields {
                    if !matches!(
                        f.as_slice(),
                        b"source"
                            | b"fstype"
                            | b"itotal"
                            | b"iused"
                            | b"iavail"
                            | b"ipcent"
                            | b"size"
                            | b"used"
                            | b"avail"
                            | b"pcent"
                            | b"file"
                            | b"target"
                    ) {
                        err("df", format!("{}: invalid field", quote(f)));
                        usage_hint("df");
                        return 1;
                    }
                }
                output = Some(fields);
            }
            0x81 => grand_total = true,
            0x84 => return super::help("df", "[OPTION]... [FILE]..."),
            0x85 => return super::version("df"),
            _ => {}
        }
    }
    let fields: Vec<Vec<u8>> = output.unwrap_or_else(|| {
        let mut f: Vec<&[u8]> = vec![b"source"];
        if print_type {
            f.push(b"fstype");
        }
        if inodes {
            f.extend_from_slice(&[b"itotal", b"iused", b"iavail", b"ipcent"]);
        } else {
            f.extend_from_slice(&[b"size", b"used", b"avail", b"pcent"]);
        }
        f.push(b"target");
        f.into_iter().map(<[u8]>::to_vec).collect()
    });
    let all_mounts = mounts();
    // The mounts to show, with the file named for each (`file`).
    let mut rows: Vec<(usize, Vec<u8>)> = Vec::new();
    let mut status = 0;
    if ops.is_empty() {
        let mut seen: Vec<u64> = Vec::new();
        for (k, m) in all_mounts.iter().enumerate() {
            let Ok(info) = super::fs::statfs_info(&m.target) else {
                continue;
            };
            if !all && info.0 == 0 {
                continue;
            }
            if !only.is_empty() && !only.contains(&m.kind) {
                continue;
            }
            if except.contains(&m.kind) {
                continue;
            }
            let dev = fs::metadata(&m.target[..]).map_or(0, |x| x.device());
            if !all {
                if let Some(p) = seen.iter().position(|&d| d == dev) {
                    // The shorter mount point wins, as GNU.
                    let (old, _) = rows[p].clone();
                    if all_mounts[old].target.len() > m.target.len() {
                        rows[p] = (k, b"-".to_vec());
                    }
                    continue;
                }
                seen.push(dev);
            }
            rows.push((k, b"-".to_vec()));
        }
    } else {
        for p in &ops {
            if let Err(e) = fs::metadata(&p[..]) {
                err(
                    "df",
                    format!("{}: {}", String::from_utf8_lossy(p), sys::strerror(e)),
                );
                status = 1;
                continue;
            }
            let Some(full) = super::fs::canonical_path(p) else {
                continue;
            };
            let best = all_mounts
                .iter()
                .enumerate()
                .filter(|(_, m)| {
                    full == m.target
                        || m.target == b"/"
                        || (full.starts_with(&m.target) && full.get(m.target.len()) == Some(&b'/'))
                })
                .max_by_key(|(k, m)| (m.target.len(), *k))
                .map(|(k, _)| k);
            if let Some(k) = best {
                let kind = &all_mounts[k].kind;
                if (only.is_empty() || only.contains(kind)) && !except.contains(kind) {
                    rows.push((k, p.clone()));
                }
            }
        }
    }
    let header = |f: &[u8]| -> String {
        match f {
            b"source" => "Filesystem".into(),
            b"fstype" => "Type".into(),
            b"itotal" => "Inodes".into(),
            b"iused" => "IUsed".into(),
            b"iavail" => "IFree".into(),
            b"ipcent" => "IUse%".into(),
            b"size" => {
                if units.human.is_some() {
                    "Size".into()
                } else if posix && units.block == 1024 && units.suffix.is_none() {
                    "1024-blocks".into()
                } else if let Some(s) = &units.suffix {
                    format!("1{s}-blocks")
                } else if units.block.is_multiple_of(1024) && units.block >= 1024 {
                    let k = units.block / 1024;
                    match k {
                        1 => "1K-blocks".into(),
                        1024 => "1M-blocks".into(),
                        _ => format!("{}-blocks", units.block),
                    }
                } else {
                    format!("{}-blocks", units.block)
                }
            }
            b"used" => "Used".into(),
            b"avail" => {
                if units.human.is_some() {
                    "Avail".into()
                } else {
                    "Available".into()
                }
            }
            b"pcent" => {
                if posix {
                    "Capacity".into()
                } else {
                    "Use%".into()
                }
            }
            b"file" => "File".into(),
            _ => "Mounted on".into(),
        }
    };
    let pct = |used: u64, avail: u64| -> String {
        if used + avail == 0 {
            "-".into()
        } else {
            format!("{}%", (used * 100).div_ceil(used + avail))
        }
    };
    let mut table: Vec<Vec<String>> = vec![fields.iter().map(|f| header(f)).collect()];
    let mut totals = [0u64; 6];
    for (k, file) in &rows {
        let m = &all_mounts[*k];
        let Ok((blocks, bfree, bavail, files, ffree, frsize)) = super::fs::statfs_info(&m.target)
        else {
            continue;
        };
        let (total_b, free_b, avail_b) = (blocks * frsize, bfree * frsize, bavail * frsize);
        let used_b = total_b.saturating_sub(free_b);
        let iused = files.saturating_sub(ffree);
        totals[0] += total_b;
        totals[1] += used_b;
        totals[2] += avail_b;
        totals[3] += files;
        totals[4] += iused;
        totals[5] += ffree;
        let cell = |f: &[u8]| -> String {
            match f {
                b"source" => String::from_utf8_lossy(&m.source).into_owned(),
                b"fstype" => String::from_utf8_lossy(&m.kind).into_owned(),
                b"itotal" => inode_count(files, &units),
                b"iused" => inode_count(iused, &units),
                b"iavail" => inode_count(ffree, &units),
                b"ipcent" => pct(iused, ffree),
                b"size" => units.show(total_b),
                b"used" => units.show(used_b),
                b"avail" => units.show(avail_b),
                b"pcent" => pct(used_b / 1024, avail_b / 1024),
                b"file" => String::from_utf8_lossy(file).into_owned(),
                _ => String::from_utf8_lossy(&m.target).into_owned(),
            }
        };
        table.push(fields.iter().map(|f| cell(f)).collect());
    }
    if grand_total {
        let cell = |f: &[u8]| -> String {
            match f {
                b"source" => "total".into(),
                b"fstype" | b"file" | b"target" => "-".into(),
                b"itotal" => inode_count(totals[3], &units),
                b"iused" => inode_count(totals[4], &units),
                b"iavail" => inode_count(totals[5], &units),
                b"ipcent" => pct(totals[4], totals[5]),
                b"size" => units.show(totals[0]),
                b"used" => units.show(totals[1]),
                b"avail" => units.show(totals[2]),
                _ => pct(totals[1] / 1024, totals[2] / 1024),
            }
        };
        table.push(fields.iter().map(|f| cell(f)).collect());
    }
    // GNU's minimum widths, and which columns are left-aligned.
    let min_width = |f: &[u8]| match f {
        b"source" => 14,
        b"fstype" | b"ipcent" | b"pcent" | b"file" => 4,
        b"target" => 0,
        _ => 5,
    };
    let left = |f: &[u8]| matches!(f, b"source" | b"fstype" | b"file" | b"target");
    let widths: Vec<usize> = fields
        .iter()
        .enumerate()
        .map(|(c, f)| {
            table
                .iter()
                .map(|r| r[c].chars().count())
                .max()
                .unwrap_or(0)
                .max(min_width(f))
        })
        .collect();
    let mut out = String::new();
    if table.len() == 1 {
        table.clear();
    }
    for r in &table {
        let mut line = String::new();
        for (c, f) in fields.iter().enumerate() {
            if c > 0 {
                line.push(' ');
            }
            let w = widths[c];
            if c + 1 == fields.len() && left(f) {
                line.push_str(&r[c]);
            } else if left(f) {
                line.push_str(&format!("{:<w$}", r[c]));
            } else {
                line.push_str(&format!("{:>w$}", r[c]));
            }
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    if !super::write_output("df", out.as_bytes()) {
        return 1;
    }
    if rows.is_empty() && status == 0 {
        err("df", "no file systems processed");
        return 1;
    }
    status
}

/// An inode count, human-readable with `-h`.
fn inode_count(n: u64, units: &Units) -> String {
    match units.human {
        Some(u) => human(n, u),
        None => n.to_string(),
    }
}
