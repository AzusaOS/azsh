//! Shell variables: values (strings, indexed and associative arrays),
//! attributes (`export`, `readonly`, `-i`, `-l`, `-u`, `-n`...), and the
//! scopes `local` makes in functions.
//!
//! This is the storage layer: it knows nothing of arithmetic or of the
//! special variables (`$RANDOM`, `$LINENO`, `$PIPESTATUS`...), which
//! [`Shell`](crate::Shell) adds on top (see `src/params.rs`).
//!
//! # API for other parts of the shell
//!
//! Every name argument goes through namerefs (`declare -n`) first, except
//! for [`Vars::var`] and [`Vars::var_mut`], which see the variable itself.
//!
//! | What | Call |
//! |------|------|
//! | read a scalar (or element 0 of an array) | [`Vars::get`] |
//! | write a scalar (element 0 of an array) | [`Vars::set`] |
//! | read a whole array, in order | [`Vars::get_array`] |
//! | replace a variable by an indexed array | [`Vars::set_array`] |
//! | replace a variable by an associative array | [`Vars::set_assoc`] |
//! | read / write / unset one element | [`Vars::get_index`], [`Vars::set_index`], [`Vars::unset_index`] |
//! | associative elements | [`Vars::get_key`], [`Vars::set_key`], [`Vars::unset_key`] |
//! | the keys of an array | [`Vars::keys`] |
//! | append to an indexed array | [`Vars::push`] |
//!
//! Typical uses: `COMP_WORDS`/`COMPREPLY` (completion),
//! `BASH_REMATCH` (`[[ =~ ]]`), `mapfile`, `read -a`:
//!
//! ```
//! # use azsh::vars::Vars;
//! let mut v = Vars::default();
//! v.set_array(b"BASH_REMATCH", vec![b"ab".to_vec(), b"b".to_vec()]).unwrap();
//! assert_eq!(v.get(b"BASH_REMATCH"), Some(&b"ab"[..]));
//! assert_eq!(v.get_index(b"BASH_REMATCH", -1), Some(&b"b"[..]));
//! v.push(b"COMPREPLY", b"x".to_vec()).unwrap();
//! assert_eq!(v.get_array(b"COMPREPLY"), Some(vec![b"x".to_vec()]));
//! ```
//!
//! Assignments made through [`Shell::set_var`](crate::Shell::set_var)
//! (and the array helpers of `Shell`) also apply the integer and case
//! attributes; the calls here store values as given.

use std::collections::{BTreeMap, HashMap};

/// Resolve an index counted from the end. A negative result is before
/// the start of the array. Add one to the offset first so the largest
/// possible key can still be addressed with `-1`.
pub(crate) fn array_index(m: &BTreeMap<i64, Vec<u8>>, index: i64) -> i64 {
    match (index < 0, m.keys().next_back()) {
        (true, Some(last)) => last.saturating_add(index + 1),
        _ => index,
    }
}

/// An associative array. Iterates in bash's order (its hash table's), so
/// that `${!m[@]}` lists keys as bash does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Assoc {
    map: HashMap<Vec<u8>, (u64, Vec<u8>)>,
    seq: u64,
    /// A view of a shell table retains the source table's bucket count.
    table_buckets: Option<u32>,
}

/// bash's string hash (FNV-1, 32 bits), and its table size for
/// associative arrays.
fn bash_hash(s: &[u8]) -> u32 {
    let mut h: u32 = 2166136261;
    for &c in s {
        h = h.wrapping_mul(16777619);
        h ^= u32::from(c);
    }
    h
}
const ASSOC_BUCKETS: u32 = 1024;

impl Assoc {
    pub(crate) fn for_table(buckets: u32) -> Self {
        Self {
            table_buckets: Some(buckets),
            ..Self::default()
        }
    }

    /// Drop the members while retaining the table's iteration order.
    pub(crate) fn clear(&mut self) {
        self.map.clear();
        self.seq = 0;
    }

    /// The value of `key`.
    pub fn get(&self, key: &[u8]) -> Option<&[u8]> {
        self.map.get(key).map(|(_, v)| v.as_slice())
    }

    /// Sets `key`, keeping its place when it exists.
    pub fn insert(&mut self, key: Vec<u8>, value: Vec<u8>) {
        if let Some(e) = self.map.get_mut(&key) {
            e.1 = value;
            return;
        }
        self.seq += 1;
        self.map.insert(key, (self.seq, value));
    }

