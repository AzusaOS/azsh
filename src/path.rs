//! `PATH`: the system directories azsh takes out of it, the `@/bin` and
//! `@/sbin` entries it puts in their place, and command lookup.
//!
//! Without a working system apkg mount at `/pkg/main`, azsh keeps the
//! incoming `PATH`. With one, it removes the host's binary directories (`/bin`,
//! `/usr/bin`, `/usr/local/sbin`...) from `PATH` and puts `@/bin:@/sbin`
//! where the first of them was. An `@/<dir>` entry is not a directory: a
//! command `foo` is looked up there by asking the apkg daemon which
//! package provides `<dir>/foo` (see [`crate::apkg`]), and runs from
//! `/pkg/main/<package>/<dir>/foo`.
//!
//! Other programs know nothing of `@/` entries, so the `PATH` passed to
//! the commands azsh starts has them turned back into real directories
//! (see [`for_children`]): the system directories taken out on start, or
//! the usual ones.

use std::collections::{HashMap, HashSet};

use crate::apkg;
use crate::sys;

/// Directories of the host system that azsh drops from `PATH` on start.
pub const SYSTEM_DIRS: &[&[u8]] = &[
    b"/bin",
    b"/sbin",
    b"/usr/bin",
    b"/usr/sbin",
    b"/usr/local/bin",
    b"/usr/local/sbin",
];

/// What azsh puts in their place.
pub const APKG_ENTRIES: &[&[u8]] = &[b"@/bin", b"@/sbin"];

/// The default search path on a system running apkg.
pub const DEFAULT_PATH: &[u8] = b"@/bin:@/sbin";

/// Search path for a conventional Linux system started without `PATH`.
const SYSTEM_PATH: &[u8] = b"/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// A replacement for the inherited value, or `None` to keep it verbatim.
pub(crate) fn startup(inherited: Option<&[u8]>, use_apkg: bool) -> Option<Vec<u8>> {
    match (inherited, use_apkg) {
        (Some(p), true) => Some(filter(p)),
        (None, true) => Some(DEFAULT_PATH.to_vec()),
        (Some(_), false) => None,
        (None, false) => Some(SYSTEM_PATH.to_vec()),
    }
}

fn is_system_dir(dir: &[u8]) -> bool {
    let mut d = dir;
    while d.len() > 1 && d.ends_with(b"/") {
        d = &d[..d.len() - 1];
    }
    SYSTEM_DIRS.contains(&d)
}

/// Rewrites a `PATH` value: system directories out, `@/bin:@/sbin` in at
/// the place of the first one removed (at the end if none was there and
/// they are missing). Order and other entries are kept; duplicates of the
/// `@` entries are not added.
pub fn filter(path: &[u8]) -> Vec<u8> {
    let mut out: Vec<&[u8]> = Vec::new();
    let mut inserted = path
        .split(|&b| b == b':')
        .any(|e| APKG_ENTRIES.contains(&e));
    for entry in path.split(|&b| b == b':') {
        if is_system_dir(entry) {
            if !inserted {
                out.extend_from_slice(APKG_ENTRIES);
                inserted = true;
            }
        } else if !entry.is_empty() || !path.is_empty() {
            out.push(entry);
        }
    }
    if !inserted {
        out.extend_from_slice(APKG_ENTRIES);
    }
    out.join(&b':')
}

fn trim_slashes(dir: &[u8]) -> &[u8] {
    let mut d = dir;
    while d.len() > 1 && d.ends_with(b"/") {
        d = &d[..d.len() - 1];
    }
    d
}

/// The system directories [`filter`] takes out of `path`, in order,
/// without repeats: what the `@/` entries stand for in the `PATH` of
/// other programs.
pub fn system_dirs_in(path: &[u8]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    for entry in path.split(|&b| b == b':') {
        let d = trim_slashes(entry);
        if is_system_dir(d) && !out.iter().any(|o| o == d) {
            out.push(d.to_vec());
        }
    }
    out
}

/// `path` as other programs can use it: each `@/<dir>` entry becomes the
/// directories of `system` named `<dir>` (`@/bin`: `/usr/local/bin`,
/// `/usr/bin`, `/bin`...), in their order (none if it has no such
/// directory), or the usual `/usr/local/<dir>:/usr/<dir>:/<dir>` when
/// `system` is empty. A
/// directory already there is not repeated. `None` when `path` has no
/// `@/` entry.
pub fn for_children(path: &[u8], system: &[Vec<u8>]) -> Option<Vec<u8>> {
    if !path.split(|&b| b == b':').any(|e| e.starts_with(b"@/")) {
        return None;
    }
    let mut out: Vec<Vec<u8>> = Vec::new();
    let add = |out: &mut Vec<Vec<u8>>, d: Vec<u8>| {
        if d.is_empty() || !out.contains(&d) {
            out.push(d);
        }
    };
    for entry in path.split(|&b| b == b':') {
        let Some(sub) = entry.strip_prefix(b"@/") else {
            add(&mut out, entry.to_vec());
            continue;
        };
        let sub = trim_slashes(sub);
        let named: Vec<&Vec<u8>> = system
            .iter()
            .filter(|d| d.rsplit(|&b| b == b'/').next() == Some(sub))
            .collect();
        if system.is_empty() {
            for pre in [&b"/usr/local/"[..], b"/usr/", b"/"] {
                let mut d = pre.to_vec();
                d.extend_from_slice(sub);
                add(&mut out, d);
            }
        } else {
            for d in named {
                add(&mut out, d.clone());
            }
        }
    }
    Some(out.join(&b':'))
}

