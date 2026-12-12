//! `PATH`: the system directories azsh takes out of it, the `@/bin` and
//! `@/sbin` entries it puts in their place, and command lookup.
//!
//! On start, azsh removes the host's own binary directories (`/bin`,
//! `/usr/bin`, `/usr/local/sbin`...) from `PATH` and puts `@/bin:@/sbin`
//! where the first of them was. An `@/<dir>` entry is not a directory: a
//! command `foo` is looked up there by asking the apkg daemon which
//! package provides `<dir>/foo` (see [`crate::apkg`]), and runs from
//! `/pkg/main/<package>/<dir>/foo`.

use std::collections::HashMap;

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

/// The `PATH` used when none is set.
pub const DEFAULT_PATH: &[u8] = b"@/bin:@/sbin";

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

/// Looks commands up in `PATH` and remembers what it found, as bash's
/// `hash` does.
#[derive(Debug, Default)]
pub struct Resolver {
    hash: HashMap<Vec<u8>, Vec<u8>>,
    /// How many times each remembered location was used (`hash`).
    hits: HashMap<Vec<u8>, u32>,
    /// The apkg mount, opened on first use; `Some(None)` once that failed.
    mount: Option<Option<apkg::Mount>>,
    /// `$HOME` when the mount was looked for, for `~/pkg/main`.
    pub home: Option<Vec<u8>>,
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
        self.hash.clear();
        self.hits.clear();
    }

    /// Remembers `path` for `name` (`hash -p`).
    pub fn insert(&mut self, name: &[u8], path: &[u8]) {
        self.hash.insert(name.to_vec(), path.to_vec());
        self.hits.insert(name.to_vec(), 0);
    }

    /// How many times the remembered location of `name` was used.
    pub fn hits(&self, name: &[u8]) -> u32 {
        self.hits.get(name).copied().unwrap_or(0)
    }

    /// Sets the use count of `name` (`hash name` starts it at 0).
    pub fn set_hits(&mut self, name: &[u8], n: u32) {
        if self.hash.contains_key(name) {
            self.hits.insert(name.to_vec(), n);
        }
    }

    /// Forgets `name` (`hash -d`). Returns whether it was remembered.
    pub fn remove(&mut self, name: &[u8]) -> bool {
        self.hits.remove(name);
        self.hash.remove(name).is_some()
    }

    /// The remembered location of `name`.
    pub fn get(&self, name: &[u8]) -> Option<Vec<u8>> {
        self.hash.get(name).cloned()
    }

    /// The remembered locations.
    pub fn entries(&self) -> impl Iterator<Item = (&Vec<u8>, &Vec<u8>)> {
        self.hash.iter()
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
        if let Some(p) = self.hash.get(name) {
            if sys::is_executable(p) {
                *self.hits.entry(name.to_vec()).or_default() += 1;
                return Some(p.clone());
            }
            self.hash.remove(name);
        }
        let found = self.search(name, path)?;
        self.hash.insert(name.to_vec(), found.clone());
        self.hits.insert(name.to_vec(), 1);
        Some(found)
    }

    /// Finds `name` in `path` without the cache.
    pub fn search(&mut self, name: &[u8], path: &[u8]) -> Option<Vec<u8>> {
        for dir in path.split(|&b| b == b':') {
            if let Some(sub) = dir.strip_prefix(b"@/") {
                let mut query = sub.to_vec();
                if !query.is_empty() && !query.ends_with(b"/") {
                    query.push(b'/');
                }
                query.extend_from_slice(name);
                if let Some(found) = self.mount().and_then(|m| m.which(&query)) {
                    return Some(found);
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
                return Some(full);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn filter_keeps_existing_entries() {
        assert_eq!(filter(b"@/bin:/usr/bin:/x"), b"@/bin:/x");
    }
}
