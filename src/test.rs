//! `test`, `[` and `[[ ]]`.

use crate::ast::{CondToken, Word, WordPart};
use crate::glob;
use crate::regex;
use crate::shell::{Exec, Flow, Shell, lossy};

/// A unary file or string test.
fn unary(op: &[u8], arg: &[u8]) -> Option<bool> {
    use oscall::fs::unix::{Access, AccessFlags, MetadataExt, access};
    use oscall::fs::{FileType, metadata, symlink_metadata};
    let can = |a: Access| access(arg, a, AccessFlags::EFFECTIVE_IDS).is_ok();
    let meta = || metadata(arg).ok();
    Some(match op {
        b"-n" => !arg.is_empty(),
        b"-z" => arg.is_empty(),
        b"-e" | b"-a" => meta().is_some(),
        b"-f" => meta().is_some_and(|m| m.is_file()),
        b"-d" => meta().is_some_and(|m| m.is_dir()),
        b"-h" | b"-L" => symlink_metadata(arg).is_ok_and(|m| m.is_symlink()),
        b"-p" => meta().is_some_and(|m| m.file_type() == FileType::Fifo),
        b"-S" => meta().is_some_and(|m| m.file_type() == FileType::Socket),
        b"-b" => meta().is_some_and(|m| m.file_type() == FileType::BlockDevice),
        b"-c" => meta().is_some_and(|m| m.file_type() == FileType::CharDevice),
        b"-s" => meta().is_some_and(|m| m.len() > 0),
        b"-r" => can(Access::READ),
        b"-w" => can(Access::WRITE),
        b"-x" => can(Access::EXECUTE),
        b"-u" => meta().is_some_and(|m| m.raw_mode() & 0o4000 != 0),
        b"-g" => meta().is_some_and(|m| m.raw_mode() & 0o2000 != 0),
        b"-k" => meta().is_some_and(|m| m.raw_mode() & 0o1000 != 0),
        b"-t" => {
            let fd = std::str::from_utf8(arg).ok()?.parse().ok()?;
            crate::sys::isatty(fd)
        }
        b"-O" => meta().is_some_and(|m| m.uid() == oscall::process::linux::effective_user_id()),
        b"-G" => meta().is_some_and(|m| m.gid() == oscall::process::linux::effective_group_id()),
        b"-N" => meta().is_some_and(|m| m.modified() > m.accessed()),
        _ => return None,
    })
}

fn is_unary(op: &[u8]) -> bool {
    matches!(
        op,
        b"-v"
            | b"-R"
            | b"-n"
            | b"-z"
            | b"-e"
            | b"-a"
            | b"-f"
            | b"-d"
            | b"-h"
            | b"-L"
            | b"-p"
            | b"-S"
            | b"-b"
            | b"-c"
            | b"-s"
            | b"-r"
            | b"-w"
            | b"-x"
            | b"-u"
            | b"-g"
            | b"-k"
            | b"-t"
            | b"-O"
            | b"-G"
            | b"-N"
            | b"-o"
    )
}

/// A unary test that may look at the shell: `-v name`, `-o option`,
/// `-R name`, and the file and string tests.
pub fn unary_shell(sh: &Shell, op: &[u8], arg: &[u8]) -> Option<bool> {
    match op {
        b"-v" => Some(sh.var_is_set(arg)),
        b"-R" => Some(sh.vars.var(arg).is_some_and(|v| v.nameref)),
        b"-o" => Some(crate::builtins::option_is_set(sh, arg)),
        _ => unary(op, arg),
    }
}

fn is_binary(op: &[u8]) -> bool {
    matches!(
        op,
        b"=" | b"=="
            | b"!="
            | b"<"
            | b">"
            | b"-eq"
            | b"-ne"
            | b"-lt"
            | b"-le"
            | b"-gt"
            | b"-ge"
            | b"-nt"
            | b"-ot"
            | b"-ef"
    )
}

fn int(s: &[u8]) -> Result<i64, String> {
    let t = s.trim_ascii();
    std::str::from_utf8(t)
        .ok()
        .and_then(|x| x.parse().ok())
        .ok_or_else(|| format!("{}: integer expected", lossy(s)))
}

