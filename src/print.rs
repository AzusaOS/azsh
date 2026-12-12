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
//! The text is equivalent to the source, not identical: quoting is
//! normalized and comments are gone.

use crate::ast::*;

/// The text of a list on one line (`a; b && c &`).
pub fn program(p: &Program) -> String {
    let mut pr = Printer::inline();
    pr.program(p);
    pr.finish()
}

/// The text of an and-or list on one line.
pub fn and_or(ao: &AndOr) -> String {
    let mut pr = Printer::inline();
    pr.and_or(ao);
    pr.finish()
}

/// The text of a pipeline on one line.
pub fn pipeline(pl: &Pipeline) -> String {
    let mut pr = Printer::inline();
    pr.pipeline(pl);
    pr.finish()
}

/// The text of a command on one line.
pub fn command(c: &Command) -> String {
    let mut pr = Printer::inline();
    pr.command(c);
    pr.finish()
}

/// The text of a compound command on one line, without redirections.
pub fn compound(c: &Compound) -> String {
    let mut pr = Printer::inline();
    pr.compound(c);
    pr.finish()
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
    let mut pr = Printer::inline();
    pr.out = std::mem::take(out);
    pr.simple(c);
    *out = pr.finish();
}

/// The text of a word, quoted as written.
pub fn word(w: &Word) -> String {
    let mut pr = Printer::inline();
    pr.word(w);
    pr.finish()
}

/// The head of a `for` loop as `$BASH_COMMAND` shows it: `for i in a b`.
pub fn for_head(keyword: &str, var: &[u8], words: Option<&[Word]>) -> String {
    let mut pr = Printer::inline();
    pr.raw(keyword);
    pr.raw(" ");
    pr.raw(&String::from_utf8_lossy(var));
    pr.raw(" in");
    match words {
        Some(ws) => {
            for w in ws {
                pr.raw(" ");
                pr.word(w);
            }
        }
        None => pr.raw(" \"$@\""),
    }
    pr.finish()
}

/// The head of a `case` command as `$BASH_COMMAND` shows it (`case x in `,
/// with bash's trailing space).
pub fn case_head(w: &Word) -> String {
    let mut pr = Printer::inline();
    pr.raw("case ");
    pr.word(w);
    pr.raw(" in ");
    pr.finish()
}

/// Appends an expression of `for ((...))` as `$BASH_COMMAND` shows it:
/// `((i<2))`.
pub fn arith_part_into(out: &mut String, w: &Word) {
    let mut pr = Printer::inline();
    pr.word_parts(w, true);
    out.push_str("((");
    out.push_str(pr.finish().trim());
    out.push_str("))");
}

/// A function as `declare -f` prints it, with a final newline.
pub fn function(name: &[u8], body: &Command) -> String {
    let mut pr = Printer::multiline();
    pr.raw(&String::from_utf8_lossy(name));
    pr.raw(" () ");
    pr.newline();
    pr.function_body(body);
    pr.newline();
    pr.finish()
}

/// A function's value as bash exports it (`BASH_FUNC_name%%`): `() { `
/// then the body with one space of indentation at every level.
pub fn function_export(body: &Command) -> String {
    let mut pr = Printer::multiline();
    pr.flat = true;
    pr.function_body(body);
    let s = pr.finish();
    let s = s
        .strip_prefix("{ \n")
        .map_or(s.clone(), |r| format!("{{ {r}"));
    format!("() {s}")
}

struct Printer {
    out: String,
    /// One line (`;` between commands), or bash's indented layout.
    multiline: bool,
    indent: usize,
    /// Here-document bodies to write after the current line.
    heredocs: Vec<String>,
    /// Here-document bodies were just written: bash puts no `;` after
    /// the next command either.
    after_heredoc: bool,
    /// One space of indentation at any depth, as in exported functions.
    flat: bool,
}

impl Printer {
    fn inline() -> Printer {
        Printer {
            out: String::new(),
            multiline: false,
            indent: 0,
            heredocs: Vec::new(),
            after_heredoc: false,
            flat: false,
        }
    }

