//! Client for apkg's ioctl protocol (see apkg's `docs/ioctl.md`).
//!
//! The apkg daemon answers "which package provides `bin/foo`" with one
//! ioctl on its mount, from the local index: no network, no download. azsh
//! uses it to resolve the special `@/bin` and `@/sbin` entries of `PATH`:
//! a command `foo` found through `@/bin` runs as
//! `/pkg/main/<package>/bin/foo`.
//!
//! The encoder and decoder are pure functions over byte buffers, tested
//! without a daemon; [`Mount`] does the system calls.

use crate::sys;

/// `APKG_IOC_PROVIDES`: providers of an exact path.
pub const IOC_PROVIDES: u8 = 1;
/// `APKG_IOC_LIST`: provided paths starting with a prefix.
pub const IOC_LIST: u8 = 2;
/// `APKG_IOC_PACKAGES`: packages whose name starts with a prefix.
pub const IOC_PACKAGES: u8 = 3;
/// `APKG_IOC_DATABASES`: the loaded databases.
pub const IOC_DATABASES: u8 = 4;

/// `APKG_LIST_COLLAPSE`: list each directory below the prefix once.
pub const LIST_COLLAPSE: u32 = 1;
/// `APKG_REPLY_MORE`: the listing goes on; resume after the last entry.
pub const REPLY_MORE: u32 = 1;
/// `APKG_ENTRY_CURRENT`: the version the package name resolves to.
pub const ENTRY_CURRENT: u16 = 1;

/// Size of the request/reply buffer: what the protocol documentation
/// recommends for few round trips.
pub const BUF_SIZE: usize = 16376;

/// Longest query or resume key the daemon accepts.
pub const MAX_STRING: usize = 4096;

/// The request number for `_IOWR('a', nr, char[size])`, with the generic
/// Linux encoding (x86, arm, riscv).
pub const fn request(nr: u8, size: usize) -> u32 {
    (3 << 30) | ((size as u32 & 0x3fff) << 16) | ((b'a' as u32) << 8) | nr as u32
}

/// Writes a request into `buf` (zeroed first).
///
/// Returns `None` when the strings do not fit, or are longer than the
/// protocol allows, or contain a NUL.
pub fn encode(
    buf: &mut [u8],
    flags: u32,
    query: &[u8],
    after: &[u8],
    platform: &[u8],
) -> Option<()> {
    if query.len() > MAX_STRING || after.len() > MAX_STRING {
        return None;
    }
    if [query, after, platform].iter().any(|s| s.contains(&0)) {
        return None;
    }
    let need = 8 + query.len() + after.len() + platform.len() + 3;
    if need > buf.len() {
        return None;
    }
    buf.fill(0);
    buf[0..4].copy_from_slice(&flags.to_ne_bytes());
    let mut o = 8;
    for s in [query, after, platform] {
        buf[o..o + s.len()].copy_from_slice(s);
        o += s.len() + 1;
    }
    Some(())
}

/// One entry of a reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// String 1: the path (provides/list), the full package name
    /// (packages) or the platform (databases).
    pub s1: Vec<u8>,
    /// String 2: the package of a path, the name without version, or the
    /// database name.
    pub s2: Vec<u8>,
    /// String 3: a symlink's target, or the database version stamp.
    pub s3: Vec<u8>,
    /// `st_mode` of a provided path.
    pub mode: u32,
    /// Size in bytes (or package count for databases).
    pub size: u64,
    /// `APKG_ENTRY_*` flags.
    pub flags: u16,
}

/// A decoded reply: its entries, and whether more follow.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reply {
    /// The entries, in the daemon's order.
    pub entries: Vec<Entry>,
    /// `APKG_REPLY_MORE` was set.
    pub more: bool,
}

fn u16_at(b: &[u8], o: usize) -> Option<usize> {
    Some(u16::from_ne_bytes(b.get(o..o + 2)?.try_into().ok()?) as usize)
}
fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(b.get(o..o + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_ne_bytes(b.get(o..o + 8)?.try_into().ok()?))
}

/// Decodes a reply buffer. Returns `None` if it is malformed.
pub fn decode(buf: &[u8]) -> Option<Reply> {
    let count = u32_at(buf, 0)?;
    let rflags = u32_at(buf, 4)?;
    let mut entries = Vec::with_capacity(count.min(1024) as usize);
    let mut o = 8usize;
    for _ in 0..count {
        let len = u32_at(buf, o)? as usize;
        if len < 24 || o.checked_add(len)? > buf.len() {
            return None;
        }
        let e = &buf[o..o + len];
        let lens = [u16_at(e, 16)?, u16_at(e, 18)?, u16_at(e, 20)?];
        let mut s = 24usize;
        let mut strs: [Vec<u8>; 3] = Default::default();
        for (i, l) in lens.iter().enumerate() {
            strs[i] = e.get(s..s + l)?.to_vec();
            s += l + 1;
        }
        let [s1, s2, s3] = strs;
        entries.push(Entry {
            s1,
            s2,
            s3,
            mode: u32_at(e, 4)?,
            size: u64_at(e, 8)?,
            flags: u16_at(e, 22)? as u16,
        });
        o += len;
    }
    Some(Reply {
        entries,
        more: rflags & REPLY_MORE != 0,
    })
}