/// A binary test; `==`/`!=` compare strings exactly here.
fn binary(a: &[u8], op: &[u8], b: &[u8]) -> Result<bool, String> {
    use oscall::fs::metadata;
    Ok(match op {
        b"=" | b"==" => a == b,
        b"!=" => a != b,
        b"<" => a < b,
        b">" => a > b,
        b"-eq" => int(a)? == int(b)?,
        b"-ne" => int(a)? != int(b)?,
        b"-lt" => int(a)? < int(b)?,
        b"-le" => int(a)? <= int(b)?,
        b"-gt" => int(a)? > int(b)?,
        b"-ge" => int(a)? >= int(b)?,
        b"-nt" | b"-ot" => {
            let ma = metadata(a).ok().map(|m| m.modified());
            let mb = metadata(b).ok().map(|m| m.modified());
            match (ma, mb) {
                (Some(x), Some(y)) => {
                    if op == b"-nt" {
                        x > y
                    } else {
                        x < y
                    }
                }
                (Some(_), None) => op == b"-nt",
                (None, Some(_)) => op == b"-ot",
                _ => false,
            }
        }
        b"-ef" => match (metadata(a), metadata(b)) {
            (Ok(x), Ok(y)) => x.device() == y.device() && x.inode() == y.inode(),
            _ => false,
        },
        _ => return Err(format!("{}: binary operator expected", lossy(op))),
    })
}

struct T<'a> {
    args: &'a [Vec<u8>],
    i: usize,
    sh: &'a Shell,
}

impl T<'_> {
    fn peek(&self) -> Option<&[u8]> {
        self.args.get(self.i).map(Vec::as_slice)
    }
    fn next(&mut self) -> Option<&[u8]> {
        let a = self.args.get(self.i)?;
        self.i += 1;
        Some(a)
    }

    fn or(&mut self) -> Result<bool, String> {
        let mut v = self.and()?;
        while self.peek() == Some(b"-o") {
            self.i += 1;
            let r = self.and()?;
            v = v || r;
        }
        Ok(v)
    }

    fn and(&mut self) -> Result<bool, String> {
        let mut v = self.not()?;
        while self.peek() == Some(b"-a") {
            self.i += 1;
            let r = self.not()?;
            v = v && r;
        }
        Ok(v)
    }

    fn not(&mut self) -> Result<bool, String> {
        if self.peek() == Some(b"!") && self.i + 1 < self.args.len() {
            self.i += 1;
            return Ok(!self.not()?);
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<bool, String> {
        let Some(a) = self.next().map(<[u8]>::to_vec) else {
            return Err("argument expected".into());
        };
        if a == b"(" {
            let v = self.or()?;
            if self.next() != Some(b")") {
                return Err("`)' expected".into());
            }
            return Ok(v);
        }
        if let Some(op) = self.peek().map(<[u8]>::to_vec)
            && is_binary(&op)
            && self.i + 1 < self.args.len()
        {
            self.i += 1;
            let b = self.next().unwrap_or_default().to_vec();
            return binary(&a, &op, &b);
        }
        if is_unary(&a) && self.i < self.args.len() {
            let arg = self.next().unwrap_or_default().to_vec();
            return Ok(unary_shell(self.sh, &a, &arg).unwrap_or(false));
        }
        Ok(!a.is_empty())
    }
}

/// `test args...` (without the command name, nor `]`): 0, 1, or 2 on
/// error.
pub fn test(sh: &Shell, args: &[Vec<u8>]) -> i32 {
    test_named(sh, "test", args)
}

/// [`test()`], with errors reported as from `name` (`test` or `[`).
pub fn test_named(sh: &Shell, name: &str, args: &[Vec<u8>]) -> i32 {
    let three = |a: &Vec<u8>, op: &Vec<u8>, b: &Vec<u8>| -> Option<Result<bool, String>> {
        if is_binary(op) {
            return Some(binary(a, op, b));
        }
        match op.as_slice() {
            b"-a" => return Some(Ok(!a.is_empty() && !b.is_empty())),
            b"-o" => return Some(Ok(!a.is_empty() || !b.is_empty())),
            _ => {}
        }
        if a == b"!" {
            return Some(two(sh, op, b).map(|v| !v));
        }
        if a == b"(" && b == b")" {
            return Some(Ok(!op.is_empty()));
        }
        None
    };
    // POSIX: decided by the number of arguments first.
    let r = match args {
        [] => Ok(false),
        [a] => Ok(!a.is_empty()),
        [a, b] => two(sh, a, b),
        [a, op, b] => match three(a, op, b) {
            Some(r) => r,
            None => Err(format!("{}: binary operator expected", lossy(op))),
        },
        [n, a, op, b] if n == b"!" => match three(a, op, b) {
            Some(r) => r.map(|v| !v),
            None => general(sh, args),
        },
        [o, a, b, c] if o == b"(" && c == b")" => two(sh, a, b),
        _ => general(sh, args),
    };
    match r {
        Ok(v) => (!v) as i32,
        Err(e) => {
            sh.error(format!("{name}: {e}"));
            2
        }
    }
}

/// The two-argument form of `test`.
fn two(sh: &Shell, a: &[u8], b: &[u8]) -> Result<bool, String> {
    if a == b"!" {
        return Ok(b.is_empty());
    }
    if is_unary(a) {
        return Ok(unary_shell(sh, a, b).unwrap_or(false));
    }
    Err(format!("{}: unary operator expected", lossy(a)))
}

/// `test` with more than four arguments, or a form the counts do not
/// settle: the full grammar.
fn general(sh: &Shell, args: &[Vec<u8>]) -> Result<bool, String> {
    let mut t = T { args, i: 0, sh };
    t.or().and_then(|v| {
        if t.i < args.len() {
            Err("too many arguments".to_string())
        } else {
            Ok(v)
        }
    })
}

// ---- [[ ]] -------------------------------------------------------------------

struct C<'a> {
    toks: &'a [CondToken],
    i: usize,
}