    /// Removes `key`. Returns whether it was there.
    pub fn remove(&mut self, key: &[u8]) -> bool {
        self.map.remove(key).is_some()
    }

    /// The number of elements.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// No elements.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// The elements, in bash's order.
    pub fn iter(&self) -> Vec<(&[u8], &[u8])> {
        self.ordered(self.table_buckets.unwrap_or(ASSOC_BUCKETS))
            .map(|(k, val)| (k.as_slice(), val.as_slice()))
            .collect()
    }

    /// The command hash table uses the same ordering but fewer buckets.
    pub(crate) fn ordered(&self, buckets: u32) -> impl Iterator<Item = (&Vec<u8>, &Vec<u8>)> {
        debug_assert!(buckets.is_power_of_two());
        let mut v: Vec<_> = self
            .map
            .iter()
            .map(|(k, (seq, val))| (bash_hash(k) & (buckets - 1), *seq, k, val))
            .collect();
        // By bucket; in a bucket, the newest first.
        v.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        v.into_iter().map(|(_, _, k, val)| (k, val))
    }
}

/// The value of a variable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    /// A string.
    Str(Vec<u8>),
    /// An indexed array, sparse: index to value.
    Indexed(BTreeMap<i64, Vec<u8>>),
    /// An associative array.
    Assoc(Assoc),
}

impl Value {
    /// The value as a scalar: the string, or element `0` of an array
    /// (key `"0"` of an associative one).
    pub fn scalar(&self) -> Option<&[u8]> {
        match self {
            Value::Str(s) => Some(s),
            Value::Indexed(m) => m.get(&0).map(Vec::as_slice),
            Value::Assoc(a) => a.get(b"0"),
        }
    }

    /// Every element, in order (a string is one element).
    pub fn values(&self) -> Vec<Vec<u8>> {
        match self {
            Value::Str(s) => vec![s.clone()],
            Value::Indexed(m) => m.values().cloned().collect(),
            Value::Assoc(a) => a.iter().into_iter().map(|(_, v)| v.to_vec()).collect(),
        }
    }

    /// Every key, in order (a string has key `0`).
    pub fn keys(&self) -> Vec<Vec<u8>> {
        match self {
            Value::Str(_) => vec![b"0".to_vec()],
            Value::Indexed(m) => m.keys().map(|k| k.to_string().into_bytes()).collect(),
            Value::Assoc(a) => a.iter().into_iter().map(|(k, _)| k.to_vec()).collect(),
        }
    }

    /// The number of elements.
    pub fn len(&self) -> usize {
        match self {
            Value::Str(_) => 1,
            Value::Indexed(m) => m.len(),
            Value::Assoc(a) => a.len(),
        }
    }

    /// No elements (an empty array).
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// One variable.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Var {
    /// The value; `None` for a variable declared without one
    /// (`export X`, `local X`).
    pub value: Option<Value>,
    /// Passed to the environment of commands.
    pub exported: bool,
    /// Cannot be changed or unset.
    pub readonly: bool,
    /// `-i`: assignments are evaluated arithmetically.
    pub integer: bool,
    /// `-l`: assignments are lowercased.
    pub lower: bool,
    /// `-u`: assignments are uppercased.
    pub upper: bool,
    /// `-c`: assignments are capitalized (first character upper, the
    /// rest lower).
    pub cap: bool,
    /// `-n`: a reference to the variable named by its value.
    pub nameref: bool,
    /// `-t`: kept for `declare -p`, otherwise ignored.
    pub trace: bool,
    /// A special variable (`RANDOM`, `SECONDS`...) whose value the shell
    /// computes; loses its meaning when unset.
    pub dynamic: bool,
    /// An array declared without a value (`declare -a e`) and not
    /// assigned since: `declare -p` shows it without `=()`.
    pub empty_decl: bool,
}

impl Var {
    /// The scalar value: the string, or element 0 of an array.
    pub fn scalar(&self) -> Option<&[u8]> {
        self.value.as_ref().and_then(Value::scalar)
    }

    /// An indexed array.
    pub fn is_indexed(&self) -> bool {
        matches!(self.value, Some(Value::Indexed(_)))
    }