/// An open apkg mount: where queries go, and where packages are found.
#[derive(Debug)]
pub struct Mount {
    handle: oscall::OwnedHandle,
    /// The package tree: `<root>/<package>/<path>` is a provided file.
    root: Vec<u8>,
}

/// Platforms to ask, in order, for something to run on this machine: the
/// host's (empty), then the architecture-independent databases.
pub const HOST_PLATFORMS: [&[u8]; 3] = [b"", b"linux.any", b"any.any"];

/// Only replace the system PATH when the system package tree is usable.
/// An ordinary mountpoint left behind by a stopped daemon also opens as
/// a directory. A successful query (even with no providers) distinguishes
/// it from a live mount. Leave the resolver free to open its own handle.
pub(crate) fn system_available() -> bool {
    oscall::fs::metadata(&b"/pkg/main"[..]).is_ok_and(|m| m.is_dir())
        && Mount::open_default(None).is_some_and(|m| m.provides(b"bin/sh", b"").is_ok())
}

impl Mount {
    /// Opens the system mount `/pkg/main`, or the user's `~/pkg/main` when
    /// only that one exists.
    pub fn open_default(home: Option<&[u8]>) -> Option<Mount> {
        if let Some(m) = Mount::open(b"/pkg", b"main") {
            return Some(m);
        }
        let home = home?;
        let mut base = home.to_vec();
        base.extend_from_slice(b"/pkg");
        Mount::open(&base, b"main")
    }

    /// Opens `<base>/<db>`. When it is an overlay (`<base>/.<db>-rw`
    /// exists), queries go to `<base>/.<db>-ro`, the package tree under
    /// it, since overlayfs answers unknown ioctls with `ENOTTY`.
    pub fn open(base: &[u8], db: &[u8]) -> Option<Mount> {
        let mut root = base.to_vec();
        root.push(b'/');
        root.extend_from_slice(db);
        let mut ro = base.to_vec();
        ro.extend_from_slice(b"/.");
        ro.extend_from_slice(db);
        ro.extend_from_slice(b"-ro");
        let mut rw = base.to_vec();
        rw.extend_from_slice(b"/.");
        rw.extend_from_slice(db);
        rw.extend_from_slice(b"-rw");
        let query = if oscall::fs::metadata(&rw[..]).is_ok() {
            &ro
        } else {
            &root
        };
        let handle = sys::open_handle(query, true)
            .or_else(|_| sys::open_handle(&root, true))
            .ok()?;
        Some(Mount { handle, root })
    }

    /// The package tree, e.g. `/pkg/main`.
    pub fn root(&self) -> &[u8] {
        &self.root
    }

    /// Sends one request and decodes the reply.
    pub fn call(
        &self,
        nr: u8,
        flags: u32,
        query: &[u8],
        after: &[u8],
        platform: &[u8],
    ) -> sys::Result<Reply> {
        let einval = || sys::Error::from_raw_os_error(oscall::raw::linux::errno::EINVAL);
        let mut buf = vec![0u8; BUF_SIZE];
        encode(&mut buf, flags, query, after, platform).ok_or_else(einval)?;
        // SAFETY: the request encodes BUF_SIZE, the size of `buf`, which
        // the daemon reads and overwrites.
        unsafe {
            oscall::io::unix::ioctl(
                &self.handle,
                request(nr, BUF_SIZE) as _,
                buf.as_mut_ptr().cast(),
            )
        }?;
        decode(&buf).ok_or_else(einval)
    }