fn word_of(t: &CondToken) -> Option<&Word> {
    match t {
        CondToken::Word(w) => Some(w),
        _ => None,
    }
}

/// The literal text of a word that is an operator (`-f`, `==`).
fn op_text(w: &Word) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for p in w {
        match p {
            crate::ast::WordPart::Lit(s)
            | crate::ast::WordPart::Quoted(s)
            | crate::ast::WordPart::Escaped(s) => out.extend_from_slice(s),
            _ => return None,
        }
    }
    Some(out)
}

impl C<'_> {
    fn or(&mut self, sh: &mut Shell, eval: bool) -> Result<bool, Flow> {
        let mut v = self.and(sh, eval)?;
        while matches!(self.toks.get(self.i), Some(CondToken::Or)) {
            self.i += 1;
            let r = self.and(sh, eval && !v)?;
            v = v || r;
        }
        Ok(v)
    }

    fn and(&mut self, sh: &mut Shell, eval: bool) -> Result<bool, Flow> {
        let mut v = self.not(sh, eval)?;
        while matches!(self.toks.get(self.i), Some(CondToken::And)) {
            self.i += 1;
            let r = self.not(sh, eval && v)?;
            v = v && r;
        }
        Ok(v)
    }

    fn not(&mut self, sh: &mut Shell, eval: bool) -> Result<bool, Flow> {
        if matches!(self.toks.get(self.i), Some(CondToken::Not)) {
            self.i += 1;
            return Ok(!self.not(sh, eval)?);
        }
        self.primary(sh, eval)
    }

    fn primary(&mut self, sh: &mut Shell, eval: bool) -> Result<bool, Flow> {
        let syntax = |sh: &Shell, m: &str| {
            sh.error(format!("[[: {m}"));
            Flow::Error(2)
        };
        match self.toks.get(self.i) {
            Some(CondToken::Open) => {
                self.i += 1;
                let v = self.or(sh, eval)?;
                if !matches!(self.toks.get(self.i), Some(CondToken::Close)) {
                    return Err(syntax(sh, "`)' expected"));
                }
                self.i += 1;
                Ok(v)
            }
            Some(CondToken::Word(w)) => {
                self.i += 1;
                // Unary operator?
                if let Some(op) = op_text(w)
                    && is_unary(&op)
                    && let Some(arg) = self.toks.get(self.i).and_then(word_of)
                {
                    self.i += 1;
                    if !eval {
                        return Ok(false);
                    }
                    let a = sh.expand_string(arg)?;
                    trace_cond(sh, &[&op, &a]);
                    return Ok(unary_shell(sh, &op, &a).unwrap_or(false));
                }
                // Binary operator?
                if let Some(opw) = self.toks.get(self.i).and_then(word_of)
                    && let Some(op) = op_text(opw)
                    && (is_binary(&op) || op == b"=~")
                {
                    let Some(rhs) = self.toks.get(self.i + 1).and_then(word_of) else {
                        return Err(syntax(sh, "argument expected"));
                    };
                    self.i += 2;
                    if !eval {
                        return Ok(false);
                    }
                    let lhs = sh.expand_string(w)?;
                    return match op.as_slice() {
                        b"==" | b"=" | b"!=" => {
                            let pat = sh.expand_pattern(rhs)?;
                            trace_cond(sh, &[&lhs, &op, &pat]);
                            // [[ ]] always has extended patterns.
                            let opts = glob::MatchOpts {
                                extglob: true,
                                nocase: sh.shopt.nocasematch,
                                period: false,
                            };
                            let m = glob::matches_with(&pat, &lhs, opts);
                            Ok(if op == b"!=" { !m } else { m })
                        }
                        b"=~" => {
                            if sh.opts.xtrace {
                                let r = sh.expand_string(rhs)?;
                                trace_cond(sh, &[&lhs, &op, &r]);
                            }
                            regex_match(sh, &lhs, rhs)
                        }
                        // Operands of the integer comparisons are
                        // arithmetic expressions in `[[ ]]`.
                        b"-eq" | b"-ne" | b"-lt" | b"-le" | b"-gt" | b"-ge" => {
                            let r = sh.expand_string(rhs)?;
                            trace_cond(sh, &[&lhs, &op, &r]);
                            let num = |sh: &mut Shell, t: &[u8]| {
                                sh.arith(t).map_err(|e| {
                                    sh.arith_error("[[: ", &e).unwrap_or(Flow::Error(1))
                                })
                            };
                            let (a, b) = (num(sh, &lhs)?, num(sh, &r)?);
                            Ok(match op.as_slice() {
                                b"-eq" => a == b,
                                b"-ne" => a != b,
                                b"-lt" => a < b,
                                b"-le" => a <= b,
                                b"-gt" => a > b,
                                _ => a >= b,
                            })
                        }
                        _ => {
                            let r = sh.expand_string(rhs)?;
                            trace_cond(sh, &[&lhs, &op, &r]);
                            binary(&lhs, &op, &r).map_err(|e| syntax(sh, &e))
                        }
                    };
                }
                if !eval {
                    return Ok(false);
                }
                let v = sh.expand_string(w)?;
                trace_cond(sh, &[b"-n", &v]);
                Ok(!v.is_empty())
            }
            _ => Err(syntax(sh, "expression expected")),
        }
    }
}

