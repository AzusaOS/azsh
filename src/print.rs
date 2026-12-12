//! Turns the syntax tree back into shell text: the command of a job for
//! `jobs`, `$BASH_COMMAND`, and functions as `declare -f` and `type` show
//! them, in bash's layout:
//!
//! ```text
//! f ()
//! {
//!     echo hi;
//!     if true; then
//!         x;
//!     fi
//! }
//! ```
//!
//! Functions are printed as bash's `print_cmd.c` prints them, quirks
//! included, so that `declare -f` output is the same text. Words are
//! printed as bash keeps them: as written, except that `$'...'` becomes
//! `'...'` and a `$(...)` is laid out again from its commands.

use crate::ast::*;

/// The text of a list on one line (`a; b && c &`).
pub fn program(p: &Program) -> String {
    let mut pr = Printer::default();
    pr.program(p);
    pr.out
}

/// The text of an and-or list on one line.
pub fn and_or(ao: &AndOr) -> String {
    let mut pr = Printer::default();
    pr.and_or(ao);
    pr.out
}

/// The text of a pipeline on one line.
pub fn pipeline(pl: &Pipeline) -> String {
    let mut pr = Printer::default();
    pr.pipeline(pl);
    pr.out
}

/// The text of a command on one line.
pub fn command(c: &Command) -> String {
    let mut pr = Printer::default();
    pr.command(c);
    pr.out
}

/// The text of a compound command on one line, without redirections.
pub fn compound(c: &Compound) -> String {
    let mut pr = Printer::default();
    pr.compound(c);
    pr.out
}

/// The text of a simple command on one line.
pub fn simple(c: &SimpleCommand) -> String {
    let mut out = String::new();
    simple_into(&mut out, c);
    out
}

/// Appends the text of a simple command to `out` (which keeps its
/// allocation: `$BASH_COMMAND` is set before every command).
pub fn simple_into(out: &mut String, c: &SimpleCommand) {
    let mut pr = Printer {
        out: std::mem::take(out),
    };
    pr.simple(c);
    *out = pr.out;
}

/// The text of a word, quoted as written.
pub fn word(w: &Word) -> String {
    let mut out = String::new();
    word_into(&mut out, w, Ctx::Normal);
    out
}

/// The head of a `for` loop as `$BASH_COMMAND` shows it: `for i in a b`.
pub fn for_head(keyword: &str, var: &[u8], words: Option<&[Word]>) -> String {
    let mut out = format!("{keyword} {} in", String::from_utf8_lossy(var));
    match words {
        Some(ws) => {
            for w in ws {
                out.push(' ');
                word_into(&mut out, w, Ctx::Normal);
            }
        }
        None => out.push_str(" \"$@\""),
    }
    out
}

/// The head of a `case` command as `$BASH_COMMAND` shows it (`case x in `,
/// with bash's trailing space).
pub fn case_head(w: &Word) -> String {
    let mut out = String::from("case ");
    word_into(&mut out, w, Ctx::Normal);
    out.push_str(" in ");
    out
}

/// Appends an expression of `for ((...))` as `$BASH_COMMAND` shows it:
/// `((i<2))`.
pub fn arith_part_into(out: &mut String, w: &Word) {
    let mut t = String::new();
    word_into(&mut t, w, Ctx::Raw);
    out.push_str("((");
    out.push_str(t.trim());
    out.push_str("))");
}

/// The text of an and-or list as `jobs` shows it: bash's layout, where
/// compound commands take several lines.
pub fn job_and_or(ao: &AndOr) -> String {
    let mut pr = Layout::default();
    let n = and_or_node(ao);
    pr.node(Some(&n));
    pr.pdh("");
    pr.out
}

/// The text of a command as `jobs` shows it (see [`job_and_or`]).
pub fn job_command(c: &Command) -> String {
    let mut pr = Layout::default();
    let n = Node::new(Kind::Cmd(c));
    pr.node(Some(&n));
    pr.pdh("");
    pr.out
}

/// A function as `declare -f` prints it, with a final newline.
pub fn function(name: &[u8], body: &Command) -> String {
    function_in(name, body, false)
}

/// A function as `declare -f` prints it, with a final newline; `posix`:
/// in POSIX mode, where `function` is left out for names that are valid
/// identifiers.
pub fn function_in(name: &[u8], body: &Command, posix: bool) -> String {
    let mut pr = Layout {
        posix,
        ..Layout::default()
    };
    if !valid_function_name(name, posix) {
        pr.raw("function ");
    }
    pr.raw(&String::from_utf8_lossy(name));
    pr.raw(" () \n");
    pr.indentation += INDENT;
    pr.inside_function_def += 1;
    pr.raw("{ \n");
    let (inner, redirs) = split_body(body, pr.printing_comsub);
    pr.node(inner.as_ref());
    pr.pdh("");
    pr.indentation -= INDENT;
    pr.inside_function_def -= 1;
    if redirs.is_empty() {
        pr.newline("}");
    } else {
        pr.newline("} ");
        pr.redirection_list(redirs);
    }
    pr.out.push('\n');
    pr.out
}

/// A function's value as bash exports it (`BASH_FUNC_name%%`): `() { `
/// then the body, on lines indented by one space.
pub fn function_export(body: &Command) -> String {
    let mut pr = Layout {
        flat: true,
        ..Layout::default()
    };
    pr.raw("() ");
    pr.indentation = 1;
    pr.inside_function_def += 1;
    pr.raw("{ ");
    let (inner, redirs) = split_body(body, false);
    pr.node(inner.as_ref());
    pr.pdh("");
    pr.indentation = 0;
    pr.inside_function_def -= 1;
    if redirs.is_empty() {
        pr.newline("}");
    } else {
        pr.newline("} ");
        pr.redirection_list(redirs);
    }
    pr.out
}

/// A command as `bash --pretty-print` prints it: laid out on lines as
/// in a function body, at no indentation.
pub fn pretty(p: &Program) -> String {
    let mut pr = Layout {
        pretty: true,
        ..Layout::default()
    };
    let n = pr.list_node(p);
    pr.node(n.as_ref());
    pr.pdh("");
    pr.out
}

