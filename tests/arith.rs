//! Direct checks of the arithmetic API. The shell contexts and full
//! diagnostic corpus are covered by tests/compat/arith*.sh.

use azsh::arith::{Env, Error, Subscript, eval};
use std::collections::HashMap;

#[derive(Default)]
struct Vars {
    values: HashMap<Vec<u8>, Vec<u8>>,
    array: HashMap<i64, i64>,
    depth: usize,
}

impl Env for Vars {
    fn depth(&mut self) -> &mut usize {
        &mut self.depth
    }

    fn get(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        self.values.get(name).cloned()
    }

    fn set(&mut self, name: &[u8], value: i64) -> Result<(), Error> {
        self.values
            .insert(name.to_vec(), value.to_string().into_bytes());
        Ok(())
    }

    fn subscript(&mut self, _: &[u8], sub: &[u8], _: bool) -> Result<Subscript, Error> {
        Ok(Subscript::Index(sub.to_vec()))
    }

    fn get_index(&mut self, _: &[u8], index: i64) -> Result<Option<Vec<u8>>, Error> {
        Ok(self.array.get(&index).map(|v| v.to_string().into_bytes()))
    }

    fn set_elem(
        &mut self,
        _: &[u8],
        _: &[u8],
        index: Option<i64>,
        value: i64,
    ) -> Result<(), Error> {
        self.array.insert(index.unwrap(), value);
        Ok(())
    }
}

#[test]
fn assignment_order_and_skipped_branches() {
    let mut vars = Vars::default();
    assert_eq!(eval(b"i=0, a[i++] = ++i, i", &mut vars), Ok(2));
    assert_eq!(vars.array.get(&1), Some(&1));
    assert_eq!(eval(b"i=1, a[i++] += i, i", &mut vars), Ok(2));
    assert_eq!(vars.array.get(&1), Some(&3));
    assert_eq!(eval(b"1 || a[i++] / 0", &mut vars), Ok(1));
    assert_eq!(eval(b"0 ? a[i++] = 10 : i", &mut vars), Ok(2));
    assert!(eval(b"0 && (i++, 2#2)", &mut vars).is_err());
    assert_eq!(eval(b"i", &mut vars), Ok(2));
}

#[test]
fn division_errors_distinguish_compound_assignment() {
    let mut vars = Vars::default();
    for (expr, token) in [
        ("x / (0)", "(0)"),
        ("x /= (0)", ")"),
        ("x % 0, 5", "0, 5"),
        ("x %= 0, 5", ", 5"),
    ] {
        vars.set(b"x", 4).unwrap();
        let err = eval(expr.as_bytes(), &mut vars).unwrap_err();
        assert_eq!(
            err.msg,
            format!("division by 0 (error token is \"{token}\")")
        );
        assert_eq!(eval(b"x", &mut vars), Ok(4));
    }
}

#[test]
fn nested_error_restores_depth_and_keeps_prior_writes() {
    let mut vars = Vars::default();
    vars.values.insert(b"v".to_vec(), b"i=2, 1/0".to_vec());
    let err = eval(b"a[v] + 1", &mut vars).unwrap_err();
    assert_eq!(err.expr.as_deref(), Some(&b"i=2, 1/0"[..]));
    assert!(err.discard);
    assert_eq!(vars.depth, 0);
    assert_eq!(eval(b"i", &mut vars), Ok(2));
    assert!(!eval(b"v", &mut vars).unwrap_err().discard);
}

#[test]
fn nesting_is_independent_of_rust_stack_size() {
    let mut vars = Vars::default();
    vars.values.insert(b"x".to_vec(), b"1 + x * 2".to_vec());
    let err = eval(b"x", &mut vars).unwrap_err();
    assert_eq!(
        err.msg,
        "expression recursion level exceeded (error token is \"x * 2\")"
    );
    let deep = format!("{}1{}", "(".repeat(8192), ")".repeat(8192));
    assert_eq!(eval(deep.as_bytes(), &mut vars), Ok(1));
    let deep = format!("{}0{}", "a[".repeat(1024), "]".repeat(1024));
    assert!(eval(deep.as_bytes(), &mut vars).unwrap_err().discard);
    assert_eq!(eval(&deep.as_bytes()[2..deep.len() - 1], &mut vars), Ok(0));
    assert_eq!(vars.depth, 0);
}