/// Translate the PATH in a NUL-terminated execve environment.
pub(crate) fn expand_env(env: &mut [Vec<u8>], system: &[Vec<u8>]) {
    // `@/` entries mean nothing to other programs.
    for e in env {
        if let Some(p) = e.strip_prefix(b"PATH=")
            && let Some(p) = for_children(p.strip_suffix(b"\0").unwrap_or(p), system)
        {
            let mut n = b"PATH=".to_vec();
            n.extend_from_slice(&p);
            n.push(0);
            *e = n;
        }
    }
}

/// Looks commands up in `PATH` and remembers what it found, as bash's
/// `hash` does.
#[derive(Debug, Default)]
pub struct Resolver {
    hash: crate::vars::Assoc,
    /// How many times each remembered location was used (`hash`).
    hits: HashMap<Vec<u8>, u32>,
    /// Entries found after a current-directory component. That component
    /// can start matching after cd or when a local executable is created.
    check_dot: HashSet<Vec<u8>>,
    /// The apkg mount, opened on first use; `Some(None)` once that failed.
    mount: Option<Option<apkg::Mount>>,
    /// `$HOME` when the mount was looked for, for `~/pkg/main`.
    pub home: Option<Vec<u8>>,
    /// The system directories taken out of `PATH` on start (see
    /// [`for_children`]).
    pub system: Vec<Vec<u8>>,
}

impl Resolver {
    /// A resolver; `home` is where `~/pkg/main` is looked for.
    pub fn new(home: Option<Vec<u8>>) -> Self {
        Resolver {
            home,
            ..Resolver::default()
        }
    }

    /// Forgets every remembered location (`hash -r`, or `PATH` changed).
    pub fn clear(&mut self) {
        self.hash = Default::default();
        self.check_dot.clear();
        self.hits.clear();
    }

    /// Remembers `path` for `name` (`hash -p`).
    pub fn insert(&mut self, name: &[u8], path: &[u8]) {
        self.check_dot.remove(name);
        self.hash.insert(name.to_vec(), path.to_vec());
        self.hits.insert(name.to_vec(), 0);
    }

    /// How many times the remembered location of `name` was used.
    pub fn hits(&self, name: &[u8]) -> u32 {
        self.hits.get(name).copied().unwrap_or(0)
    }

    /// Sets the use count of `name` (`hash name` starts it at 0).
    pub fn set_hits(&mut self, name: &[u8], n: u32) {
        if self.hash.get(name).is_some() {
            self.hits.insert(name.to_vec(), n);
        }
    }

    /// Forgets `name` (`hash -d`). Returns whether it was remembered.
    pub fn remove(&mut self, name: &[u8]) -> bool {
        self.check_dot.remove(name);
        self.hits.remove(name);
        self.hash.remove(name)
    }

    /// The remembered location of `name`.
    pub fn get(&self, name: &[u8]) -> Option<Vec<u8>> {
        self.hash.get(name).map(<[u8]>::to_vec)
    }

    /// The remembered locations in the order printed by `hash`.
    pub fn entries(&self) -> impl Iterator<Item = (&Vec<u8>, &Vec<u8>)> {
        self.hash.ordered(256)
    }

    /// The apkg mount, if there is one.
    pub fn mount(&mut self) -> Option<&apkg::Mount> {
        if self.mount.is_none() {
            self.mount = Some(apkg::Mount::open_default(self.home.as_deref()));
        }
        self.mount.as_ref().and_then(Option::as_ref)
    }

    /// Finds `name` (which has no `/`) in `path`.
    pub fn find(&mut self, name: &[u8], path: &[u8]) -> Option<Vec<u8>> {
        self.lookup(name, path, true, false, true)
    }

    /// Finds `name` in `path` without the cache.
    pub fn search(&mut self, name: &[u8], path: &[u8]) -> Option<Vec<u8>> {
        self.lookup(name, path, false, false, true)
    }

