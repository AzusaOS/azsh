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

/// `test`'s argument list as bash's `test.c` reads it: `argv[0]` is the
/// command name, `pos` the argument being read.
struct T<'a> {
    argv: Vec<&'a [u8]>,
    pos: usize,
    sh: &'a Shell,
}

type TR<V> = Result<V, String>;

/// `-a`, `-o`: `test`'s `and` and `or`.
fn and_or(s: &[u8]) -> bool {
    s == b"-a" || s == b"-o"
}

/// bash's `test_binop`: the binary operators of `test`.
fn test_binop(op: &[u8]) -> bool {
    is_binary(op)
}

/// bash's `test_unop`.
fn test_unop(op: &[u8]) -> bool {
    op.len() == 2 && op[0] == b'-' && b"abcdefghknoprstuvwxzGLOSNR".contains(&op[1])
}

impl<'a> T<'a> {
    fn argc(&self) -> usize {
        self.argv.len()
    }

    fn arg(&self, i: usize) -> &'a [u8] {
        self.argv.get(i).copied().unwrap_or_default()
    }

    fn advance(&mut self, check: bool) -> TR<()> {
        self.pos += 1;
        if check && self.pos >= self.argc() {
            return Err("argument expected".into());
        }
        Ok(())
    }

    fn expr(&mut self) -> TR<bool> {
        if self.pos >= self.argc() {
            return Err("argument expected".into());
        }
        self.or()
    }

    fn or(&mut self) -> TR<bool> {
        let v = self.and()?;
        if self.pos < self.argc() && self.arg(self.pos) == b"-o" {
            self.advance(false)?;
            let v2 = self.or()?;
            return Ok(v || v2);
        }
        Ok(v)
    }

    fn and(&mut self) -> TR<bool> {
        let v = self.term()?;
        if self.pos < self.argc() && self.arg(self.pos) == b"-a" {
            self.advance(false)?;
            let v2 = self.and()?;
            return Ok(v && v2);
        }
        Ok(v)
    }

    fn term(&mut self) -> TR<bool> {
        if self.pos >= self.argc() {
            return Err("argument expected".into());
        }
        if self.arg(self.pos) == b"!" {
            let mut neg = false;
            while self.pos < self.argc() && self.arg(self.pos) == b"!" {
                self.advance(true)?;
                neg = !neg;
            }
            let v = self.term()?;
            return Ok(if neg { !v } else { v });
        }
        if self.arg(self.pos) == b"(" {
            self.advance(true)?;
            // As bash 5.3: where the `)` seems to be, and a short
            // expression up to it is read with the POSIX rules.
            let mut nargs = 1;
            let mut count = 1;
            while self.pos + nargs < self.argc() {
                match self.arg(self.pos + nargs) {
                    b")" => count -= 1,
                    b"(" => count += 1,
                    _ => {}
                }
                if count == 0 {
                    break;
                }
                nargs += 1;
            }
            let v = if self.pos + nargs < self.argc() && nargs <= 4 {
                self.posixtest(nargs)?
            } else {
                self.expr()?
            };
            if self.pos >= self.argc() {
                return Err("`)' expected".into());
            }
            if self.arg(self.pos) != b")" {
                return Err(format!("`)' expected, found {}", lossy(self.arg(self.pos))));
            }
            self.advance(false)?;
            return Ok(v);
        }
        if self.pos + 3 <= self.argc() && test_binop(self.arg(self.pos + 1)) {
            return self.binary_operator();
        }
        if self.pos + 2 <= self.argc() && test_unop(self.arg(self.pos)) {
            return self.unary_operator();
        }
        let v = !self.arg(self.pos).is_empty();
        self.advance(false)?;
        Ok(v)
    }

    fn binary_operator(&mut self) -> TR<bool> {
        let (a, op, b) = (
            self.arg(self.pos),
            self.arg(self.pos + 1),
            self.arg(self.pos + 2),
        );
        if !test_binop(op) {
            return Err(format!("{}: binary operator expected", lossy(op)));
        }
        let v = binary(a, op, b)?;
        self.pos += 3;
        Ok(v)
    }

    fn unary_operator(&mut self) -> TR<bool> {
        let op = self.arg(self.pos);
        if !test_unop(op) {
            return Ok(false);
        }
        // `-t` alone is `-t 1`.
        if op == b"-t" && !self.sh.opts.posix {
            self.advance(false)?;
            if self.pos < self.argc() {
                let a = self.arg(self.pos);
                if int(a).is_ok() {
                    self.advance(false)?;
                    return self.unary_test(op, a);
                }
                if self.argc() >= 5 && and_or(a) {
                    return self.unary_test(op, b"1");
                }
                return Err(format!("{}: integer expected", lossy(a)));
            }
            return self.unary_test(op, b"1");
        }
        self.advance(true)?;
        self.pos += 1;
        let a = self.arg(self.pos - 1);
        self.unary_test(op, a)
    }

    fn unary_test(&self, op: &[u8], arg: &[u8]) -> TR<bool> {
        if op == b"-t" {
            let fd = int(arg)?;
            return Ok(i32::try_from(fd).is_ok_and(crate::sys::isatty));
        }
        Ok(unary_shell(self.sh, op, arg).unwrap_or(false))
    }

    fn two_arguments(&mut self) -> TR<bool> {
        let a = self.arg(self.pos);
        if a == b"!" {
            self.advance(false)?;
            let v = self.arg(self.pos).is_empty();
            self.pos += 1;
            return Ok(v);
        }
        if a.len() == 2 && a[0] == b'-' && test_unop(a) {
            return self.unary_operator();
        }
        Err(format!("{}: unary operator expected", lossy(a)))
    }

    fn three_arguments(&mut self) -> TR<bool> {
        let (a, op, b) = (
            self.arg(self.pos),
            self.arg(self.pos + 1),
            self.arg(self.pos + 2),
        );
        if test_binop(op) {
            return self.binary_operator();
        }
        if and_or(op) {
            self.pos += 3;
            return Ok(if op == b"-a" {
                !a.is_empty() && !b.is_empty()
            } else {
                !a.is_empty() || !b.is_empty()
            });
        }
        if a == b"!" {
            self.advance(true)?;
            return Ok(!self.two_arguments()?);
        }
        if a == b"(" && b == b")" {
            self.advance(false)?;
            let v = !self.arg(self.pos).is_empty();
            self.pos += 2;
            return Ok(v);
        }
        Err(format!("{}: binary operator expected", lossy(op)))
    }

    fn posixtest(&mut self, nargs: usize) -> TR<bool> {
        match nargs {
            0 => Ok(false),
            1 => {
                // As bash: the first argument, wherever this is.
                let v = !self.arg(1).is_empty();
                self.advance(false)?;
                Ok(v)
            }
            2 => self.two_arguments(),
            3 => self.three_arguments(),
            4 if self.arg(self.pos) == b"!" => {
                self.advance(true)?;
                Ok(!self.three_arguments()?)
            }
            4 if self.arg(self.pos) == b"(" && self.arg(self.pos + 3) == b")" => {
                self.advance(true)?;
                let v = self.two_arguments()?;
                self.advance(false)?;
                Ok(v)
            }
            _ => self.expr(),
        }
    }
}