/// The regular expression of the right side of `=~`: quoted parts match
/// literally, unquoted ones are regular expression syntax.
fn regex_text(sh: &mut Shell, w: &Word) -> Result<Vec<u8>, Flow> {
    let mut re = Vec::new();
    for part in w {
        match part {
            WordPart::Lit(s) => re.extend_from_slice(s),
            WordPart::Quoted(s) | WordPart::Escaped(s) => regex::escape(s, &mut re),
            WordPart::DQuote(_) => {
                let text = sh.expand_string(&vec![part.clone()])?;
                regex::escape(&text, &mut re);
            }
            _ => {
                let text = sh.expand_string(&vec![part.clone()])?;
                re.extend_from_slice(&text);
            }
        }
    }
    Ok(re)
}

/// `lhs =~ rhs`: sets the array `BASH_REMATCH` (and [`Shell::rematch`])
/// to the whole match and the groups. An invalid regular expression
/// makes the whole `[[ ]]` give 2.
fn regex_match(sh: &mut Shell, lhs: &[u8], rhs: &Word) -> Result<bool, Flow> {
    let re = regex_text(sh, rhs)?;
    let rx = match regex::Regex::new(&re, sh.shopt.nocasematch) {
        Ok(rx) => rx,
        Err(e) => {
            sh.error(format!(
                "[[: invalid regular expression `{}': {e}",
                lossy(&re)
            ));
            return Err(Flow::Error(2));
        }
    };
    match rx.captures(lhs) {
        Some(groups) => {
            sh.rematch = groups
                .iter()
                .map(|g| g.map_or_else(Vec::new, |(a, b)| lhs[a..b].to_vec()))
                .collect();
            let _ = sh.vars.set_array(b"BASH_REMATCH", sh.rematch.clone());
            Ok(true)
        }
        None => {
            sh.rematch.clear();
            let _ = sh.vars.set_array(b"BASH_REMATCH", Vec::new());
            Ok(false)
        }
    }
}

/// Runs a `[[ ]]` expression.
/// Under `set -x`, one test of `[[ ]]` as bash shows it: `[[ a == b ]]`,
/// an empty operand as `''`.
fn trace_cond(sh: &mut Shell, parts: &[&[u8]]) {
    if !sh.opts.xtrace {
        return;
    }
    let mut t = b"[[".to_vec();
    for p in parts {
        t.push(b' ');
        t.extend_from_slice(if p.is_empty() { b"''" } else { p });
    }
    t.extend_from_slice(b" ]]");
    sh.trace_text(&t);
}

pub fn cond(sh: &mut Shell, toks: &[CondToken]) -> Exec {
    let mut c = C { toks, i: 0 };
    let v = match c.or(sh, true) {
        Ok(v) => v,
        Err(Flow::Error(n)) => return Ok(n),
        Err(f) => return Err(f),
    };
    if c.i < toks.len() {
        sh.error("[[: syntax error in conditional expression");
        return Ok(2);
    }
    Ok((!v) as i32)
}