/// The text of `$(...)` between its parentheses, as bash lays it out when
/// it reads it: a space before a leading `(`.
fn comsub_text(p: &Program) -> String {
    let mut pr = Layout {
        printing_comsub: true,
        ..Layout::default()
    };
    let n = pr.list_node(p);
    pr.node(n.as_ref());
    pr.pdh("");
    if pr.out.starts_with('(') {
        pr.out.insert(0, ' ');
    }
    pr.out
}

/// bash's `valid_function_name`: a name that `declare -f` prints without
/// `function` before it.
fn valid_function_name(name: &[u8], posix: bool) -> bool {
    if posix {
        if crate::parser::is_reserved(name) {
            return false;
        }
        if !crate::parser::is_name(name) {
            return false;
        }
    }
    // A word that would read as an assignment.
    if let Some(eq) = name.iter().position(|&b| b == b'=') {
        let mut lhs = &name[..eq];
        if let Some(l) = lhs.strip_suffix(b"+") {
            lhs = l;
        }
        if let Some(open) = lhs.iter().position(|&b| b == b'[')
            && lhs.ends_with(b"]")
        {
            lhs = &lhs[..open];
        }
        if crate::parser::is_name(lhs) {
            return false;
        }
    }
    true
}

/// Where the text of a word is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ctx {
    /// Outside quotes: quoted text in single quotes.
    Normal,
    /// In double quotes, a here-document or an arithmetic expression:
    /// quoted text as is.
    Raw,
}

/// bash's `sh_single_quote`.
fn single_quote(out: &mut String, s: &[u8]) {
    if s == b"'" {
        out.push_str("\\'");
        return;
    }
    out.push('\'');
    for c in String::from_utf8_lossy(s).chars() {
        out.push(c);
        if c == '\'' {
            out.push_str("\\''");
        }
    }
    out.push('\'');
}

/// Appends the text of a word as bash keeps it.
fn word_into(out: &mut String, w: &[WordPart], ctx: Ctx) {
    for part in w {
        match part {
            WordPart::Lit(s) | WordPart::Unparsed(s, ..) => {
                out.push_str(&String::from_utf8_lossy(s))
            }
            WordPart::Quoted(s) => {
                if ctx == Ctx::Raw {
                    out.push_str(&String::from_utf8_lossy(s));
                } else {
                    single_quote(out, s);
                }
            }
            WordPart::Escaped(s) => {
                out.push('\\');
                out.push_str(&String::from_utf8_lossy(s));
            }
            WordPart::DQuote(parts) => {
                out.push('"');
                word_into(out, parts, Ctx::Raw);
                out.push('"');
            }
            WordPart::Tilde(user) => {
                out.push('~');
                out.push_str(&String::from_utf8_lossy(user));
            }
            WordPart::Param(p) => param_into(out, p),
            WordPart::CmdSub(p) => {
                out.push_str("$(");
                out.push_str(&comsub_text(p));
                out.push(')');
            }
            WordPart::Backquote(_, text) => {
                out.push('`');
                out.push_str(&String::from_utf8_lossy(text));
                out.push('`');
            }
            WordPart::Arith(e) => {
                out.push_str("$((");
                word_into(out, e, Ctx::Raw);
                out.push_str("))");
            }
            WordPart::OldArith(e) => {
                out.push_str("$[");
                word_into(out, e, Ctx::Raw);
                out.push(']');
            }
            WordPart::FunSub(p, reply) => {
                out.push_str(if *reply { "${|" } else { "${ " });
                let text = comsub_text(p);
                let text = text.strip_prefix(' ').unwrap_or(&text);
                out.push_str(text);
                if !text.ends_with(['\n', ';', '&']) {
                    out.push(';');
                }
                out.push_str(" }");
            }
            WordPart::ProcSub(write, p) => {
                out.push_str(if *write { ">(" } else { "<(" });
                out.push_str(&comsub_text(p));
                out.push(')');
            }
            WordPart::Assign(a) => assign_into(out, a),
        }
    }
}

/// `name=value`, `name[sub]+=value`, `name=(a [k]=v)`.
fn assign_into(out: &mut String, a: &Assign) {
    out.push_str(&String::from_utf8_lossy(&a.name));
    if let Some(idx) = &a.index {
        out.push('[');
        word_into(out, idx, Ctx::Normal);
        out.push(']');
    }
    out.push_str(if a.append { "+=" } else { "=" });
    match &a.value {
        AssignValue::Scalar(w) => word_into(out, w, Ctx::Normal),
        AssignValue::Array(items) => {
            out.push('(');
            for (i, it) in items.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                if let Some(k) = &it.key {
                    out.push('[');
                    word_into(out, k, Ctx::Normal);
                    out.push_str(if it.append { "]+=" } else { "]=" });
                }
                word_into(out, &it.value, Ctx::Normal);
            }
            out.push(')');
        }
    }
}