    /// An associative array.
    pub fn is_assoc(&self) -> bool {
        matches!(self.value, Some(Value::Assoc(_)))
    }

    /// The attribute letters, in bash's order (`declare -p`, `${v@a}`).
    pub fn flags(&self) -> String {
        let mut s = String::new();
        for (on, c) in [
            (self.is_indexed(), 'a'),
            (self.is_assoc(), 'A'),
            (self.integer, 'i'),
            (self.nameref, 'n'),
            (self.readonly, 'r'),
            (self.trace, 't'),
            (self.exported, 'x'),
            (self.lower, 'l'),
            (self.upper, 'u'),
            (self.cap, 'c'),
        ] {
            if on {
                s.push(c);
            }
        }
        s
    }
}

/// Why a variable could not be changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadOnly;

/// Why an array element could not be changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VarError {
    /// The variable is read-only.
    ReadOnly,
    /// A negative index before the first element.
    BadSubscript,
}

impl From<ReadOnly> for VarError {
    fn from(_: ReadOnly) -> Self {
        VarError::ReadOnly
    }
}

/// The variables of a shell.
#[derive(Debug, Default)]
pub struct Vars {
    map: HashMap<Vec<u8>, Var>,
    /// One per function call that used `local`: what each local hid.
    scopes: Vec<HashMap<Vec<u8>, Option<Var>>>,
}

/// How deep namerefs are followed.
pub(crate) const NAMEREF_DEPTH: usize = 8;

/// Splits `name[sub]` into its parts.
pub fn split_subscript(name: &[u8]) -> Option<(&[u8], &[u8])> {
    let open = name.iter().position(|&b| b == b'[')?;
    if name.last() != Some(&b']') || open == 0 {
        return None;
    }
    Some((&name[..open], &name[open + 1..name.len() - 1]))
}

impl Vars {
    /// Variables from an environment: all exported.
    pub fn from_env(env: impl IntoIterator<Item = (Vec<u8>, Vec<u8>)>) -> Self {
        let mut v = Vars::default();
        for (k, val) in env {
            v.map.insert(
                k,
                Var {
                    value: Some(Value::Str(val)),
                    exported: true,
                    ..Var::default()
                },
            );
        }
        v
    }

    /// The name `name` refers to, following namerefs. The result may be
    /// an array element (`a[1]`) when a nameref points at one.
    pub fn resolve<'a>(&'a self, name: &'a [u8]) -> &'a [u8] {
        self.resolve_ref(name).0
    }