    fn multiline() -> Printer {
        Printer {
            multiline: true,
            ..Printer::inline()
        }
    }

    fn finish(self) -> String {
        self.out
    }

    fn raw(&mut self, s: &str) {
        self.out.push_str(s);
    }

    fn newline(&mut self) {
        self.out.push('\n');
        let heredocs = std::mem::take(&mut self.heredocs);
        for h in &heredocs {
            self.out.push_str(h);
        }
        // bash leaves an empty line after here-document bodies.
        if !heredocs.is_empty() {
            self.out.push('\n');
            self.after_heredoc = true;
        }
    }

    /// `;` ending a command before a new line, except after a
    /// here-document (its body follows instead).
    fn semicolon(&mut self) {
        // bash also leaves it out after the command that follows one.
        let after = std::mem::take(&mut self.after_heredoc);
        if self.heredocs.is_empty() && !after {
            self.out.push(';');
        }
    }

    fn pad(&mut self) {
        if self.flat {
            if self.indent > 0 {
                self.out.push(' ');
            }
            return;
        }
        for _ in 0..self.indent {
            self.out.push_str("    ");
        }
    }

    /// Between two commands of a list: `; ` on one line, a new line
    /// otherwise (`;` only before a newline when `semi`).
    fn separator(&mut self, semi: bool) {
        if self.multiline {
            if semi {
                self.semicolon();
            }
            self.newline();
            self.pad();
        } else {
            self.out.push_str("; ");
        }
    }

    /// A function's body: bash puts one that is not a `{ ... }` group
    /// in one.
    fn function_body(&mut self, body: &Command) {
        if matches!(body, Command::Compound(c, _) if matches!(**c, Compound::Brace(_)))
            || !self.multiline
        {
            self.command(body);
            return;
        }
        self.raw("{ ");
        self.indent += 1;
        self.newline();
        self.pad();
        self.command(body);
        self.indent -= 1;
        self.newline();
        self.raw("}");
    }

    /// A list, one command per line in multiline mode, each but the last
    /// ending with `;` as bash prints them.
    fn list_lines(&mut self, p: &Program) {
        for (i, item) in p.iter().enumerate() {
            if i > 0 {
                self.separator(!p[i - 1].background);
            }
            self.and_or(&item.and_or);
            if item.background {
                self.raw(" &");
            }
        }
    }