fn param_into(out: &mut String, p: &Param) {
    let name = String::from_utf8_lossy(&p.name).into_owned();
    let sub = |out: &mut String| match &p.index {
        None => {}
        Some(Subscript::At) => out.push_str("[@]"),
        Some(Subscript::Star) => out.push_str("[*]"),
        Some(Subscript::Expr(w)) => {
            out.push('[');
            word_into(out, w, Ctx::Normal);
            out.push(']');
        }
    };
    if p.op == ParamOp::Plain && p.index.is_none() && !p.indirect && !p.braced {
        out.push('$');
        out.push_str(&name);
        return;
    }
    let bang = if p.indirect { "!" } else { "" };
    let (op, w): (String, Option<&Word>) = match &p.op {
        ParamOp::Plain => (String::new(), None),
        ParamOp::Length => {
            out.push_str("${#");
            out.push_str(&name);
            sub(out);
            out.push('}');
            return;
        }
        ParamOp::Names(at) => {
            out.push_str("${!");
            out.push_str(&name);
            out.push_str(if *at { "@}" } else { "*}" });
            return;
        }
        ParamOp::Bad(text) => {
            out.push_str(&String::from_utf8_lossy(text));
            return;
        }
        ParamOp::Keys => {
            out.push_str("${!");
            out.push_str(&name);
            sub(out);
            out.push('}');
            return;
        }
        ParamOp::Substring(off, len) => {
            out.push_str("${");
            out.push_str(bang);
            out.push_str(&name);
            sub(out);
            out.push(':');
            word_into(out, off, Ctx::Raw);
            if let Some(l) = len {
                out.push(':');
                word_into(out, l, Ctx::Raw);
            }
            out.push('}');
            return;
        }
        ParamOp::Replace(mode, pat, rep) => {
            out.push_str("${");
            out.push_str(bang);
            out.push_str(&name);
            sub(out);
            out.push_str(match mode {
                ReplaceMode::First => "/",
                ReplaceMode::All => "//",
                ReplaceMode::Prefix => "/#",
                ReplaceMode::Suffix => "/%",
            });
            word_into(out, pat, Ctx::Normal);
            if let Some(r) = rep {
                out.push('/');
                word_into(out, r, Ctx::Normal);
            }
            out.push('}');
            return;
        }
        ParamOp::Case(op, all, w) => {
            let c = match op {
                CaseOp::Upper => "^",
                CaseOp::Lower => ",",
                CaseOp::Toggle => "~",
            };
            (if *all { c.repeat(2) } else { c.to_string() }, Some(w))
        }
        ParamOp::Transform(c) => (format!("@{}", *c as char), None),
        ParamOp::Default(c, w) => ((if *c { ":-" } else { "-" }).into(), Some(w)),
        ParamOp::Assign(c, w) => ((if *c { ":=" } else { "=" }).into(), Some(w)),
        ParamOp::Error(c, w) => ((if *c { ":?" } else { "?" }).into(), Some(w)),
        ParamOp::Alternate(c, w) => ((if *c { ":+" } else { "+" }).into(), Some(w)),
        ParamOp::TrimPrefix(l, w) => ((if *l { "##" } else { "#" }).into(), Some(w)),
        ParamOp::TrimSuffix(l, w) => ((if *l { "%%" } else { "%" }).into(), Some(w)),
    };
    out.push_str("${");
    out.push_str(bang);
    out.push_str(&name);
    sub(out);
    out.push_str(&op);
    if let Some(w) = w {
        word_into(out, w, Ctx::Normal);
    }
    out.push('}');
}

/// What followed `<<`: whether it was `<<-`, the delimiter, and whether
/// it was quoted (then the delimiter has its quotes removed).
fn heredoc_delim(written: &[u8]) -> (bool, String, bool) {
    let written = String::from_utf8_lossy(written);
    let (strip, w) = match written.strip_prefix('-') {
        Some(w) => (true, w),
        None => (false, &*written),
    };
    let delim: String = w
        .chars()
        .filter(|c| !matches!(c, '\'' | '"' | '\\'))
        .collect();
    let quoted = delim.len() != w.len();
    (strip, if quoted { delim } else { w.to_string() }, quoted)
}

// ---------------------------------------------------------------------
// One-line text, for `$BASH_COMMAND` and jobs.

#[derive(Default)]
struct Printer {
    out: String,
}

impl Printer {
    fn raw(&mut self, s: &str) {
        self.out.push_str(s);
    }

    fn word(&mut self, w: &Word) {
        word_into(&mut self.out, w, Ctx::Normal);
    }

    fn program(&mut self, p: &Program) {
        for (i, item) in p.iter().enumerate() {
            if i > 0 {
                if p[i - 1].background {
                    self.raw(" ");
                } else {
                    self.raw("; ");
                }
            }
            self.and_or(&item.and_or);
            if item.background {
                self.raw(" &");
            }
        }
    }

    fn and_or(&mut self, ao: &AndOr) {
        self.pipeline(&ao.first);
        for (conn, pl) in &ao.rest {
            self.raw(match conn {
                Connector::And => " && ",
                Connector::Or => " || ",
            });
            self.pipeline(pl);
        }
    }

    fn pipeline(&mut self, pl: &Pipeline) {
        if pl.negate {
            self.raw("! ");
        }
        for (i, c) in pl.commands.iter().enumerate() {
            if i > 0 {
                self.raw(" | ");
            }
            self.command(c);
        }
    }

    fn command(&mut self, c: &Command) {
        match c {
            Command::Simple(s) => self.simple(s),
            Command::FuncDef(name, body, _) => {
                self.raw(&String::from_utf8_lossy(name));
                self.raw(" () ");
                self.command(body);
            }
            Command::Compound(c, redirs) => {
                self.compound(c);
                self.redirects(redirs);
            }
        }
    }

    fn simple(&mut self, s: &SimpleCommand) {
        let mut first = true;
        for a in &s.assigns {
            if !first {
                self.raw(" ");
            }
            first = false;
            assign_into(&mut self.out, a);
        }
        for w in &s.words {
            if !first {
                self.raw(" ");
            }
            first = false;
            self.word(w);
        }
        if first {
            // Only redirections.
            let mut redir = Printer::default();
            redir.redirects(&s.redirects);
            self.raw(redir.out.trim_start());
            return;
        }
        self.redirects(&s.redirects);
    }

    /// A body in a compound command, on the same line.
    fn body(&mut self, p: &Program) {
        self.raw(" ");
        self.program(p);
        self.raw("; ");
    }

