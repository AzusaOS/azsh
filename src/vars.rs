//! Shell variables: values, the export flag, read-only, and the scopes
//! `local` makes in functions.

use std::collections::HashMap;

/// One variable.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Var {
    /// The value; `None` for a variable declared without one
    /// (`export X`, `local X`).
    pub value: Option<Vec<u8>>,
    /// Passed to the environment of commands.
    pub exported: bool,
    /// Cannot be changed or unset.
    pub readonly: bool,
}

/// Why a variable could not be changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadOnly;

/// The variables of a shell.
#[derive(Debug, Default)]
pub struct Vars {
    map: HashMap<Vec<u8>, Var>,
    /// One per function call that used `local`: what each local hid.
    scopes: Vec<HashMap<Vec<u8>, Option<Var>>>,
}

impl Vars {
    /// Variables from an environment: all exported.
    pub fn from_env(env: impl IntoIterator<Item = (Vec<u8>, Vec<u8>)>) -> Self {
        let mut v = Vars::default();
        for (k, val) in env {
            v.map.insert(
                k,
                Var {
                    value: Some(val),
                    exported: true,
                    readonly: false,
                },
            );
        }
        v
    }

    /// The value of `name`, if set.
    pub fn get(&self, name: &[u8]) -> Option<&[u8]> {
        self.map.get(name).and_then(|v| v.value.as_deref())
    }

    /// The variable itself.
    pub fn var(&self, name: &[u8]) -> Option<&Var> {
        self.map.get(name)
    }

    /// Sets `name`, keeping its flags.
    pub fn set(&mut self, name: &[u8], value: impl Into<Vec<u8>>) -> Result<(), ReadOnly> {
        let v = self.map.entry(name.to_vec()).or_default();
        if v.readonly {
            return Err(ReadOnly);
        }
        v.value = Some(value.into());
        Ok(())
    }

    /// Unsets `name`.
    pub fn unset(&mut self, name: &[u8]) -> Result<(), ReadOnly> {
        if self.map.get(name).is_some_and(|v| v.readonly) {
            return Err(ReadOnly);
        }
        self.map.remove(name);
        Ok(())
    }

    /// Marks `name` exported (creating it unset if needed).
    pub fn export(&mut self, name: &[u8], on: bool) {
        self.map.entry(name.to_vec()).or_default().exported = on;
    }

    /// Marks `name` read-only.
    pub fn set_readonly(&mut self, name: &[u8]) {
        self.map.entry(name.to_vec()).or_default().readonly = true;
    }

    /// Every variable, unsorted.
    pub fn iter(&self) -> impl Iterator<Item = (&Vec<u8>, &Var)> {
        self.map.iter()
    }

    /// The environment for a command: `NAME=value\0` for every exported
    /// variable that has a value.
    pub fn environ(&self) -> Vec<Vec<u8>> {
        let mut out: Vec<Vec<u8>> = self
            .map
            .iter()
            .filter(|(_, v)| v.exported)
            .filter_map(|(k, v)| {
                let val = v.value.as_ref()?;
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

    /// Makes `name` local to the current function. Returns `false` outside
    /// of one.
    pub fn make_local(&mut self, name: &[u8]) -> bool {
        let Some(scope) = self.scopes.last_mut() else {
            return false;
        };
        if !scope.contains_key(name) {
            let old = self.map.get(name).cloned();
            scope.insert(name.to_vec(), old);
        }
        // A local starts unset, but keeps the export flag of what it hides.
        let exported = self.map.get(name).is_some_and(|v| v.exported);
        self.map.insert(
            name.to_vec(),
            Var {
                value: None,
                exported,
                readonly: false,
            },
        );
        true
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
}