    fn program(&mut self, p: &Program) {
        if self.multiline {
            self.list_lines(p);
            return;
        }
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
                if self.multiline {
                    self.newline();
                    self.pad();
                }
                self.function_body(body);
            }
            Command::Compound(c, redirs) => {
                self.compound(c);
                self.redirects(redirs);
            }
        }
    }

    fn simple(&mut self, s: &SimpleCommand) {
        let mut first = true;
        let mut space = |p: &mut Printer| {
            if !first {
                p.raw(" ");
            }
            first = false;
        };
        for a in &s.assigns {
            space(self);
            self.assign(a);
        }
        for w in &s.words {
            space(self);
            self.word(w);
        }
        if first {
            // Only redirections.
            let mut redir = Printer::inline();
            redir.redirects(&s.redirects);
            self.raw(redir.out.trim_start());
            self.heredocs.append(&mut redir.heredocs);
            return;
        }
        self.redirects(&s.redirects);
    }

    /// A body in a compound command: indented on lines of its own, or on
    /// the same line.
    fn body(&mut self, p: &Program) {
        if self.multiline {
            self.indent += 1;
            self.newline();
            self.pad();
            self.list_lines(p);
            self.indent -= 1;
            self.semicolon();
            self.newline();
            self.pad();
        } else {
            self.raw(" ");
            self.program(p);
            self.raw("; ");
        }
    }

    /// `if`, laid out as bash does: an `elif` becomes an `if` nested in
    /// the `else`.
    fn if_chain(&mut self, branches: &[(Program, Program)], otherwise: Option<&Program>) {
        let Some(((cond, body), rest)) = branches.split_first() else {
            return;
        };
        self.raw("if ");
        self.program(cond);
        self.raw("; then");
        self.body(body);
        if !rest.is_empty() {
            self.raw("else");
            self.indent += 1;
            self.newline();
            self.pad();
            self.if_chain(rest, otherwise);
            self.indent -= 1;
            self.semicolon();
            self.newline();
            self.pad();
        } else if let Some(e) = otherwise {
            self.raw("else");
            self.body(e);
        }
        self.raw("fi");
    }

    /// The end of a loop head: `; do`, or `;`, a new line and `do`.
    fn loop_do(&mut self) {
        if self.multiline {
            self.raw(";");
            self.newline();
            self.pad();
            self.raw("do");
        } else {
            self.raw("; do");
        }
    }

    fn compound(&mut self, c: &Compound) {
        match c {
            Compound::Brace(p) => {
                if self.multiline {
                    self.raw("{ ");
                    self.indent += 1;
                    self.newline();
                    self.pad();
                    self.list_lines(p);
                    self.indent -= 1;
                    self.newline();
                    self.pad();
                    self.raw("}");
                } else {
                    self.raw("{ ");
                    self.program(p);
                    self.raw("; }");
                }
            }
            Compound::Subshell(p) => {
                let mut inner = Printer::inline();
                inner.program(p);
                self.raw("( ");
                self.raw(&inner.out);
                self.raw(" )");
            }
            Compound::If {
                branches,
                otherwise,
            } => {
                if self.multiline {
                    self.if_chain(branches, otherwise.as_ref());
                    return;
                }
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
                self.loop_do();
                self.body(body);
                self.raw("done");
            }
            Compound::Case { word, arms, .. } => {
                self.raw("case ");
                self.word(word);
                self.raw(" in ");
                for arm in arms {
                    if self.multiline {
                        self.indent += 1;
                        self.newline();
                        self.pad();
                    }
                    for (i, p) in arm.patterns.iter().enumerate() {
                        if i > 0 {
                            self.raw(" | ");
                        }
                        self.word(p);
                    }
                    self.raw(")");
                    if self.multiline {
                        self.indent += 1;
                        self.newline();
                        if !arm.body.is_empty() {
                            self.pad();
                        }
                        self.list_lines(&arm.body);
                        self.indent -= 1;
                        self.newline();
                        self.pad();
                        self.indent -= 1;
                    } else {
                        self.raw(" ");
                        self.program(&arm.body);
                        self.raw(" ");
                    }
                    self.raw(match arm.end {
                        CaseEnd::Break => ";;",
                        CaseEnd::FallThrough => ";&",
                        CaseEnd::Continue => ";;&",
                    });
                    if !self.multiline {
                        self.raw(" ");
                    }
                }
                if self.multiline {
                    self.newline();
                    self.pad();
                }
                self.raw("esac");
            }
            Compound::Cond(toks, _) => {
                self.raw("[[");
                for t in toks {
                    self.raw(" ");
                    match t {
                        CondToken::Word(w) => self.word(w),
                        CondToken::And => self.raw("&&"),
                        CondToken::Or => self.raw("||"),
                        CondToken::Not => self.raw("!"),
                        CondToken::Open => self.raw("("),
                        CondToken::Close => self.raw(")"),
                    }
                }
                self.raw(" ]]");
            }
            Compound::Arith(w, _) => {
                self.raw("((");
                self.word_parts(w, true);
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
                for (i, w) in [init, cond, step].into_iter().enumerate() {
                    if i > 0 {
                        self.raw("; ");
                    }
                    if w.is_empty() {
                        // As bash shows an empty part.
                        self.raw("1");
                    } else {
                        // As written, without the blanks it starts with.
                        let mut part = Printer::inline();
                        part.word_parts(w, true);
                        self.raw(part.out.trim_start());
                    }
                }
                if self.multiline {
                    self.raw("))");
                    self.newline();
                    self.pad();
                    self.raw("do");
                } else {
                    self.raw(")); do");
                }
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
                self.loop_do();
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
            let op = match r.op {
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
            };
            self.raw(op);
            match &r.target {
                RedirTarget::Word(w) => {
                    if !matches!(r.op, RedirOp::DupIn | RedirOp::DupOut) {
                        self.raw(" ");
                    }
                    self.word(w);
                }
                RedirTarget::HereDoc(body, written) => {
                    let body = body.borrow();
                    let written = String::from_utf8_lossy(written);
                    self.raw(&written);
                    if self.multiline {
                        // The delimiter: what was written, quotes removed.
                        let delim: String = written
                            .trim_start_matches('-')
                            .chars()
                            .filter(|c| !matches!(c, '\'' | '"' | '\\'))
                            .collect();
                        let quoted = delim.len() != written.trim_start_matches('-').len();
                        let mut text = Printer::inline();
                        for p in body.iter() {
                            match p {
                                // `\$` in an unquoted body stays escaped.
                                WordPart::Quoted(q) if !quoted => {
                                    for c in String::from_utf8_lossy(q).chars() {
                                        if matches!(c, '$' | '`' | '\\') {
                                            text.out.push('\\');
                                        }
                                        text.out.push(c);
                                    }
                                }
                                p => text.word_parts(std::slice::from_ref(p), true),
                            }
                        }
                        let mut t = text.out;
                        if !t.is_empty() && !t.ends_with('\n') {
                            t.push('\n');
                        }
                        t.push_str(&delim);
                        t.push('\n');
                        self.heredocs.push(t);
                    }
                }
            }
        }
    }

    fn word(&mut self, w: &Word) {
        self.word_parts(w, false);
    }

    /// The parts of a word. `raw`: in a here-document, `((...))` or
    /// double quotes, where quoted text is written as is.
    fn word_parts(&mut self, w: &[WordPart], raw: bool) {
        for part in w {
            match part {
                WordPart::Lit(s) => self.raw(&String::from_utf8_lossy(s)),
                WordPart::Quoted(s) => {
                    if raw {
                        self.raw(&String::from_utf8_lossy(s));
                    } else {
                        self.quoted(s);
                    }
                }
                WordPart::DQuote(parts) => {
                    if !raw {
                        self.raw("\"");
                    }
                    for p in parts {
                        match p {
                            WordPart::Quoted(s) | WordPart::Lit(s) => {
                                let mut t = String::new();
                                let text = String::from_utf8_lossy(s);
                                let mut chars = text.chars().peekable();
                                while let Some(c) = chars.next() {
                                    // A backslash before an ordinary
                                    // character stands for itself.
                                    let escape = match c {
                                        '"' | '$' | '`' => true,
                                        '\\' => chars.peek().is_none_or(|n| {
                                            matches!(n, '"' | '\\' | '$' | '`' | '\n')
                                        }),
                                        _ => false,
                                    };
                                    if !raw && escape {
                                        t.push('\\');
                                    }
                                    t.push(c);
                                }
                                self.raw(&t);
                            }
                            other => self.word_parts(std::slice::from_ref(other), true),
                        }
                    }
                    if !raw {
                        self.raw("\"");
                    }
                }
                WordPart::Tilde(user) => {
                    self.raw("~");
                    self.raw(&String::from_utf8_lossy(user));
                }
                WordPart::Param(p) => self.param(p),
                WordPart::CmdSub(p) => {
                    self.raw("$(");
                    let mut inner = Printer::inline();
                    inner.program(p);
                    self.raw(&inner.out);
                    self.raw(")");
                }
                WordPart::Arith(e) => {
                    self.raw("$((");
                    self.word_parts(e, true);
                    self.raw("))");
                }
                WordPart::OldArith(e) => {
                    self.raw("$[");
                    self.word_parts(e, true);
                    self.raw("]");
                }
                WordPart::Assign(a) => self.assign(a),
                WordPart::ProcSub(write, p) => {
                    self.raw(if *write { ">(" } else { "<(" });
                    let mut inner = Printer::inline();
                    inner.program(p);
                    self.raw(&inner.out);
                    self.raw(")");
                }
            }
        }
    }

    fn quoted(&mut self, s: &[u8]) {
        if s.is_empty() {
            self.raw("''");
            return;
        }
        // One character: `\c` for those scripts usually escape so,
        // `'c'` for the others (the source form is not kept).
        if s.len() == 1 && matches!(s[0], b' ' | b'"' | b'\'' | b'\\' | b'$' | b'`') {
            self.raw("\\");
            self.raw(&String::from_utf8_lossy(s));
            return;
        }
        let mut t = String::from("'");
        for c in String::from_utf8_lossy(s).chars() {
            if c == '\'' {
                t.push_str("'\\''");
            } else {
                t.push(c);
            }
        }
        t.push('\'');
        self.raw(&t);
    }

    /// `name=value`, `name[sub]+=value`, `name=(a [k]=v)`.
    fn assign(&mut self, a: &Assign) {
        self.raw(&String::from_utf8_lossy(&a.name));
        if let Some(idx) = &a.index {
            self.raw("[");
            self.word(idx);
            self.raw("]");
        }
        self.raw(if a.append { "+=" } else { "=" });
        match &a.value {
            AssignValue::Scalar(w) => self.word(w),
            AssignValue::Array(items) => {
                self.raw("(");
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        self.raw(" ");
                    }
                    if let Some(k) = &it.key {
                        self.raw("[");
                        self.word(k);
                        self.raw(if it.append { "]+=" } else { "]=" });
                    }
                    self.word(&it.value);
                }
                self.raw(")");
            }
        }
    }

    fn param(&mut self, p: &Param) {
        let name = String::from_utf8_lossy(&p.name).into_owned();
        let sub = |pr: &mut Printer| match &p.index {
            None => {}
            Some(Subscript::At) => pr.raw("[@]"),
            Some(Subscript::Star) => pr.raw("[*]"),
            Some(Subscript::Expr(w)) => {
                pr.raw("[");
                pr.word(w);
                pr.raw("]");
            }
        };
        if p.op == ParamOp::Plain && p.index.is_none() && !p.indirect && !p.braced {
            self.raw("$");
            self.raw(&name);
            return;
        }
        let bang = if p.indirect { "!" } else { "" };
        let (op, w): (String, Option<&Word>) = match &p.op {
            ParamOp::Plain => (String::new(), None),
            ParamOp::Length => {
                self.raw("${#");
                self.raw(&name);
                sub(self);
                self.raw("}");
                return;
            }
            ParamOp::Names(at) => {
                self.raw("${!");
                self.raw(&name);
                self.raw(if *at { "@}" } else { "*}" });
                return;
            }
            ParamOp::Bad(text) => {
                self.raw(&String::from_utf8_lossy(text));
                return;
            }
            ParamOp::Keys => {
                self.raw("${!");
                self.raw(&name);
                sub(self);
                self.raw("}");
                return;
            }
            ParamOp::Substring(off, len) => {
                self.raw("${");
                self.raw(bang);
                self.raw(&name);
                sub(self);
                self.raw(":");
                self.word_parts(off, true);
                if let Some(l) = len {
                    self.raw(":");
                    self.word_parts(l, true);
                }
                self.raw("}");
                return;
            }
            ParamOp::Replace(mode, pat, rep) => {
                self.raw("${");
                self.raw(bang);
                self.raw(&name);
                sub(self);
                self.raw(match mode {
                    ReplaceMode::First => "/",
                    ReplaceMode::All => "//",
                    ReplaceMode::Prefix => "/#",
                    ReplaceMode::Suffix => "/%",
                });
                self.word(pat);
                if let Some(r) = rep {
                    self.raw("/");
                    self.word(r);
                }
                self.raw("}");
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
        self.raw("${");
        self.raw(bang);
        self.raw(&name);
        sub(self);
        self.raw(&op);
        if let Some(w) = w {
            self.word(w);
        }
        self.raw("}");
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