    fn compound(&mut self, c: &Compound) {
        match c {
            Compound::Brace(p) => {
                self.raw("{ ");
                self.program(p);
                self.raw("; }");
            }
            Compound::Subshell(p) => {
                self.raw("( ");
                self.program(p);
                self.raw(" )");
            }
            Compound::If {
                branches,
                otherwise,
            } => {
                for (i, (cond, body)) in branches.iter().enumerate() {
                    self.raw(if i == 0 { "if " } else { "elif " });
                    self.program(cond);
                    self.raw("; then");
                    self.body(body);
                }
                if let Some(e) = otherwise {
                    self.raw("else");
                    self.body(e);
                }
                self.raw("fi");
            }
            Compound::Loop { until, cond, body } => {
                self.raw(if *until { "until " } else { "while " });
                self.program(cond);
                self.raw("; do");
                self.body(body);
                self.raw("done");
            }
            Compound::For {
                var, words, body, ..
            } => {
                self.raw("for ");
                self.raw(&String::from_utf8_lossy(var));
                if let Some(ws) = words {
                    self.raw(" in");
                    for w in ws {
                        self.raw(" ");
                        self.word(w);
                    }
                }
                self.raw("; do");
                self.body(body);
                self.raw("done");
            }
            Compound::Case { word, arms, .. } => {
                self.raw("case ");
                self.word(word);
                self.raw(" in ");
                for arm in arms {
                    for (i, p) in arm.patterns.iter().enumerate() {
                        if i > 0 {
                            self.raw(" | ");
                        }
                        self.word(p);
                    }
                    self.raw(") ");
                    self.program(&arm.body);
                    self.raw(" ");
                    self.raw(case_end(arm.end));
                    self.raw(" ");
                }
                self.raw("esac");
            }
            Compound::Cond(toks, _) => {
                self.raw("[[ ");
                cond_into(&mut self.out, toks);
                self.raw(" ]]");
            }
            Compound::Arith(w, _) => {
                self.raw("((");
                word_into(&mut self.out, w, Ctx::Raw);
                self.raw("))");
            }
            Compound::ArithFor {
                init,
                cond,
                step,
                body,
                ..
            } => {
                self.raw("for ((");
                arith_for_parts(&mut self.out, [init, cond, step]);
                self.raw(")); do");
                self.body(body);
                self.raw("done");
            }
            Compound::Select {
                var, words, body, ..
            } => {
                self.raw("select ");
                self.raw(&String::from_utf8_lossy(var));
                match words {
                    Some(ws) => {
                        self.raw(" in");
                        for w in ws {
                            self.raw(" ");
                            self.word(w);
                        }
                    }
                    None => self.raw(" in \"$@\""),
                }
                self.raw("; do");
                self.body(body);
                self.raw("done");
            }
            Compound::Time { posix, pipeline } => {
                self.raw(if *posix { "time -p" } else { "time" });
                match pipeline {
                    Some(pl) => {
                        self.raw(" ");
                        self.pipeline(pl);
                    }
                    None => self.raw(" "),
                }
            }
            Compound::Coproc { name, body } => {
                self.raw("coproc ");
                if name != b"COPROC" {
                    self.raw(&String::from_utf8_lossy(name));
                    self.raw(" ");
                }
                self.command(body);
            }
        }
    }

    fn redirects(&mut self, redirs: &[Redirect]) {
        for r in redirs {
            self.raw(" ");
            if let Some(v) = &r.var {
                self.raw("{");
                self.raw(&String::from_utf8_lossy(v));
                self.raw("}");
            }
            if let Some(fd) = r.fd {
                self.raw(&fd.to_string());
            }
            self.raw(redir_op(r.op));
            match &r.target {
                RedirTarget::Word(w) => {
                    if !matches!(r.op, RedirOp::DupIn | RedirOp::DupOut) {
                        self.raw(" ");
                    }
                    self.word(w);
                }
                RedirTarget::HereDoc(_, written) => {
                    self.raw(&String::from_utf8_lossy(written));
                }
            }
        }
    }
}

fn redir_op(op: RedirOp) -> &'static str {
    match op {
        RedirOp::In => "<",
        RedirOp::Out => ">",
        RedirOp::Clobber => ">|",
        RedirOp::Append => ">>",
        RedirOp::ReadWrite => "<>",
        RedirOp::DupIn => "<&",
        RedirOp::DupOut => ">&",
        RedirOp::OutErr => "&>",
        RedirOp::AppendErr => "&>>",
        RedirOp::HereString => "<<<",
        RedirOp::HereDoc => "<<",
    }
}

fn case_end(end: CaseEnd) -> &'static str {
    match end {
        CaseEnd::Break => ";;",
        CaseEnd::FallThrough => ";&",
        CaseEnd::Continue => ";;&",
    }
}

/// The three parts of `for ((...))` as bash keeps them: blanks before
/// each one dropped, an empty one shown as `1`.
fn arith_for_parts(out: &mut String, parts: [&Word; 3]) {
    for (i, w) in parts.into_iter().enumerate() {
        if i > 0 {
            out.push_str("; ");
        }
        let mut t = String::new();
        word_into(&mut t, w, Ctx::Raw);
        let t = t.trim_start_matches([' ', '\t', '\n']);
        out.push_str(if t.is_empty() { "1" } else { t });
    }
}

// ---------------------------------------------------------------------
// `[[ ]]`: the expression tree bash builds, printed back.

enum CondKind<'a> {
    Expr(Box<CondNode<'a>>),
    And(Box<CondNode<'a>>, Box<CondNode<'a>>),
    Or(Box<CondNode<'a>>, Box<CondNode<'a>>),
    /// The operator (`None`: a lone word, shown as `-n word`) and operand.
    Unary(Option<&'a Word>, &'a Word),
    Binary(&'a Word, &'a Word, &'a Word),
}

struct CondNode<'a> {
    kind: CondKind<'a>,
    invert: bool,
}

fn lit_text(w: &Word) -> Option<&[u8]> {
    match w.as_slice() {
        [WordPart::Lit(s)] => Some(s),
        _ => None,
    }
}

fn is_unop(w: &Word) -> bool {
    lit_text(w).is_some_and(|s| {
        s.len() == 2 && s[0] == b'-' && b"abcdefghknoprstuvwxzGLNORS".contains(&s[1])
    })
}

fn is_binop(w: &Word) -> bool {
    lit_text(w).is_some_and(|s| {
        matches!(
            s,
            b"=" | b"=="
                | b"!="
                | b"=~"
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
    })
}

struct CondParser<'a> {
    toks: &'a [CondToken],
    i: usize,
}

impl<'a> CondParser<'a> {
    fn or(&mut self) -> Option<CondNode<'a>> {
        let l = self.and()?;
        if matches!(self.toks.get(self.i), Some(CondToken::Or)) {
            self.i += 1;
            let r = self.or()?;
            return Some(CondNode {
                kind: CondKind::Or(Box::new(l), Box::new(r)),
                invert: false,
            });
        }
        Some(l)
    }

    fn and(&mut self) -> Option<CondNode<'a>> {
        let l = self.term()?;
        if matches!(self.toks.get(self.i), Some(CondToken::And)) {
            self.i += 1;
            let r = self.and()?;
            return Some(CondNode {
                kind: CondKind::And(Box::new(l), Box::new(r)),
                invert: false,
            });
        }
        Some(l)
    }

    fn word(&mut self) -> Option<&'a Word> {
        match self.toks.get(self.i) {
            Some(CondToken::Word(w)) => {
                self.i += 1;
                Some(w)
            }
            _ => None,
        }
    }

    fn term(&mut self) -> Option<CondNode<'a>> {
        let kind = match self.toks.get(self.i)? {
            CondToken::Open => {
                self.i += 1;
                let e = self.or()?;
                if !matches!(self.toks.get(self.i), Some(CondToken::Close)) {
                    return None;
                }
                self.i += 1;
                CondKind::Expr(Box::new(e))
            }
            CondToken::Not => {
                self.i += 1;
                let mut t = self.term()?;
                t.invert = !t.invert;
                return Some(t);
            }
            CondToken::Word(w)
                if is_unop(w) && matches!(self.toks.get(self.i + 1), Some(CondToken::Word(_))) =>
            {
                self.i += 1;
                CondKind::Unary(Some(w), self.word()?)
            }
            CondToken::Word(w) => {
                self.i += 1;
                match self.toks.get(self.i) {
                    Some(CondToken::Word(op)) if is_binop(op) => {
                        self.i += 1;
                        CondKind::Binary(w, op, self.word()?)
                    }
                    _ => CondKind::Unary(None, w),
                }
            }
            _ => return None,
        };
        Some(CondNode {
            kind,
            invert: false,
        })
    }
}