/// `test args...` (without the command name, nor `]`): 0, 1, or 2 on
/// error.
pub fn test(sh: &Shell, args: &[Vec<u8>]) -> i32 {
    test_named(sh, "test", args)
}

/// [`test()`], with errors reported as from `name` (`test` or `[`).
pub fn test_named(sh: &Shell, name: &str, args: &[Vec<u8>]) -> i32 {
    let mut argv: Vec<&[u8]> = vec![name.as_bytes()];
    argv.extend(args.iter().map(Vec::as_slice));
    let mut t = T { argv, pos: 1, sh };
    if t.argc() <= 1 {
        return 1;
    }
    let r = t.posixtest(t.argc() - 1).and_then(|v| {
        if t.pos == t.argc() {
            Ok(v)
        } else if t.arg(t.pos).starts_with(b"-") {
            Err(format!(
                "syntax error: `{}' unexpected",
                lossy(t.arg(t.pos))
            ))
        } else {
            Err("too many arguments".into())
        }
    });
    match r {
        Ok(v) => (!v) as i32,
        Err(e) => {
            sh.error(format!("{name}: {e}"));
            2
        }
    }
}

// ---- [[ ]] -------------------------------------------------------------------

struct C<'a> {
    toks: &'a [CondToken],
    i: usize,
    /// The value just computed is false with status 2 (bash's `-t x`
    /// error), not 1.
    err2: bool,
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
        let mut err2 = self.err2;
        while matches!(self.toks.get(self.i), Some(CondToken::Or)) {
            self.i += 1;
            let r = self.and(sh, eval && !v)?;
            if !v {
                (v, err2) = (r, self.err2);
            }
        }
        self.err2 = err2;
        Ok(v)
    }

    fn and(&mut self, sh: &mut Shell, eval: bool) -> Result<bool, Flow> {
        let mut v = self.not(sh, eval)?;
        let mut err2 = self.err2;
        while matches!(self.toks.get(self.i), Some(CondToken::And)) {
            self.i += 1;
            let r = self.not(sh, eval && v)?;
            if v {
                (v, err2) = (r, self.err2);
            }
        }
        self.err2 = err2;
        Ok(v)
    }

    fn not(&mut self, sh: &mut Shell, eval: bool) -> Result<bool, Flow> {
        if matches!(self.toks.get(self.i), Some(CondToken::Not)) {
            self.i += 1;
            let v = !self.not(sh, eval)?;
            self.err2 = false;
            return Ok(v);
        }
        self.err2 = false;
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
                    if op == b"-t" {
                        // As bash: an error that makes this test false.
                        return Ok(match int(&a) {
                            Ok(fd) => i32::try_from(fd).is_ok_and(crate::sys::isatty),
                            Err(e) => {
                                sh.error(format!("[[: {e}"));
                                self.err2 = true;
                                false
                            }
                        });
                    }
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
                            // As bash: an error makes this test false.
                            let num = |sh: &mut Shell, t: &[u8]| match sh.arith(t) {
                                Ok(v) => Ok(Some(v)),
                                Err(e) => match sh.arith_error("[[: ", &e) {
                                    Some(f) => Err(f),
                                    None => Ok(None),
                                },
                            };
                            let Some(a) = num(sh, &lhs)? else {
                                return Ok(false);
                            };
                            let Some(b) = num(sh, &r)? else {
                                return Ok(false);
                            };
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
            // As bash, quoted text inside a bracket expression goes in
            // as is: a backslash is not special there.
            WordPart::Quoted(s) | WordPart::Escaped(s) if in_bracket(&re) => {
                re.extend_from_slice(s)
            }
            WordPart::Quoted(s) | WordPart::Escaped(s) => regex::escape(s, &mut re),
            WordPart::DQuote(_) => {
                let text = sh.expand_string(&vec![part.clone()])?;
                if in_bracket(&re) {
                    re.extend_from_slice(&text);
                } else {
                    regex::escape(&text, &mut re);
                }
            }
            _ => {
                let text = sh.expand_string(&vec![part.clone()])?;
                re.extend_from_slice(&text);
            }
        }
    }
    Ok(re)
}