    /// Providers of the exact path `path` (e.g. `bin/bash`) on `platform`,
    /// best first. Empty when nothing provides it.
    pub fn provides(&self, path: &[u8], platform: &[u8]) -> sys::Result<Vec<Entry>> {
        match self.call(IOC_PROVIDES, 0, path, b"", platform) {
            Ok(r) => Ok(r.entries),
            Err(e) if e.raw_os_error() == oscall::raw::linux::errno::ENOENT => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    /// The file that runs for `path` on this machine:
    /// `<root>/<package>/<path>` of the best provider, asking the host
    /// platform, then `linux.any`, then `any.any`.
    pub fn which(&self, path: &[u8]) -> Option<Vec<u8>> {
        provider(&self.root, |platform| self.provides(path, platform))
    }

    /// Every path below `prefix` with its best provider (host platform
    /// only), following `APKG_REPLY_MORE`.
    pub fn list(&self, prefix: &[u8], flags: u32) -> sys::Result<Vec<Entry>> {
        self.list_on(prefix, flags, b"")
    }

    /// Every path below `prefix` on `platform` (empty: the host's), with
    /// its best provider, following `APKG_REPLY_MORE`.
    pub fn list_on(&self, prefix: &[u8], flags: u32, platform: &[u8]) -> sys::Result<Vec<Entry>> {
        pages(|after| self.call(IOC_LIST, flags, prefix, after, platform))
    }

    /// Every path below `prefix` that something provides on this machine:
    /// the host platform's, then `linux.any`'s and `any.any`'s (those
    /// that cannot be loaded are skipped), each path once (from the first
    /// platform that has it), in byte order.
    pub fn list_host(&self, prefix: &[u8], flags: u32) -> Vec<Entry> {
        let lists = HOST_PLATFORMS
            .iter()
            .filter_map(|p| self.list_on(prefix, flags, p).ok())
            .collect();
        merge_listings(lists)
    }

    /// Names of the commands directly in `dir` (e.g. `bin`) whose name
    /// starts with `start`, for completion: subdirectories are left out.
    pub fn commands(&self, dir: &[u8], start: &[u8]) -> Vec<Vec<u8>> {
        let mut prefix = dir.to_vec();
        if !prefix.is_empty() && !prefix.ends_with(b"/") {
            prefix.push(b'/');
        }
        let dir_len = prefix.len();
        prefix.extend_from_slice(start);
        children(&self.list_host(&prefix, LIST_COLLAPSE), dir_len)
    }
}

fn provider(
    root: &[u8],
    mut provides: impl FnMut(&[u8]) -> sys::Result<Vec<Entry>>,
) -> Option<Vec<u8>> {
    for platform in HOST_PLATFORMS {
        // An architecture-independent database that cannot be loaded
        // (ENXIO, EIO) is skipped, as apkg-ctl does.
        let Ok(entries) = provides(platform) else {
            continue;
        };
        if let Some(e) = entries.first() {
            let mut full = root.to_vec();
            full.push(b'/');
            full.extend_from_slice(&e.s2);
            full.push(b'/');
            full.extend_from_slice(&e.s1);
            return Some(full);
        }
    }
    None
}

fn pages(mut fetch: impl FnMut(&[u8]) -> sys::Result<Reply>) -> sys::Result<Vec<Entry>> {
    let mut out = Vec::new();
    let mut after = Vec::new();
    loop {
        let r = fetch(&after)?;
        if r.more {
            let Some(last) = r.entries.last().filter(|e| e.s1 > after) else {
                return Err(sys::Error::from_raw_os_error(
                    oscall::raw::linux::errno::EIO,
                ));
            };
            after = last.s1.clone();
        }
        let more = r.more;
        out.extend(r.entries);
        if !more {
            break;
        }
    }
    Ok(out)
}

/// Merges listings, the first one that has a path winning, sorted.
pub fn merge_listings(lists: Vec<Vec<Entry>>) -> Vec<Entry> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for list in lists {
        for e in list {
            if seen.insert(e.s1.clone()) {
                out.push(e);
            }
        }
    }
    out.sort_by(|a, b| a.s1.cmp(&b.s1));
    out
}

/// The names below a directory prefix `dir_len` bytes long that are
/// direct children and not directories.
pub fn children(entries: &[Entry], dir_len: usize) -> Vec<Vec<u8>> {
    const S_IFMT: u32 = 0o170000;
    const S_IFDIR: u32 = 0o040000;
    entries
        .iter()
        .filter(|e| e.mode & S_IFMT != S_IFDIR && e.s1.len() > dir_len)
        .map(|e| &e.s1[dir_len..])
        .filter(|n| !n.contains(&b'/'))
        .map(<[u8]>::to_vec)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_number_matches_doc() {
        assert_eq!(request(IOC_PROVIDES, 4096), 0xd000_6101);
    }

    #[test]
    fn encode_layout() {
        let mut b = [0xffu8; 64];
        encode(&mut b, 1, b"bin/sh", b"", b"linux.any").unwrap();
        assert_eq!(&b[0..4], &1u32.to_ne_bytes());
        assert_eq!(&b[4..8], &[0; 4]);
        assert_eq!(&b[8..15], b"bin/sh\0");
        assert_eq!(b[15], 0);
        assert_eq!(&b[16..26], b"linux.any\0");
        assert!(b[26..].iter().all(|&x| x == 0));
        assert!(encode(&mut [0u8; 12], 0, b"bin/sh", b"", b"").is_none());
        assert!(encode(&mut b, 0, b"a\0b", b"", b"").is_none());
    }

    fn entry(buf: &mut Vec<u8>, s: [&[u8]; 3], mode: u32, size: u64, flags: u16) {
        let start = buf.len();
        let body = 24 + s.iter().map(|x| x.len() + 1).sum::<usize>();
        let len = body.div_ceil(8) * 8;
        buf.extend_from_slice(&(len as u32).to_ne_bytes());
        buf.extend_from_slice(&mode.to_ne_bytes());
        buf.extend_from_slice(&size.to_ne_bytes());
        for x in s {
            buf.extend_from_slice(&(x.len() as u16).to_ne_bytes());
        }
        buf.extend_from_slice(&flags.to_ne_bytes());
        for x in s {
            buf.extend_from_slice(x);
            buf.push(0);
        }
        buf.resize(start + len, 0);
    }

    #[test]
    fn decode_reply() {
        let mut b = Vec::new();
        b.extend_from_slice(&2u32.to_ne_bytes());
        b.extend_from_slice(&REPLY_MORE.to_ne_bytes());
        entry(
            &mut b,
            [b"bin/bash", b"app-shells.bash.core.5.3.p9.linux.amd64", b""],
            0o100755,
            4709000,
            1,
        );
        entry(&mut b, [b"bin/sh", b"x.y.1", b"bash"], 0o120777, 4, 0);
        b.resize(BUF_SIZE, 0);
        let r = decode(&b).unwrap();
        assert!(r.more);
        assert_eq!(r.entries.len(), 2);
        assert_eq!(r.entries[0].s1, b"bin/bash");
        assert_eq!(r.entries[0].s2, b"app-shells.bash.core.5.3.p9.linux.amd64");
        assert_eq!(r.entries[0].mode, 0o100755);
        assert_eq!(r.entries[0].size, 4709000);
        assert_eq!(r.entries[0].flags, ENTRY_CURRENT);
        assert_eq!(r.entries[1].s3, b"bash");
    }

    fn e(path: &str, pkg: &str, mode: u32) -> Entry {
        Entry {
            s1: path.as_bytes().to_vec(),
            s2: pkg.as_bytes().to_vec(),
            s3: Vec::new(),
            mode,
            size: 0,
            flags: 0,
        }
    }

    #[test]
    fn platform_fallback_and_pagination() {
        let mut asked = Vec::new();
        let path = provider(b"/test", |platform| {
            asked.push(platform.to_vec());
            match platform {
                b"" => Ok(vec![]),
                b"linux.any" => Err(sys::Error::from_raw_os_error(
                    oscall::raw::linux::errno::EIO,
                )),
                _ => Ok(vec![e("bin/tool", "pkg", 0o100755)]),
            }
        });
        assert_eq!(asked, HOST_PLATFORMS);
        assert_eq!(path.unwrap(), b"/test/pkg/bin/tool");
        assert!(provider(b"/test", |_| Ok(vec![])).is_none());

        let listing = pages(|after| {
            let (file, more) = match after {
                b"" => ("bin/basename", true),
                b"bin/basename" => ("bin/bash", false),
                _ => panic!("unexpected cursor {after:?}"),
            };
            Ok(Reply {
                entries: vec![e(file, "pkg", 0o100755)],
                more,
            })
        })
        .unwrap();
        assert_eq!(children(&listing, 4), [b"basename".as_slice(), b"bash"]);
        assert!(
            pages(|_| Ok(Reply {
                entries: vec![e("bin/x", "pkg", 0)],
                more: true
            }))
            .is_err()
        );
    }

    #[test]
    fn merge_and_children() {
        let host = vec![e("bin/ls", "a", 0o100755), e("bin/lsx/", "", 0o040755)];
        let any = vec![e("bin/ls", "b", 0o100755), e("bin/lsblk", "c", 0o120777)];
        let m = merge_listings(vec![host, any]);
        assert_eq!(m.len(), 3);
        assert_eq!(m[0].s2, b"a");
        assert_eq!(children(&m, 4), vec![b"ls".to_vec(), b"lsblk".to_vec()]);
        let deep = vec![e("bin/x/y", "a", 0o100755)];
        assert!(children(&deep, 4).is_empty());
    }

    #[test]
    fn decode_rejects_truncated() {
        let mut b = Vec::new();
        b.extend_from_slice(&1u32.to_ne_bytes());
        b.extend_from_slice(&0u32.to_ne_bytes());
        b.extend_from_slice(&200u32.to_ne_bytes());
        b.resize(64, 0);
        assert!(decode(&b).is_none());
    }
}