fn cond_node_into(out: &mut String, n: &CondNode) {
    if n.invert {
        out.push_str("! ");
    }
    match &n.kind {
        CondKind::Expr(e) => {
            out.push_str("( ");
            cond_node_into(out, e);
            out.push_str(" )");
        }
        CondKind::And(l, r) | CondKind::Or(l, r) => {
            cond_node_into(out, l);
            out.push_str(if matches!(n.kind, CondKind::And(..)) {
                " && "
            } else {
                " || "
            });
            cond_node_into(out, r);
        }
        CondKind::Unary(op, w) => {
            match op {
                Some(op) => word_into(out, op, Ctx::Normal),
                None => out.push_str("-n"),
            }
            out.push(' ');
            word_into(out, w, Ctx::Normal);
        }
        CondKind::Binary(l, op, r) => {
            word_into(out, l, Ctx::Normal);
            out.push(' ');
            word_into(out, op, Ctx::Normal);
            out.push(' ');
            word_into(out, r, Ctx::Normal);
        }
    }
}

/// The expression of `[[ ]]` as bash prints it (`[[ x ]]` is
/// `[[ -n x ]]`).
fn cond_into(out: &mut String, toks: &[CondToken]) {
    let mut p = CondParser { toks, i: 0 };
    if let Some(n) = p.or()
        && p.i == toks.len()
    {
        cond_node_into(out, &n);
        return;
    }
    // Not an expression bash would have read: the tokens as they are.
    for (i, t) in toks.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        match t {
            CondToken::Word(w) => word_into(out, w, Ctx::Normal),
            CondToken::And => out.push_str("&&"),
            CondToken::Or => out.push_str("||"),
            CondToken::Not => out.push('!'),
            CondToken::Open => out.push('('),
            CondToken::Close => out.push(')'),
        }
    }
}

// ---------------------------------------------------------------------
// bash's layout (`print_cmd.c`), for functions and command substitutions.

const INDENT: usize = 4;

/// How two commands of bash's command tree are joined.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Amp,
    Pipe,
    And,
    Or,
    Semi,
    Newline,
}

enum Kind<'a> {
    Conn(Box<Node<'a>>, Option<Box<Node<'a>>>, Op),
    Cmd(&'a Command),
    /// A bare `time`.
    Null,
}

/// A node of bash's command tree, with the flags of a pipeline.
struct Node<'a> {
    kind: Kind<'a>,
    invert: bool,
    /// `time`, and whether `-p` was given.
    time: Option<bool>,
}

impl<'a> Node<'a> {
    fn new(kind: Kind<'a>) -> Node<'a> {
        Node {
            kind,
            invert: false,
            time: None,
        }
    }
}

/// Joins `first` and `second` as bash's parser does: a `&` after a list
/// of `;` applies to the last command of that list only.
fn connect<'a>(first: Node<'a>, second: Option<Node<'a>>, op: Op) -> Node<'a> {
    let second = second.map(Box::new);
    if op == Op::Amp
        && let Kind::Conn(_, Some(_), Op::Semi) = &first.kind
    {
        /// Replaces the last command of a `;` list with `last & second`.
        fn attach<'a>(n: &mut Node<'a>, second: Option<Box<Node<'a>>>) {
            let Kind::Conn(_, Some(next), Op::Semi) = &mut n.kind else {
                unreachable!()
            };
            if matches!(&next.kind, Kind::Conn(_, Some(_), Op::Semi)) {
                attach(next, second);
            } else {
                let t = std::mem::replace(&mut **next, Node::new(Kind::Null));
                **next = Node::new(Kind::Conn(Box::new(t), second, Op::Amp));
            }
        }
        let mut first = first;
        attach(&mut first, second);
        return first;
    }
    Node::new(Kind::Conn(Box::new(first), second, op))
}

/// The body of a function: the commands in its braces, and the
/// redirections of the braces.
fn split_body(body: &Command, comsub: bool) -> (Option<Node<'_>>, &[Redirect]) {
    match body {
        Command::Compound(c, redirs) if matches!(**c, Compound::Brace(_)) => {
            let Compound::Brace(p) = &**c else {
                unreachable!()
            };
            (list_node(p, comsub), redirs)
        }
        other => (Some(Node::new(Kind::Cmd(other))), &[]),
    }
}

fn list_node(p: &Program, comsub: bool) -> Option<Node<'_>> {
    let mut t: Option<Node> = None;
    let mut sep = Op::Semi;
    for item in p {
        let n = and_or_node(&item.and_or);
        t = Some(match t {
            None => n,
            Some(t) => connect(t, Some(n), sep),
        });
        sep = if item.background {
            Op::Amp
        } else if item.newline && comsub {
            Op::Newline
        } else {
            Op::Semi
        };
    }
    if sep == Op::Amp {
        t = t.map(|t| connect(t, None, Op::Amp));
    }
    t
}

fn and_or_node(ao: &AndOr) -> Node<'_> {
    let mut t = pipeline_node(&ao.first);
    for (c, pl) in &ao.rest {
        let op = match c {
            Connector::And => Op::And,
            Connector::Or => Op::Or,
        };
        t = Node::new(Kind::Conn(
            Box::new(t),
            Some(Box::new(pipeline_node(pl))),
            op,
        ));
    }
    t
}