    /// Lookups for execution remember the first regular file without
    /// execute permission. Try it only if no later executable exists, so
    /// execve can report the error. Never cache a denied candidate.
    pub(crate) fn lookup(
        &mut self,
        name: &[u8],
        path: &[u8],
        cache: bool,
        for_exec: bool,
        check_hash: bool,
    ) -> Option<Vec<u8>> {
        if cache && let Some(p) = self.hash.get(name) {
            if self.check_dot.contains(name) {
                let mut local = b"./".to_vec();
                local.extend_from_slice(name);
                if sys::is_executable(&local) {
                    *self.hits.entry(name.to_vec()).or_default() += 1;
                    self.hash.insert(name.to_vec(), local.clone());
                    self.check_dot.remove(name);
                    return Some(local);
                }
            }
            // Relative entries refer to a different file after cd.
            if (!check_hash && p.starts_with(b"/")) || sys::is_executable(p) {
                *self.hits.entry(name.to_vec()).or_default() += 1;
                return Some(p.to_vec());
            }
            self.remove(name);
        }
        let mut seen_dot = false;
        let mut denied = None;
        let mut found = None;
        for dir in path.split(|&b| b == b':') {
            if let Some(sub) = dir.strip_prefix(b"@/") {
                let mut query = sub.to_vec();
                if !query.is_empty() && !query.ends_with(b"/") {
                    query.push(b'/');
                }
                query.extend_from_slice(name);
                if let Some(p) = self.mount().and_then(|m| m.which(&query)) {
                    found = Some(p);
                    break;
                }
                continue;
            }
            // An empty entry is the current directory.
            let mut full = if dir.is_empty() {
                b".".to_vec()
            } else {
                dir.to_vec()
            };
            full.push(b'/');
            full.extend_from_slice(name);
            if sys::is_executable(&full) {
                found = Some(full);
                break;
            }
            seen_dot |= dir.is_empty() || trim_slashes(dir) == b".";
            if for_exec
                && denied.is_none()
                && oscall::fs::metadata(&full[..]).is_ok_and(|m| m.is_file())
            {
                denied = Some(full);
            }
        }
        if cache && let Some(p) = &found {
            if seen_dot {
                self.check_dot.insert(name.to_vec());
            }
            self.hash.insert(name.to_vec(), p.clone());
            self.hits.insert(name.to_vec(), 1);
        }
        found.or(denied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_distinguishes_unset_and_empty_paths() {
        let path = b"/bin::/opt/tools:/usr/bin:/bin";
        assert_eq!(startup(Some(path), false), None);
        assert_eq!(startup(Some(b""), false), None);
        assert_eq!(startup(None, false).as_deref(), Some(SYSTEM_PATH));
        assert_eq!(
            startup(Some(path), true).unwrap(),
            b"@/bin:@/sbin::/opt/tools"
        );
        assert_eq!(startup(None, true).as_deref(), Some(DEFAULT_PATH));
    }

    #[test]
    fn filter_replaces_system_dirs_in_place() {
        assert_eq!(
            filter(b"/home/u/bin:/usr/local/bin:/usr/bin:/bin:/opt/x/bin"),
            b"/home/u/bin:@/bin:@/sbin:/opt/x/bin"
        );
        assert_eq!(filter(b"/usr/bin/:/sbin"), b"@/bin:@/sbin");
    }

    #[test]
    fn filter_appends_when_absent() {
        assert_eq!(filter(b"/opt/bin"), b"/opt/bin:@/bin:@/sbin");
        assert_eq!(filter(b""), b"@/bin:@/sbin");
    }

    #[test]
    fn children_get_the_directories_back() {
        let orig = b"/home/u/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
        let sys = system_dirs_in(orig);
        assert_eq!(
            for_children(&filter(orig), &sys).unwrap(),
            b"/home/u/bin:/usr/local/bin:/usr/bin:/bin:/usr/local/sbin:/usr/sbin:/sbin"
        );
        // Started with none of them: the usual ones.
        assert_eq!(
            for_children(b"/x:@/bin:@/sbin", &[]).unwrap(),
            b"/x:/usr/local/bin:/usr/bin:/bin:/usr/local/sbin:/usr/sbin:/sbin"
        );
        // No repeats; empty entries (the current directory) kept.
        assert_eq!(
            for_children(b"/usr/bin::@/bin", &system_dirs_in(b"/usr/bin/")).unwrap(),
            b"/usr/bin:"
        );
        assert_eq!(for_children(b"/x:/y", &[]), None);
        // Filtering again gives the shell's PATH back.
        let child = for_children(&filter(orig), &sys).unwrap();
        assert_eq!(filter(&child), filter(orig));
    }

    #[test]
    fn filter_keeps_existing_entries() {
        assert_eq!(filter(b"@/bin:/usr/bin:/x"), b"@/bin:/x");
    }
}