    /// Return the target and the last nameref on the way to it. A
    /// declaration with `+n` clears the latter after assigning the former.
    pub(crate) fn resolve_ref<'a>(&'a self, name: &'a [u8]) -> (&'a [u8], Option<&'a [u8]>) {
        let mut n = name;
        let mut last = None;
        for _ in 0..NAMEREF_DEPTH {
            let Some(var) = self.map.get(n).filter(|v| v.nameref) else {
                break;
            };
            last = Some(n);
            match var.scalar() {
                Some(t) if !t.is_empty() && t != n => n = t,
                _ => break,
            }
        }
        (n, last)
    }

    /// A local `declare -n x=x` can read and write the global x, even
    /// if a caller also has a local x.
    pub(crate) fn local_self_ref(&self, name: &[u8]) -> bool {
        self.map
            .get(name)
            .is_some_and(|v| v.nameref && v.scalar() == Some(name))
            && self.is_shadowed(name)
    }

    pub(crate) fn global_var(&self, name: &[u8]) -> Option<&Var> {
        self.scopes
            .iter()
            .find_map(|scope| scope.get(name))
            .map_or_else(|| self.var(name), Option::as_ref)
    }

    /// Shadowed bindings along a global declaration's nameref chain.
    /// Resolve the entire chain in the global scope before exposing it.
    pub(crate) fn global_targets<'a>(&'a self, mut name: &'a [u8], follow: bool) -> Vec<Vec<u8>> {
        let mut names = Vec::new();
        for _ in 0..=NAMEREF_DEPTH {
            if self.is_shadowed(name) {
                if names.iter().any(|n| n == name) {
                    break;
                }
                names.push(name.to_vec());
            }
            let Some(target) = self
                .global_var(name)
                .filter(|v| follow && v.nameref)
                .and_then(Var::scalar)
                .filter(|target| !target.is_empty() && *target != name)
            else {
                break;
            };
            if let Some((base, _)) = split_subscript(target) {
                if self.is_shadowed(base) && !names.iter().any(|n| n == base) {
                    names.push(base.to_vec());
                }
                break;
            }
            name = target;
        }
        names
    }

    /// Exchange the visible and global bindings while performing a
    /// global assignment. A second exchange restores the local.
    pub(crate) fn swap_global(&mut self, name: &[u8]) {
        if let Some(slot) = self.scopes.iter_mut().find_map(|scope| scope.get_mut(name)) {
            let current = self.map.remove(name);
            if let Some(var) = std::mem::replace(slot, current) {
                self.map.insert(name.to_vec(), var);
            }
        }
    }

    /// Whether the namerefs from `name` go round in a circle (`declare
    /// -n a=b b=a`).
    pub fn is_circular(&self, name: &[u8]) -> bool {
        let n = self.resolve(name);
        self.map
            .get(n)
            .is_some_and(|v| v.nameref && v.scalar().is_some_and(|t| !t.is_empty()))
    }

    /// The value of `name` as a scalar (element 0 of an array), if set.
    pub fn get(&self, name: &[u8]) -> Option<&[u8]> {
        let n = self.resolve(name);
        if let Some((base, sub)) = split_subscript(n) {
            return self.get_elem_text(base, sub);
        }
        self.map.get(n).and_then(Var::scalar)
    }

    /// An element named by subscript text (`1`, `-1`, a key).
    fn get_elem_text(&self, base: &[u8], sub: &[u8]) -> Option<&[u8]> {
        let v = self.map.get(base)?;
        match v.value.as_ref()? {
            Value::Assoc(a) => a.get(sub),
            _ => {
                let i = std::str::from_utf8(sub).ok()?.trim().parse().ok()?;
                self.get_index(base, i)
            }
        }
    }

    /// The variable itself (no nameref resolution).
    pub fn var(&self, name: &[u8]) -> Option<&Var> {
        self.map.get(name)
    }

    /// The variable itself, to change (no nameref resolution).
    pub fn var_mut(&mut self, name: &[u8]) -> Option<&mut Var> {
        self.map.get_mut(name)
    }

    /// The variable, created unset if needed (no nameref resolution).
    pub fn entry(&mut self, name: &[u8]) -> &mut Var {
        self.map.entry(name.to_vec()).or_default()
    }

    /// Whether `name` (after namerefs) exists, set or not.
    pub fn exists(&self, name: &[u8]) -> bool {
        self.map.contains_key(self.resolve(name))
    }

    /// Sets `name` to a string, keeping its flags. On an array, sets
    /// element 0 (key `"0"`).
    pub fn set(&mut self, name: &[u8], value: impl Into<Vec<u8>>) -> Result<(), ReadOnly> {
        let n = self.resolve(name).to_vec();
        if let Some((base, sub)) = split_subscript(&n) {
            let (base, sub) = (base.to_vec(), sub.to_vec());
            let r = if self.map.get(&base[..]).is_some_and(Var::is_assoc) {
                self.set_key(&base, sub, value.into())
            } else {
                let i = std::str::from_utf8(&sub)
                    .ok()
                    .and_then(|s| s.trim().parse().ok())
                    .unwrap_or(0);
                self.set_index(&base, i, value.into())
            };
            return r.map_err(|_| ReadOnly);
        }
        let v = self.map.entry(n).or_default();
        if v.readonly {
            return Err(ReadOnly);
        }
        v.empty_decl = false;
        let value = value.into();
        match &mut v.value {
            Some(Value::Indexed(m)) => {
                m.insert(0, value);
            }
            Some(Value::Assoc(a)) => a.insert(b"0".to_vec(), value),
            other => *other = Some(Value::Str(value)),
        }
        Ok(())
    }

    /// Replaces the value of `name` (after namerefs) entirely.
    pub fn set_value(&mut self, name: &[u8], value: Value) -> Result<(), ReadOnly> {
        let n = self.resolve(name).to_vec();
        let v = self.map.entry(n).or_default();
        if v.readonly {
            return Err(ReadOnly);
        }
        v.empty_decl = false;
        v.value = Some(value);
        Ok(())
    }

    /// The whole value of `name` (after namerefs).
    pub fn value(&self, name: &[u8]) -> Option<&Value> {
        self.map.get(self.resolve(name))?.value.as_ref()
    }

    /// Every element of `name` in order: the values of an array, or the
    /// one value of a string. `None` when unset.
    pub fn get_array(&self, name: &[u8]) -> Option<Vec<Vec<u8>>> {
        self.value(name).map(Value::values)
    }

    /// Makes `name` an indexed array of `values`, from index 0.
    pub fn set_array(&mut self, name: &[u8], values: Vec<Vec<u8>>) -> Result<(), ReadOnly> {
        let m = values
            .into_iter()
            .enumerate()
            .map(|(i, v)| (i as i64, v))
            .collect();
        self.set_value(name, Value::Indexed(m))
    }

    /// Makes `name` an associative array of `pairs`.
    pub fn set_assoc(
        &mut self,
        name: &[u8],
        pairs: Vec<(Vec<u8>, Vec<u8>)>,
    ) -> Result<(), ReadOnly> {
        let mut a = Assoc::default();
        for (k, v) in pairs {
            a.insert(k, v);
        }
        self.set_value(name, Value::Assoc(a))
    }

    /// The keys of `name`: indices of an indexed array, keys of an
    /// associative one, `0` for a string. Empty when unset.
    pub fn keys(&self, name: &[u8]) -> Vec<Vec<u8>> {
        self.value(name).map(Value::keys).unwrap_or_default()
    }

    /// Element `index` of an indexed array (negative: from the end). A
    /// string is element 0.
    pub fn get_index(&self, name: &[u8], index: i64) -> Option<&[u8]> {
        match self.value(name)? {
            Value::Str(s) => (index == 0 || index == -1).then_some(s.as_slice()),
            Value::Indexed(m) => m.get(&array_index(m, index)).map(Vec::as_slice),
            Value::Assoc(a) => a.get(index.to_string().as_bytes()),
        }
    }

    /// Sets element `index` (negative: from the end), making `name` an
    /// indexed array if it was a string or unset.
    pub fn set_index(&mut self, name: &[u8], index: i64, value: Vec<u8>) -> Result<(), VarError> {
        let n = self.resolve(name).to_vec();
        let v = self.map.entry(n).or_default();
        if v.readonly {
            return Err(VarError::ReadOnly);
        }
        v.empty_decl = false;
        let m = match &mut v.value {
            Some(Value::Indexed(m)) => m,
            Some(Value::Assoc(a)) => {
                a.insert(index.to_string().into_bytes(), value);
                return Ok(());
            }
            other => {
                let mut m = BTreeMap::new();
                if let Some(Value::Str(s)) = other.take() {
                    m.insert(0, s);
                }
                *other = Some(Value::Indexed(m));
                match other {
                    Some(Value::Indexed(m)) => m,
                    _ => unreachable!(),
                }
            }
        };
        let i = array_index(m, index);
        if i < 0 {
            return Err(VarError::BadSubscript);
        }
        m.insert(i, value);
        Ok(())
    }

    /// Appends to an indexed array (after its highest index).
    pub fn push(&mut self, name: &[u8], value: Vec<u8>) -> Result<(), VarError> {
        let next = match self.value(name) {
            Some(Value::Indexed(m)) => m
                .keys()
                .next_back()
                .map_or(Some(0), |k| k.checked_add(1))
                .ok_or(VarError::BadSubscript)?,
            Some(Value::Str(_)) => 1,
            _ => 0,
        };
        self.set_index(name, next, value)
    }

    /// Unsets element `index` (negative: from the end).
    pub fn unset_index(&mut self, name: &[u8], index: i64) -> Result<(), VarError> {
        let n = self.resolve(name).to_vec();
        let Some(v) = self.map.get_mut(&n) else {
            return Ok(());
        };
        if v.readonly {
            return Err(VarError::ReadOnly);
        }
        match &mut v.value {
            Some(Value::Indexed(m)) => {
                let i = array_index(m, index);
                if i < 0 {
                    return Err(VarError::BadSubscript);
                }
                m.remove(&i);
            }
            Some(Value::Assoc(a)) => {
                a.remove(index.to_string().as_bytes());
            }
            Some(Value::Str(_)) if index == 0 || index == -1 => {
                v.value = None;
                self.map.remove(&n);
            }
            _ => {}
        }
        Ok(())
    }

    /// The value of `key` in an associative array.
    pub fn get_key(&self, name: &[u8], key: &[u8]) -> Option<&[u8]> {
        match self.value(name)? {
            Value::Assoc(a) => a.get(key),
            _ => None,
        }
    }

    /// Sets `key` in an associative array (made one if it is unset).
    pub fn set_key(&mut self, name: &[u8], key: Vec<u8>, value: Vec<u8>) -> Result<(), VarError> {
        let n = self.resolve(name).to_vec();
        let v = self.map.entry(n).or_default();
        if v.readonly {
            return Err(VarError::ReadOnly);
        }
        v.empty_decl = false;
        match &mut v.value {
            Some(Value::Assoc(a)) => a.insert(key, value),
            other => {
                let mut a = Assoc::default();
                a.insert(key, value);
                *other = Some(Value::Assoc(a));
            }
        }
        Ok(())
    }

    /// Removes `key` from an associative array.
    pub fn unset_key(&mut self, name: &[u8], key: &[u8]) -> Result<(), VarError> {
        let n = self.resolve(name).to_vec();
        if let Some(v) = self.map.get_mut(&n) {
            if v.readonly {
                return Err(VarError::ReadOnly);
            }
            if let Some(Value::Assoc(a)) = &mut v.value {
                a.remove(key);
            }
        }
        Ok(())
    }

    /// Unsets `name` (after namerefs).
    pub fn unset(&mut self, name: &[u8]) -> Result<(), ReadOnly> {
        let n = self.resolve(name).to_vec();
        if let Some((base, sub)) = split_subscript(&n) {
            let (base, sub) = (base.to_vec(), sub.to_vec());
            let r = if self.map.get(&base).is_some_and(Var::is_assoc) {
                self.unset_key(&base, &sub)
            } else {
                match std::str::from_utf8(&sub)
                    .ok()
                    .and_then(|s| s.trim().parse().ok())
                {
                    Some(i) => self.unset_index(&base, i),
                    None => Ok(()),
                }
            };
            return r.map_err(|_| ReadOnly);
        }
        self.unset_raw(&n)
    }

    /// Bash discards transient OPTARG and coprocess PID bindings
    /// themselves, even if they are readonly or a nameref.
    pub(crate) fn remove_transient(&mut self, name: &[u8]) {
        self.map.remove(name);
    }

    /// Unsets `name` itself, even if it is a nameref (`unset -n`).
    pub fn unset_raw(&mut self, name: &[u8]) -> Result<(), ReadOnly> {
        if self.map.get(name).is_some_and(|v| v.readonly) {
            return Err(ReadOnly);
        }
        self.map.remove(name);
        Ok(())
    }

    /// Marks `name` exported (creating it unset if needed).
    pub fn export(&mut self, name: &[u8], on: bool) {
        let n = self.resolve(name).to_vec();
        self.map.entry(n).or_default().exported = on;
    }

    /// Marks `name` read-only.
    pub fn set_readonly(&mut self, name: &[u8]) {
        let n = self.resolve(name).to_vec();
        self.map.entry(n).or_default().readonly = true;
    }

    /// Every variable, unsorted.
    pub fn iter(&self) -> impl Iterator<Item = (&Vec<u8>, &Var)> {
        self.map.iter()
    }

    /// The environment for a command: `NAME=value\0` for every exported
    /// variable that has a string value (arrays are not exported).
    pub fn environ(&self) -> Vec<Vec<u8>> {
        let mut out: Vec<Vec<u8>> = self
            .map
            .iter()
            .filter_map(|(k, v)| {
                // An unset or unexported local can hide a variable from
                // shell expansion while its exported outer value still
                // belongs to the environment of child processes.
                let v = std::iter::once(v)
                    .chain(self.scopes.iter().rev().filter_map(|s| s.get(k)?.as_ref()))
                    .find(|v| v.exported && v.value.is_some())?;
                let Some(Value::Str(val)) = &v.value else {
                    return None;
                };
                let mut e = Vec::with_capacity(k.len() + val.len() + 2);
                e.extend_from_slice(k);
                e.push(b'=');
                e.extend_from_slice(val);
                e.push(0);
                Some(e)
            })
            .collect();
        out.sort();
        out
    }

    /// Enters a function call.
    pub fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    /// Leaves a function call, restoring what its locals hid.
    pub fn pop_scope(&mut self) {
        if let Some(scope) = self.scopes.pop() {
            for (k, old) in scope {
                match old {
                    Some(v) => {
                        self.map.insert(k, v);
                    }
                    None => {
                        self.map.remove(&k);
                    }
                }
            }
        }
    }

    /// Whether a local of some function call hides the global `name`.
    pub fn is_shadowed(&self, name: &[u8]) -> bool {
        self.scopes.iter().any(|s| s.contains_key(name))
    }

    /// The names local to the current function, unsorted.
    pub fn locals(&self) -> Vec<Vec<u8>> {
        self.scopes
            .last()
            .map_or_else(Vec::new, |s| s.keys().cloned().collect())
    }

    /// Whether `name` is local to the current function.
    pub fn is_local(&self, name: &[u8]) -> bool {
        self.scopes.last().is_some_and(|s| s.contains_key(name))
    }

    /// Makes `name` local to the current function. Returns `false` outside
    /// of one. A name already local keeps its value.
    pub fn make_local(&mut self, name: &[u8]) -> bool {
        self.make_local_with(name, false)
    }

    /// Adopt a prefix assignment as a local. Its value is already in
    /// the map, so only the caller's hidden binding needs recording.
    pub(crate) fn localize_prefix(&mut self, name: &[u8], caller: Option<Var>) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.entry(name.to_vec()).or_insert(caller);
        }
    }

    /// [`Vars::make_local`]; with `inherit` (`shopt localvar_inherit`)
    /// the local starts with the value and attributes of what it hides,
    /// except the nameref attribute.
    pub fn make_local_with(&mut self, name: &[u8], inherit: bool) -> bool {
        let Some(scope) = self.scopes.last_mut() else {
            return false;
        };
        if scope.contains_key(name) {
            return true;
        }
        let old = self.map.get(name).cloned();
        scope.insert(name.to_vec(), old.clone());
        let new = match old {
            Some(v) if inherit => Var {
                readonly: false,
                nameref: false,
                ..v
            },
            // A local starts unset, but keeps the export flag of what it
            // hides.
            old => Var {
                exported: old.is_some_and(|v| v.exported),
                ..Var::default()
            },
        };
        self.map.insert(name.to_vec(), new);
        true
    }

    /// `unset name` with bash's dynamic scoping: a local of the current
    /// function stays local (and unset), while a local of a calling
    /// function is removed, which shows the variable it hid, unless
    /// `localvar_unset` (then it is unset like a local of the current
    /// function).
    pub fn unset_scoped(&mut self, name: &[u8], localvar_unset: bool) -> Result<(), ReadOnly> {
        if self.map.get(name).is_some_and(|v| v.readonly) {
            return Err(ReadOnly);
        }
        let current = self.scopes.len().wrapping_sub(1);
        let owner = self.scopes.iter().rposition(|s| s.contains_key(name));
        match owner {
            Some(i) if i != current && !localvar_unset => {
                match self.scopes[i].remove(name).flatten() {
                    Some(v) => self.map.insert(name.to_vec(), v),
                    None => self.map.remove(name),
                };
            }
            Some(_) => {
                // The local remains declared, with no value or attributes.
                self.map.insert(name.to_vec(), Var::default());
            }
            None => {
                self.map.remove(name);
            }
        }
        Ok(())
    }

    /// Runs `f` on the global `name` (`declare -g`): the value outside
    /// of every function, even when a local hides it. `None` is unset.
    pub fn with_global<R>(&mut self, name: &[u8], f: impl FnOnce(&mut Option<Var>) -> R) -> R {
        for scope in &mut self.scopes {
            if let Some(slot) = scope.get_mut(name) {
                return f(slot);
            }
        }
        let mut slot = self.map.remove(name);
        let r = f(&mut slot);
        if let Some(v) = slot {
            self.map.insert(name.to_vec(), v);
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locals_restore() {
        let mut v = Vars::default();
        v.set(b"x", "1").unwrap();
        v.push_scope();
        assert!(v.make_local(b"x"));
        v.set(b"x", "2").unwrap();
        v.make_local(b"y");
        v.set(b"y", "3").unwrap();
        assert_eq!(v.get(b"x"), Some(&b"2"[..]));
        v.pop_scope();
        assert_eq!(v.get(b"x"), Some(&b"1"[..]));
        assert_eq!(v.get(b"y"), None);
    }

    #[test]
    fn environ_only_exported() {
        let mut v = Vars::from_env([(b"A".to_vec(), b"1".to_vec())]);
        v.set(b"B", "2").unwrap();
        assert_eq!(v.environ(), vec![b"A=1\0".to_vec()]);
        v.set_readonly(b"A");
        assert_eq!(v.set(b"A", "x"), Err(ReadOnly));
    }

    #[test]
    fn arrays() {
        let mut v = Vars::default();
        v.set_array(b"a", vec![b"x".to_vec(), b"y".to_vec()])
            .unwrap();
        v.set_index(b"a", 5, b"z".to_vec()).unwrap();
        assert_eq!(
            v.keys(b"a"),
            vec![b"0".to_vec(), b"1".to_vec(), b"5".to_vec()]
        );
        assert_eq!(v.get_index(b"a", -1), Some(&b"z"[..]));
        assert_eq!(v.get(b"a"), Some(&b"x"[..]));
        v.unset_index(b"a", 0).unwrap();
        assert_eq!(v.get(b"a"), None);
        assert_eq!(
            v.set_index(b"a", -10, b"q".to_vec()),
            Err(VarError::BadSubscript)
        );
        v.push(b"a", b"w".to_vec()).unwrap();
        assert_eq!(v.get_index(b"a", 6), Some(&b"w"[..]));
    }

    #[test]
    fn maximum_array_index() {
        let mut v = Vars::default();
        v.set_index(b"a", 0, b"first".to_vec()).unwrap();
        v.set_index(b"a", i64::MAX, b"last".to_vec()).unwrap();
        assert_eq!(v.get_index(b"a", -1), Some(&b"last"[..]));
        assert_eq!(v.get_index(b"a", i64::MIN), Some(&b"first"[..]));
        assert_eq!(v.push(b"a", b"extra".to_vec()), Err(VarError::BadSubscript));
        v.set_index(b"a", -1, b"changed".to_vec()).unwrap();
        assert_eq!(v.get_index(b"a", i64::MAX), Some(&b"changed"[..]));
        v.unset_index(b"a", -1).unwrap();
        assert_eq!(v.get_index(b"a", 0), Some(&b"first"[..]));
    }

    #[test]
    fn assoc_order_is_bash_order() {
        let mut v = Vars::default();
        for k in ["a", "b", "zz", "hello", "k1", "k2", "k10", "x y"] {
            v.set_key(b"m", k.as_bytes().to_vec(), b"1".to_vec())
                .unwrap();
        }
        let keys: Vec<String> = v
            .keys(b"m")
            .into_iter()
            .map(|k| String::from_utf8(k).unwrap())
            .collect();
        assert_eq!(keys, ["hello", "b", "a", "zz", "k1", "k2", "x y", "k10"]);
    }

    #[test]
    fn namerefs() {
        let mut v = Vars::default();
        v.set(b"target", "1").unwrap();
        let r = v.entry(b"ref");
        r.nameref = true;
        r.value = Some(Value::Str(b"target".to_vec()));
        assert_eq!(v.get(b"ref"), Some(&b"1"[..]));
        v.set(b"ref", "2").unwrap();
        assert_eq!(v.get(b"target"), Some(&b"2"[..]));
        v.set_array(b"arr", vec![b"p".to_vec(), b"q".to_vec()])
            .unwrap();
        v.entry(b"ref").value = Some(Value::Str(b"arr[1]".to_vec()));
        assert_eq!(v.get(b"ref"), Some(&b"q"[..]));
    }

    #[test]
    fn global_through_locals() {
        let mut v = Vars::default();
        v.set(b"g", "outer").unwrap();
        v.push_scope();
        v.make_local(b"g");
        v.set(b"g", "inner").unwrap();
        v.with_global(b"g", |slot| {
            slot.get_or_insert_default().value = Some(Value::Str(b"new".to_vec()))
        });
        assert_eq!(v.get(b"g"), Some(&b"inner"[..]));
        v.pop_scope();
        assert_eq!(v.get(b"g"), Some(&b"new"[..]));
    }
}