fn pipeline_node(pl: &Pipeline) -> Node<'_> {
    if let [Command::Compound(c, redirs)] = pl.commands.as_slice()
        && redirs.is_empty()
        && let Compound::Time { posix, pipeline } = &**c
    {
        let mut n = match pipeline {
            Some(p) => pipeline_node(p),
            None => Node::new(Kind::Null),
        };
        n.time = Some(*posix);
        n.invert ^= pl.negate;
        return n;
    }
    let mut cmds = pl.commands.iter();
    let mut t = Node::new(Kind::Cmd(cmds.next().expect("a pipeline has a command")));
    for c in cmds {
        t = Node::new(Kind::Conn(
            Box::new(t),
            Some(Box::new(Node::new(Kind::Cmd(c)))),
            Op::Pipe,
        ));
    }
    t.invert = pl.negate;
    t
}

/// The state of bash's printer.
#[derive(Default)]
struct Layout<'a> {
    out: String,
    indentation: usize,
    skip_this_indent: usize,
    was_heredoc: bool,
    printing_connection: usize,
    printing_comsub: bool,
    inside_function_def: usize,
    deferred_heredocs: Vec<&'a Redirect>,
    posix: bool,
    /// The layout of an exported function's value: one space of
    /// indentation at any depth (bash's `indentation_amount` 0).
    flat: bool,
    /// `--pretty-print`: function definitions without `function`.
    pretty: bool,
}

impl<'a> Layout<'a> {
    /// bash's `indentation_amount`.
    fn amount(&self) -> usize {
        if self.flat { 0 } else { INDENT }
    }

    fn raw(&mut self, s: &str) {
        self.out.push_str(s);
    }

    fn indent(&mut self, n: usize) {
        for _ in 0..n {
            self.out.push(' ');
        }
    }

    fn newline(&mut self, s: &str) {
        self.out.push('\n');
        self.indent(self.indentation);
        self.out.push_str(s);
    }

    fn semicolon(&mut self) {
        if self.out.ends_with('\n') || self.out.ends_with(" &") {
            return;
        }
        self.out.push(';');
    }

    fn word(&mut self, w: &Word) {
        word_into(&mut self.out, w, Ctx::Normal);
    }