/// Whether the regular expression `re` ends inside a bracket
/// expression.
fn in_bracket(re: &[u8]) -> bool {
    let mut i = 0;
    let mut inside = false;
    while i < re.len() {
        if !inside {
            match re[i] {
                b'\\' => i += 2,
                b'[' => {
                    inside = true;
                    i += 1;
                    if re.get(i) == Some(&b'^') {
                        i += 1;
                    }
                    if re.get(i) == Some(&b']') {
                        i += 1;
                    }
                }
                _ => i += 1,
            }
        } else if re[i] == b'['
            && let Some(&k @ (b':' | b'.' | b'=')) = re.get(i + 1)
            && let Some(end) = re[i + 2..]
                .windows(2)
                .position(|w| w[0] == k && w[1] == b']')
        {
            i += 2 + end + 2;
        } else {
            if re[i] == b']' {
                inside = false;
            }
            i += 1;
        }
    }
    inside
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
    let mut c = C {
        toks,
        i: 0,
        err2: false,
    };
    let v = match c.or(sh, true) {
        Ok(v) => v,
        Err(Flow::Error(n)) => return Ok(n),
        Err(f) => return Err(f),
    };
    if c.i < toks.len() {
        sh.error("[[: syntax error in conditional expression");
        return Ok(2);
    }
    Ok(if v {
        0
    } else if c.err2 {
        2
    } else {
        1
    })
}