    fn list_node(&self, p: &'a Program) -> Option<Node<'a>> {
        list_node(p, self.printing_comsub)
    }

    /// `make_command_string_internal`.
    fn node(&mut self, n: Option<&Node<'a>>) {
        let Some(n) = n else {
            return;
        };
        if self.skip_this_indent > 0 {
            self.skip_this_indent -= 1;
        } else {
            self.indent(self.indentation);
        }
        if let Some(posix) = n.time {
            self.raw("time ");
            if posix {
                self.raw("-p ");
            }
        }
        if n.invert {
            self.raw("! ");
        }
        match &n.kind {
            Kind::Null => {}
            Kind::Cmd(c) => self.command(c),
            Kind::Conn(first, second, op) => {
                self.skip_this_indent += 1;
                self.printing_connection += 1;
                self.node(Some(first));
                match op {
                    Op::Amp | Op::Pipe => {
                        self.print_deferred_heredocs(if *op == Op::Amp { " &" } else { " |" });
                        if *op != Op::Amp || second.is_some() {
                            self.raw(" ");
                            self.skip_this_indent += 1;
                        }
                    }
                    Op::And | Op::Or => {
                        self.print_deferred_heredocs(if *op == Op::And { " && " } else { " || " });
                        if second.is_some() {
                            self.skip_this_indent += 1;
                        }
                    }
                    Op::Semi | Op::Newline => {
                        let c = if *op == Op::Semi { ';' } else { '\n' };
                        let s = if self.printing_comsub { c } else { ';' };
                        let was_newline =
                            self.deferred_heredocs.is_empty() && !self.was_heredoc && c == '\n';
                        if self.deferred_heredocs.is_empty() {
                            if !self.was_heredoc {
                                self.out.push(s);
                            } else {
                                self.was_heredoc = false;
                            }
                        } else {
                            let s = if self.inside_function_def > 0 {
                                ""
                            } else {
                                ";"
                            };
                            self.print_deferred_heredocs(s);
                        }
                        // A newline in a command substitution stays one,
                        // but is not doubled.
                        if self.inside_function_def > 0
                            || (self.printing_comsub && c == '\n' && !was_newline)
                        {
                            self.raw("\n");
                        } else {
                            if c == ';' {
                                self.raw(" ");
                            }
                            if second.is_some() {
                                self.skip_this_indent += 1;
                            }
                        }
                    }
                }
                self.node(second.as_deref());
                if self.printing_connection == 1 {
                    self.pdh("");
                }
                self.printing_connection -= 1;
            }
        }
    }

    fn command(&mut self, c: &'a Command) {
        match c {
            Command::Simple(s) => self.simple(s),
            Command::Compound(comp, redirs) => {
                self.compound(comp);
                if !redirs.is_empty() {
                    self.raw(" ");
                    self.redirection_list(redirs);
                }
            }
            Command::FuncDef(name, body, _) => self.function_def(name, body),
        }
    }

    fn function_def(&mut self, name: &[u8], body: &'a Command) {
        let name = String::from_utf8_lossy(name);
        if !self.pretty && (!self.posix || !valid_function_name(name.as_bytes(), true)) {
            self.raw("function ");
        }
        self.raw(&name);
        self.raw(" () \n");
        self.indent(self.indentation);
        self.raw("{ \n");
        self.inside_function_def += 1;
        self.indentation += self.amount();
        let (inner, redirs) = split_body(body, self.printing_comsub);
        self.node(inner.as_ref());
        self.pdh("");
        self.indentation -= self.amount();
        self.inside_function_def -= 1;
        if redirs.is_empty() {
            self.newline("}");
            self.was_heredoc = false;
        } else {
            self.newline("} ");
            self.redirection_list(redirs);
        }
    }

    fn simple(&mut self, s: &'a SimpleCommand) {
        let mut first = true;
        for a in &s.assigns {
            if !first {
                self.raw(" ");
            }
            first = false;
            assign_into(&mut self.out, a);
        }
        for w in &s.words {
            if !first {
                self.raw(" ");
            }
            first = false;
            self.word(w);
        }
        if !s.redirects.is_empty() {
            if !first {
                self.raw(" ");
            }
            self.redirection_list(&s.redirects);
        }
    }

    fn pdh(&mut self, s: &str) {
        if !self.deferred_heredocs.is_empty() {
            self.print_deferred_heredocs(s);
        }
    }

    fn print_deferred_heredocs(&mut self, s: &str) {
        let shown = !s.is_empty() && s != ";";
        if shown {
            self.raw(s);
        }
        if !self.deferred_heredocs.is_empty() {
            let hds = std::mem::take(&mut self.deferred_heredocs);
            self.heredoc_bodies(&hds);
            if shown {
                self.raw(" ");
            }
            self.was_heredoc = true;
        }
    }

    fn heredoc_bodies(&mut self, hds: &[&Redirect]) {
        self.raw("\n");
        for r in hds {
            if let RedirTarget::HereDoc(body, written) = &r.target {
                self.raw(&String::from_utf8_lossy(&body.borrow().text));
                let (_, delim, _) = heredoc_delim(written);
                self.raw(&delim);
            }
            self.raw("\n");
        }
        self.was_heredoc = true;
    }

    fn redirection_list(&mut self, redirs: &'a [Redirect]) {
        let mut heredocs = Vec::new();
        self.was_heredoc = false;
        for (i, r) in redirs.iter().enumerate() {
            if let RedirTarget::HereDoc(_, written) = &r.target {
                self.redir_var(r, 0);
                let (strip, delim, quoted) = heredoc_delim(written);
                self.raw(if strip { "<<-" } else { "<<" });
                if quoted {
                    single_quote(&mut self.out, delim.as_bytes());
                } else {
                    self.raw(&delim);
                }
                heredocs.push(r);
            } else {
                self.redirection(r);
            }
            if i + 1 < redirs.len() {
                self.raw(" ");
            }
        }
        if !heredocs.is_empty() {
            if self.printing_connection > 0 {
                self.deferred_heredocs = heredocs;
            } else {
                self.heredoc_bodies(&heredocs);
            }
        }
    }

    /// `{name}`, or the descriptor when it is not `default`.
    fn redir_var(&mut self, r: &Redirect, default: i32) {
        if let Some(v) = &r.var {
            self.raw("{");
            self.raw(&String::from_utf8_lossy(v));
            self.raw("}");
        } else if let Some(fd) = r.fd
            && fd != default
        {
            self.raw(&fd.to_string());
        }
    }

    /// `{name}`, or the descriptor, always shown.
    fn redir_fd(&mut self, r: &Redirect, default: i32) {
        if let Some(v) = &r.var {
            self.raw("{");
            self.raw(&String::from_utf8_lossy(v));
            self.raw("}");
        } else {
            self.raw(&r.fd.unwrap_or(default).to_string());
        }
    }

    fn redirection(&mut self, r: &Redirect) {
        let RedirTarget::Word(w) = &r.target else {
            return;
        };
        let (default, op) = match r.op {
            RedirOp::In => (0, "< "),
            RedirOp::Out => (1, "> "),
            RedirOp::Clobber => (1, ">| "),
            RedirOp::Append => (1, ">> "),
            RedirOp::ReadWrite => (0, "<> "),
            RedirOp::HereString => (0, "<<< "),
            RedirOp::OutErr | RedirOp::AppendErr => {
                self.raw(if r.op == RedirOp::OutErr {
                    "&> "
                } else {
                    "&>> "
                });
                self.word(w);
                return;
            }
            RedirOp::DupIn | RedirOp::DupOut => {
                let (default, op) = if r.op == RedirOp::DupIn {
                    (0, "<&")
                } else {
                    (1, ">&")
                };
                let lit = lit_text(w);
                let digits = |s: &[u8]| !s.is_empty() && s.iter().all(u8::is_ascii_digit);
                match lit {
                    Some(s) if digits(s) => {
                        self.redir_fd(r, default);
                        self.raw(op);
                        self.raw(&String::from_utf8_lossy(s));
                    }
                    Some(b"-") => {
                        self.redir_fd(r, default);
                        self.raw(">&-");
                    }
                    Some(s) if s.ends_with(b"-") && digits(&s[..s.len() - 1]) => {
                        self.redir_fd(r, default);
                        self.raw(op);
                        self.raw(&String::from_utf8_lossy(s));
                    }
                    _ => {
                        let mut text = String::new();
                        word_into(&mut text, w, Ctx::Normal);
                        if text.ends_with('-') {
                            self.redir_fd(r, default);
                        } else {
                            self.redir_var(r, default);
                        }
                        self.raw(op);
                        self.raw(&text);
                    }
                }
                return;
            }
            RedirOp::HereDoc => return,
        };
        self.redir_var(r, default);
        self.raw(op);
        self.word(w);
    }

    fn compound(&mut self, c: &'a Compound) {
        match c {
            Compound::Brace(p) => self.group(p),
            Compound::Subshell(p) => {
                self.raw("( ");
                self.skip_this_indent += 1;
                let n = self.list_node(p);
                self.node(n.as_ref());
                self.pdh("");
                self.raw(" )");
                self.was_heredoc = false;
            }
            Compound::If {
                branches,
                otherwise,
            } => self.if_command(branches, otherwise.as_ref()),
            Compound::Loop { until, cond, body } => {
                self.raw(if *until { "until " } else { "while " });
                self.skip_this_indent += 1;
                let n = self.list_node(cond);
                self.node(n.as_ref());
                self.pdh("");
                self.semicolon();
                if self.was_heredoc {
                    self.indent(self.indentation);
                    self.raw("do\n");
                    self.was_heredoc = false;
                } else {
                    self.raw(" do\n");
                }
                self.indentation += self.amount();
                let n = self.list_node(body);
                self.node(n.as_ref());
                self.pdh("");
                self.indentation -= self.amount();
                self.semicolon();
                self.newline("done");
            }
            Compound::For {
                var, words, body, ..
            }
            | Compound::Select {
                var, words, body, ..
            } => {
                self.raw(if matches!(c, Compound::For { .. }) {
                    "for "
                } else {
                    "select "
                });
                self.raw(&String::from_utf8_lossy(var));
                self.raw(" in ");
                match words {
                    Some(ws) => {
                        for (i, w) in ws.iter().enumerate() {
                            if i > 0 {
                                self.raw(" ");
                            }
                            self.word(w);
                        }
                    }
                    None => self.raw("\"$@\""),
                }
                self.raw(";");
                self.loop_body(body);
            }
            Compound::ArithFor {
                init,
                cond,
                step,
                body,
                ..
            } => {
                self.raw("for ((");
                arith_for_parts(&mut self.out, [init, cond, step]);
                self.raw("))");
                self.loop_body(body);
            }
            Compound::Case { word, arms, .. } => {
                self.raw("case ");
                self.word(word);
                self.raw(" in ");
                if !arms.is_empty() {
                    self.case_clauses(arms);
                }
                self.newline("esac");
            }
            Compound::Cond(toks, _) => {
                self.raw("[[ ");
                cond_into(&mut self.out, toks);
                self.raw(" ]]");
            }
            Compound::Arith(w, _) => {
                self.raw("((");
                word_into(&mut self.out, w, Ctx::Raw);
                self.raw("))");
            }
            Compound::Time { posix, pipeline } => {
                self.raw("time ");
                if *posix {
                    self.raw("-p ");
                }
                if let Some(pl) = pipeline {
                    self.skip_this_indent += 1;
                    let n = pipeline_node(pl);
                    self.node(Some(&n));
                }
            }
            Compound::Coproc { name, body } => {
                self.raw("coproc ");
                if !matches!(**body, Command::Simple(_)) {
                    self.raw(&String::from_utf8_lossy(name));
                    self.raw(" ");
                }
                self.skip_this_indent += 1;
                let n = Node::new(Kind::Cmd(body));
                self.node(Some(&n));
            }
        }
    }

    /// `do`, the body and `done` of `for` and `select`.
    fn loop_body(&mut self, body: &'a Program) {
        self.newline("do\n");
        self.indentation += self.amount();
        let n = self.list_node(body);
        self.node(n.as_ref());
        self.pdh("");
        self.semicolon();
        self.indentation -= self.amount();
        self.newline("done");
    }

    fn group(&mut self, p: &'a Program) {
        self.raw("{ ");
        if self.inside_function_def == 0 {
            self.skip_this_indent += 1;
        } else {
            self.raw("\n");
            self.indentation += self.amount();
        }
        let n = self.list_node(p);
        self.node(n.as_ref());
        self.pdh("");
        if self.inside_function_def > 0 {
            self.raw("\n");
            self.indentation -= self.amount();
            self.indent(self.indentation);
        } else {
            self.semicolon();
            self.raw(" ");
        }
        self.raw("}");
        self.was_heredoc = false;
    }

    /// `if`; an `elif` is an `if` in the `else` part, as bash keeps it.
    fn if_command(&mut self, branches: &'a [(Program, Program)], otherwise: Option<&'a Program>) {
        let Some(((cond, body), rest)) = branches.split_first() else {
            return;
        };
        self.raw("if ");
        self.skip_this_indent += 1;
        let n = self.list_node(cond);
        self.node(n.as_ref());
        self.pdh("");
        self.semicolon();
        if self.was_heredoc {
            self.indent(self.amount());
            self.raw("then\n");
            self.was_heredoc = false;
        } else {
            self.raw(" then\n");
        }
        self.indentation += self.amount();
        let n = self.list_node(body);
        self.node(n.as_ref());
        self.pdh("");
        self.indentation -= self.amount();
        if !rest.is_empty() || otherwise.is_some() {
            self.semicolon();
            self.newline("else\n");
            self.indentation += self.amount();
            if rest.is_empty() {
                let n = otherwise.and_then(|e| self.list_node(e));
                self.node(n.as_ref());
            } else {
                if self.skip_this_indent > 0 {
                    self.skip_this_indent -= 1;
                } else {
                    self.indent(self.indentation);
                }
                self.if_command(rest, otherwise);
            }
            self.pdh("");
            self.indentation -= self.amount();
        }
        self.semicolon();
        self.newline("fi");
    }

    fn case_clauses(&mut self, arms: &'a [CaseArm]) {
        self.indentation += self.amount();
        for (i, arm) in arms.iter().enumerate() {
            if !self.printing_comsub || i > 0 {
                self.newline("");
            }
            if arm.patterns.first().and_then(lit_text) == Some(b"esac") {
                self.raw("(");
            }
            for (i, p) in arm.patterns.iter().enumerate() {
                if i > 0 {
                    self.raw(" | ");
                }
                self.word(p);
            }
            self.raw(")\n");
            self.indentation += self.amount();
            let n = self.list_node(&arm.body);
            self.node(n.as_ref());
            self.indentation -= self.amount();
            self.pdh("");
            self.newline(case_end(arm.end));
        }
        self.indentation -= self.amount();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::Parser;

    fn parse(src: &str) -> Program {
        let mut p = Parser::new(src.as_bytes());
        let mut all = Vec::new();
        while let Some(prog) = p.next_command().unwrap() {
            all.extend(prog);
        }
        all
    }

    #[test]
    fn one_line() {
        for (src, want) in [
            ("sleep 1 | cat", "sleep 1 | cat"),
            ("(exit 3)", "( exit 3 )"),
            ("a && b || ! c", "a && b || ! c"),
            ("{ a; b; }", "{ a; b; }"),
            (
                "while true; do sleep 1; done",
                "while true; do sleep 1; done",
            ),
            (
                "echo \"$x y\" 'a b' >out 2>&1",
                "echo \"$x y\" 'a b' > out 2>&1",
            ),
            (
                "for i in 1 2; do echo $i; done",
                "for i in 1 2; do echo $i; done",
            ),
            ("if a; then b; else c; fi", "if a; then b; else c; fi"),
            ("x=$(echo hi) y=${z:-w}", "x=$(echo hi) y=${z:-w}"),
        ] {
            assert_eq!(program(&parse(src)), want, "{src}");
        }
    }

    #[test]
    fn declare_f() {
        let prog = parse(
            "f() { echo hi; if true; then x; fi; case $x in a|b) y;; *) z;; esac; ( sub ); { g; } > o; }",
        );
        let Command::FuncDef(name, body, _) = &prog[0].and_or.first.commands[0] else {
            panic!()
        };
        assert_eq!(
            function(name, body),
            "f () \n{ \n    echo hi;\n    if true; then\n        x;\n    fi;\n    case $x in \n        a | b)\n            y\n        ;;\n        *)\n            z\n        ;;\n    esac;\n    ( sub );\n    { \n        g\n    } > o\n}\n"
        );
    }
}
