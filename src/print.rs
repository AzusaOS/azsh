//! Turns the syntax tree back into shell text, the way bash shows parsed
//! commands: the text of a job for `jobs`, `$BASH_COMMAND`, functions for
//! `declare -f`, `type` and the environment (`export -f`), and
//! `--pretty-print`.
//!
//! Written from the observed behaviour described in `docs/spec/print.md`.
//! In short, there are two ways of laying out a list:
//!
//! - inside a function, every command of a list goes on a line of its own,
//!   indented by four spaces per level, and `{ ... }` spreads over lines;
//! - elsewhere ("plain"), the commands of a list are joined with `; ` and
//!   only `if`, loops and `case` take several lines.
//!
//! A command substitution is laid out again from scratch in the plain way,
//! keeping the line breaks that separated its commands. Here-document
//! bodies are held back until the printer reaches a point where a line
//! may end; writing them there makes the next `;` disappear, as in bash.

use crate::ast::*;

/// How lists and groups are laid out.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// One command per line (a function body).
    Func,
    /// Commands joined on one line.
    Plain,
}

/// A here-document waiting to be written: its body and the delimiter line.
struct HereDoc {
    text: Vec<u8>,
    delim: Vec<u8>,
}

/// The state of one printing pass.
struct Printer {
    out: Vec<u8>,
    layout: Layout,
    /// Indentation level (four spaces each).
    depth: usize,
    /// The environment form of a function: any indentation is one space.
    export: bool,
    /// Inside a command substitution: line breaks between commands stay.
    subst: bool,
    /// Function definitions met inside get the `function` keyword.
    keyword: bool,
    /// Whether command substitutions should omit nested function keywords.
    posix: bool,
    /// Here-documents whose bodies are not written yet.
    pending: Vec<HereDoc>,
    /// Bodies were just written: the next list separator loses its `;`.
    skip: bool,
    /// Byte positions of simple commands, when computing the line
    /// numbers seen by commands inside a substitution.
    offsets: Option<Vec<usize>>,
}

impl Printer {
    fn new(layout: Layout, posix: bool) -> Printer {
        Printer {
            out: Vec::new(),
            layout,
            depth: 0,
            export: false,
            subst: false,
            keyword: !posix,
            posix,
            pending: Vec::new(),
            skip: false,
            offsets: None,
        }
    }

    fn put(&mut self, s: &str) {
        self.out.extend_from_slice(s.as_bytes());
    }

    fn put_bytes(&mut self, s: &[u8]) {
        self.out.extend_from_slice(s);
    }

    /// The indentation of the current level.
    fn indent(&mut self) {
        self.indent_at(self.depth);
    }

    fn indent_at(&mut self, depth: usize) {
        if self.export {
            if depth > 0 {
                self.out.push(b' ');
            }
        } else {
            for _ in 0..depth {
                self.put("    ");
            }
        }
    }

    /// Writes the held-back here-document bodies, each followed by its
    /// delimiter line.
    fn bodies(&mut self) {
        for hd in std::mem::take(&mut self.pending) {
            self.put_bytes(&hd.text);
            self.put_bytes(&hd.delim);
            self.out.push(b'\n');
        }
    }

    /// At the very end of a text: the bodies still held back.
    fn finish(mut self) -> String {
        if !self.pending.is_empty() {
            self.out.push(b'\n');
            self.bodies();
        }
        into_string(self.out)
    }

    // ----- lists -----

    /// The commands of a list with the separators of the layout; the last
    /// one gets no terminator (only ` &` when it runs in the background).
    fn list(&mut self, p: &Program) {
        for (i, item) in p.iter().enumerate() {
            self.and_or(&item.and_or);
            let last = i + 1 == p.len();
            if item.background {
                if self.pending.is_empty() {
                    self.put(if last { " &" } else { " & " });
                } else {
                    self.put(" &\n");
                    self.bodies();
                    self.put(if last { " " } else { "  " });
                    self.skip = true;
                }
                continue;
            }
            if last {
                break;
            }
            let keep_newline = self.subst && item.newline;
            if !self.pending.is_empty() {
                self.out.push(b'\n');
                self.bodies();
                match self.layout {
                    Layout::Func => {
                        self.out.push(b'\n');
                        self.indent();
                    }
                    Layout::Plain => self.out.push(b' '),
                }
                self.skip = true;
                continue;
            }
            let semi = if std::mem::take(&mut self.skip) {
                ""
            } else if keep_newline {
                "\n"
            } else {
                ";"
            };
            match self.layout {
                Layout::Func => {
                    self.put(semi);
                    self.out.push(b'\n');
                    self.indent();
                }
                Layout::Plain if keep_newline && semi == "\n" => self.out.push(b'\n'),
                Layout::Plain => {
                    self.put(semi);
                    self.out.push(b' ');
                }
            }
        }
    }

    /// After the last command of a `then`, `else` or `do` body (or of a
    /// `case` item when `semi` is false): the terminator, the line break
    /// and `word` at the level `depth`.
    fn close_body(&mut self, p: &[ListItem], semi: bool, depth: usize, word: &str) {
        if !self.pending.is_empty() {
            self.out.push(b'\n');
            self.bodies();
            self.out.push(b'\n');
            self.skip = true;
        } else {
            if semi && !p.last().is_some_and(|i| i.background) {
                self.out.push(b';');
            }
            self.out.push(b'\n');
        }
        self.indent_at(depth);
        self.put(word);
    }

    /// A list on its own lines one level deeper, closed by `word`.
    fn body(&mut self, p: &Program, word: &str) {
        let depth = self.depth;
        self.depth += 1;
        self.out.push(b'\n');
        self.indent();
        self.list(p);
        self.depth = depth;
        self.close_body(p, true, depth, word);
    }

    /// The end of the condition of `if`, `while` or `until`, then `word`.
    fn cond_end(&mut self, cond: &Program, word: &str, is_if: bool) {
        let gap = |p: &mut Printer| {
            if is_if {
                if !p.export {
                    p.put("    ");
                }
            } else {
                p.indent();
            }
        };
        if !self.pending.is_empty() {
            self.out.push(b'\n');
            self.bodies();
            gap(self);
        } else if std::mem::take(&mut self.skip) {
            self.out.push(b';');
            gap(self);
        } else if cond.last().is_some_and(|i| i.background) {
            self.out.push(b' ');
        } else {
            self.put("; ");
        }
        self.skip = false;
        self.put(word);
    }

    fn and_or(&mut self, ao: &AndOr) {
        self.pipeline(&ao.first);
        for (conn, pl) in &ao.rest {
            self.put(match conn {
                Connector::And => " && ",
                Connector::Or => " || ",
            });
            if !self.pending.is_empty() {
                self.out.push(b'\n');
                self.bodies();
                self.out.push(b' ');
                self.skip = true;
            }
            self.pipeline(pl);
        }
    }

    fn pipeline(&mut self, pl: &Pipeline) {
        // `! time ...`: the `!` goes after `time` and its option.
        if pl.negate
            && let [Command::Compound(c, r)] = pl.commands.as_slice()
            && let Compound::Time { posix, pipeline } = &**c
        {
            self.time(*posix, pipeline.as_deref(), true);
            self.redirects_after(r);
            return;
        }
        if pl.negate {
            self.put("! ");
        }
        for (i, c) in pl.commands.iter().enumerate() {
            if i > 0 {
                if self.pending.is_empty() {
                    self.put(" | ");
                } else {
                    self.put(" |\n");
                    self.bodies();
                    self.put("  ");
                    self.skip = true;
                }
            }
            self.command(c);
        }
    }

    fn time(&mut self, posix: bool, pl: Option<&Pipeline>, negate: bool) {
        self.put(if posix { "time -p " } else { "time " });
        if negate {
            self.put("! ");
        }
        if let Some(pl) = pl {
            self.pipeline(pl);
        }
    }

    // ----- commands -----

    fn command(&mut self, c: &Command) {
        match c {
            Command::Simple(s) => self.simple(s),
            Command::Compound(c, r) => {
                self.compound(c);
                self.redirects_after(r);
            }
            Command::FuncDef(name, body, ..) => {
                let keyword = self.keyword;
                self.funcdef(name, body, keyword);
            }
        }
    }

    fn redirects_after(&mut self, r: &[Redirect]) {
        for r in r {
            self.out.push(b' ');
            self.redirect(r);
        }
    }

    fn simple(&mut self, s: &SimpleCommand) {
        if let Some(offsets) = &mut self.offsets {
            offsets.push(self.out.len());
        }
        let mut first = true;
        let mut space = |p: &mut Printer| {
            if !std::mem::take(&mut first) {
                p.out.push(b' ');
            }
        };
        for a in &s.assigns {
            space(self);
            self.assign(a);
        }
        for w in &s.words {
            space(self);
            self.word(w, false);
        }
        for r in &s.redirects {
            space(self);
            self.redirect(r);
        }
    }

    /// A function definition in function layout at the current level;
    /// `keyword`: preceded by `function`.
    fn funcdef(&mut self, name: &[u8], body: &Command, keyword: bool) {
        // A name that reads as an assignment always needs the keyword to
        // be read back as a function.
        if keyword || reads_as_assignment(name) {
            self.put("function ");
        }
        self.put_bytes(name);
        self.put(" () \n");
        self.indent();
        self.function_body(body);
    }

    /// `{` ... `}` of a function, with the redirections that follow it.
    fn function_body(&mut self, body: &Command) {
        let layout = std::mem::replace(&mut self.layout, Layout::Func);
        self.put("{ ");
        let depth = self.depth;
        self.depth += 1;
        if self.export && depth == 0 {
            // `() {  first`: the first command stays on the line.
            self.indent();
        } else {
            self.out.push(b'\n');
            self.indent();
        }
        let after: &[Redirect] = match body {
            Command::Compound(c, r) if matches!(**c, Compound::Brace(_)) => {
                let Compound::Brace(p) = &**c else {
                    unreachable!()
                };
                self.list(p);
                r
            }
            other => {
                self.command(other);
                &[]
            }
        };
        self.depth = depth;
        self.out.push(b'\n');
        if !self.pending.is_empty() {
            self.bodies();
            self.out.push(b'\n');
        }
        self.skip = false;
        self.indent();
        self.out.push(b'}');
        self.redirects_after(after);
        self.layout = layout;
    }

    fn compound(&mut self, c: &Compound) {
        match c {
            Compound::Brace(p) => self.brace(p),
            Compound::Subshell(p) => {
                self.put("( ");
                self.list(p);
                if !self.pending.is_empty() {
                    self.out.push(b'\n');
                    self.bodies();
                }
                self.skip = false;
                self.put(" )");
            }
            Compound::If {
                branches,
                otherwise,
            } => self.if_chain(branches, otherwise.as_ref()),
            Compound::Loop { until, cond, body } => {
                self.put(if *until { "until " } else { "while " });
                self.list(cond);
                self.cond_end(cond, "do", false);
                self.body(body, "done");
            }
            Compound::For {
                var, words, body, ..
            } => self.for_loop("for", var, words.as_deref(), body),
            Compound::Select {
                var, words, body, ..
            } => self.for_loop("select", var, words.as_deref(), body),
            Compound::ArithFor {
                init,
                cond,
                step,
                body,
                ..
            } => {
                self.put("for ((");
                self.arith_expr(init);
                self.put("; ");
                self.arith_expr(cond);
                self.put("; ");
                self.arith_expr(step);
                self.put("))\n");
                self.indent();
                self.put("do");
                self.body(body, "done");
            }
            Compound::Case { word, arms, .. } => self.case(word, arms),
            Compound::Cond(toks, _) => {
                self.put("[[ ");
                let mut pos = 0;
                self.cond_or(toks, &mut pos);
                self.put(" ]]");
            }
            Compound::Arith(w, _) => {
                self.put("((");
                self.word(w, false);
                self.put("))");
            }
            Compound::Time { posix, pipeline } => self.time(*posix, pipeline.as_deref(), false),
            Compound::Coproc { name, body } => {
                self.put("coproc ");
                if !matches!(**body, Command::Simple(_)) {
                    self.put_bytes(name);
                    self.out.push(b' ');
                }
                self.command(body);
            }
        }
    }

    fn brace(&mut self, p: &Program) {
        let bg = p.last().is_some_and(|i| i.background);
        match self.layout {
            Layout::Func => {
                self.put("{ \n");
                let depth = self.depth;
                self.depth += 1;
                self.indent();
                self.list(p);
                self.depth = depth;
                self.out.push(b'\n');
                if !self.pending.is_empty() {
                    self.bodies();
                    self.out.push(b'\n');
                }
                self.indent();
                self.out.push(b'}');
            }
            Layout::Plain => {
                self.put("{ ");
                self.list(p);
                if !self.pending.is_empty() {
                    self.out.push(b'\n');
                    self.bodies();
                    self.put(" }");
                } else if bg {
                    self.put(" }");
                } else {
                    self.put("; }");
                }
            }
        }
        self.skip = false;
    }

    /// `if`, with each `elif` turned into an `if` nested in the `else`.
    fn if_chain(&mut self, branches: &[(Program, Program)], otherwise: Option<&Program>) {
        let Some(((cond, then), rest)) = branches.split_first() else {
            return;
        };
        self.put("if ");
        self.list(cond);
        self.cond_end(cond, "then", true);
        if rest.is_empty() && otherwise.is_none() {
            self.body(then, "fi");
            return;
        }
        self.body(then, "else");
        let depth = self.depth;
        self.depth += 1;
        self.out.push(b'\n');
        self.indent();
        let bg = if rest.is_empty() {
            let p = otherwise.unwrap_or(then);
            self.list(p);
            p.last().is_some_and(|i| i.background)
        } else {
            self.if_chain(rest, otherwise);
            false
        };
        self.depth = depth;
        if !self.pending.is_empty() {
            self.close_body(&[], false, depth, "fi");
        } else {
            if !bg {
                self.out.push(b';');
            }
            self.out.push(b'\n');
            self.indent();
            self.put("fi");
        }
    }

    fn for_loop(&mut self, kw: &str, var: &[u8], words: Option<&[Word]>, body: &Program) {
        self.put(kw);
        self.out.push(b' ');
        self.put_bytes(var);
        self.loop_words(words);
        self.put(";\n");
        self.indent();
        self.put("do");
        self.body(body, "done");
    }

    /// ` in WORDS` of `for` and `select` (`"$@"` when not given).
    fn loop_words(&mut self, words: Option<&[Word]>) {
        self.put(" in ");
        match words {
            None => self.put("\"$@\""),
            Some(ws) => {
                for (i, w) in ws.iter().enumerate() {
                    if i > 0 {
                        self.out.push(b' ');
                    }
                    self.word(w, false);
                }
            }
        }
    }

    fn case(&mut self, word: &Word, arms: &[CaseArm]) {
        let depth = self.depth;
        self.put("case ");
        self.word(word, false);
        self.put(" in ");
        for (n, arm) in arms.iter().enumerate() {
            // In a command substitution the first item stays on the
            // `case` line (bash).
            if n > 0 || !self.subst {
                self.out.push(b'\n');
                self.indent_at(depth + 1);
            }
            for (i, p) in arm.patterns.iter().enumerate() {
                if i > 0 {
                    self.put(" | ");
                }
                self.word(p, false);
            }
            self.put(")\n");
            if !arm.body.is_empty() {
                self.depth = depth + 2;
                self.indent();
                self.list(&arm.body);
                self.depth = depth;
            }
            let end = match arm.end {
                CaseEnd::Break => ";;",
                CaseEnd::FallThrough => ";&",
                CaseEnd::Continue => ";;&",
            };
            self.close_body(&arm.body, false, depth + 1, end);
        }
        self.out.push(b'\n');
        self.indent();
        self.put("esac");
    }

    /// An expression of `for ((...))`: leading blanks dropped, `1` when
    /// there is nothing.
    fn arith_expr(&mut self, w: &Word) {
        let text = self.sub_text(|p| p.word(w, false));
        let t = trim_start_blanks(&text);
        if t.iter().all(|&b| matches!(b, b' ' | b'\t')) {
            self.out.push(b'1');
        } else {
            self.put_bytes(t);
        }
    }

    /// What `f` prints, captured instead of appended.
    fn sub_text(&mut self, f: impl FnOnce(&mut Printer)) -> Vec<u8> {
        let start = self.out.len();
        f(self);
        self.out.split_off(start)
    }

    // ----- [[ ]] -----

    fn cond_or(&mut self, t: &[CondToken], pos: &mut usize) {
        self.cond_and(t, pos);
        while let Some(CondToken::Or) = t.get(*pos) {
            *pos += 1;
            self.put(" || ");
            self.cond_and(t, pos);
        }
    }

    fn cond_and(&mut self, t: &[CondToken], pos: &mut usize) {
        self.cond_term(t, pos);
        while let Some(CondToken::And) = t.get(*pos) {
            *pos += 1;
            self.put(" && ");
            self.cond_term(t, pos);
        }
    }

    fn cond_term(&mut self, t: &[CondToken], pos: &mut usize) {
        match t.get(*pos) {
            Some(CondToken::Not) => {
                // Two `!` in a row cancel out.
                let mut n = 0;
                while let Some(CondToken::Not) = t.get(*pos) {
                    n += 1;
                    *pos += 1;
                }
                if n % 2 == 1 {
                    self.put("! ");
                }
                self.cond_term(t, pos);
            }
            Some(CondToken::Open) => {
                *pos += 1;
                self.put("( ");
                self.cond_or(t, pos);
                if let Some(CondToken::Close) = t.get(*pos) {
                    *pos += 1;
                }
                self.put(" )");
            }
            Some(CondToken::Word(a)) => {
                // One word: `-n WORD`; two: a unary test; three: a binary one.
                let words = t[*pos..]
                    .iter()
                    .take(3)
                    .take_while(|t| matches!(t, CondToken::Word(_)))
                    .count();
                if words == 1 {
                    self.put("-n ");
                }
                self.word(a, false);
                for w in &t[*pos + 1..*pos + words] {
                    if let CondToken::Word(w) = w {
                        self.out.push(b' ');
                        self.word(w, false);
                    }
                }
                *pos += words;
            }
            _ => {}
        }
    }

    // ----- redirections -----

    fn redirect(&mut self, r: &Redirect) {
        self.skip = false;
        let (op, default_fd) = match r.op {
            RedirOp::In => ("<", 0),
            RedirOp::Out => (">", 1),
            RedirOp::Clobber => (">|", 1),
            RedirOp::Append => (">>", 1),
            RedirOp::ReadWrite => ("<>", 0),
            RedirOp::DupIn => ("<&", 0),
            RedirOp::DupOut => (">&", 1),
            RedirOp::OutErr => ("&>", -1),
            RedirOp::AppendErr => ("&>>", -1),
            RedirOp::HereString => ("<<<", 0),
            RedirOp::HereDoc => ("<<", 0),
        };
        let prefix = |p: &mut Printer, always: bool| {
            if let Some(v) = &r.var {
                p.out.push(b'{');
                p.put_bytes(v);
                p.out.push(b'}');
            } else {
                match r.fd {
                    Some(fd) if fd != default_fd => p.put(&fd.to_string()),
                    None | Some(_) if always => p.put(&default_fd.to_string()),
                    _ => {}
                }
            }
        };
        match &r.target {
            RedirTarget::HereDoc(body, written) => {
                prefix(self, false);
                self.put("<<");
                let (dash, delim) = match written.strip_prefix(b"-") {
                    Some(rest) => (true, rest),
                    None => (false, written.as_slice()),
                };
                if dash {
                    self.out.push(b'-');
                }
                let quoted = delim.iter().any(|b| matches!(b, b'\'' | b'"' | b'\\'));
                let plain = if quoted {
                    unquote(delim)
                } else {
                    delim.to_vec()
                };
                if quoted {
                    self.put_bytes(&single_quote(&plain));
                } else {
                    self.put_bytes(&plain);
                }
                self.pending.push(HereDoc {
                    text: body.borrow().text.clone(),
                    delim: plain,
                });
            }
            RedirTarget::Word(w) if matches!(r.op, RedirOp::DupIn | RedirOp::DupOut) => {
                let number = match w.as_slice() {
                    [WordPart::Lit(s)] => {
                        let digits = s.strip_suffix(b"-").unwrap_or(s);
                        s == b"-" || (!digits.is_empty() && digits.iter().all(u8::is_ascii_digit))
                    }
                    _ => false,
                };
                let close = matches!(w.as_slice(), [WordPart::Lit(s)] if s == b"-");
                if number {
                    prefix(self, true);
                    self.put(if close { ">&" } else { op });
                } else {
                    prefix(self, false);
                    self.put(op);
                }
                self.word(w, false);
            }
            RedirTarget::Word(w) => {
                prefix(self, false);
                self.put(op);
                self.out.push(b' ');
                self.word(w, false);
            }
        }
    }

    // ----- words -----

    fn assign(&mut self, a: &Assign) {
        self.put_bytes(&a.name);
        if let Some(i) = &a.index {
            self.out.push(b'[');
            self.word(i, false);
            self.out.push(b']');
        }
        self.put(if a.append { "+=" } else { "=" });
        match &a.value {
            AssignValue::Scalar(w) => self.word(w, false),
            AssignValue::Array(items) => {
                self.out.push(b'(');
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        self.out.push(b' ');
                    }
                    if let Some(k) = &it.key {
                        self.out.push(b'[');
                        self.word(k, false);
                        self.put(if it.append { "]+=" } else { "]=" });
                    }
                    self.word(&it.value, false);
                }
                self.out.push(b')');
            }
        }
    }

    /// A word as written. `raw`: its quoted text is plain text (inside
    /// double quotes, or a part that bash keeps as text).
    fn word(&mut self, w: &Word, raw: bool) {
        for part in w {
            self.part(part, raw);
        }
    }

    fn part(&mut self, part: &WordPart, raw: bool) {
        match part {
            WordPart::Lit(s) => self.put_bytes(s),
            WordPart::Quoted(s) if raw => self.put_bytes(s),
            WordPart::Quoted(s) => self.put_bytes(&single_quote(s)),
            WordPart::Escaped(s) => {
                self.out.push(b'\\');
                self.put_bytes(s);
            }
            WordPart::DQuote(inner) => {
                self.out.push(b'"');
                self.word(inner, true);
                self.out.push(b'"');
            }
            WordPart::Tilde(user) => {
                self.out.push(b'~');
                self.put_bytes(user);
            }
            WordPart::Param(p) => self.param(p),
            WordPart::CmdSub(p) => self.substitution("$(", p),
            WordPart::FunctionSub { body, reply } => {
                self.substitution(if *reply { "${|" } else { "${ " }, body)
            }
            WordPart::Backquote(_, text) => {
                self.out.push(b'`');
                self.put_bytes(text);
                self.out.push(b'`');
            }
            WordPart::Arith(w) => {
                self.put("$((");
                self.word(w, false);
                self.put("))");
            }
            WordPart::OldArith(w) => {
                self.put("$[");
                self.word(w, false);
                self.out.push(b']');
            }
            WordPart::ProcSub(write, p) => self.substitution(if *write { ">(" } else { "<(" }, p),
            WordPart::Assign(a) => self.assign(a),
            WordPart::Unparsed(text, ..) => self.put_bytes(text),
        }
    }

    /// Substitutions print their command list with fresh indentation.
    fn substitution(&mut self, open: &str, p: &Program) {
        let mut sub = Printer::new(Layout::Plain, self.posix);
        sub.subst = true;
        sub.list(p);
        if !sub.pending.is_empty() {
            sub.out.push(b'\n');
            sub.bodies();
        }
        let braced = open.starts_with("${");
        if braced && p.is_empty() {
            self.put("${ }");
            return;
        }
        self.put(open);
        if !braced && sub.out.first() == Some(&b'(') {
            self.out.push(b' ');
        }
        self.put_bytes(&sub.out);
        if braced {
            if let Some(item) = p.last()
                && !item.background
            {
                self.out.push(if item.newline { b'\n' } else { b';' });
            }
            self.put(" }");
        } else {
            self.out.push(b')');
        }
    }

    fn param(&mut self, p: &Param) {
        if let ParamOp::Bad(text) = &p.op {
            self.put_bytes(text);
            return;
        }
        if !p.braced {
            self.out.push(b'$');
            self.put_bytes(&p.name);
            return;
        }
        self.put("${");
        match &p.op {
            ParamOp::Length => self.out.push(b'#'),
            ParamOp::Names(_) | ParamOp::Keys => self.out.push(b'!'),
            _ => {}
        }
        if p.indirect {
            self.out.push(b'!');
        }
        self.put_bytes(&p.name);
        match &p.index {
            None => {}
            Some(Subscript::At) => self.put("[@]"),
            Some(Subscript::Star) => self.put("[*]"),
            Some(Subscript::Expr(w)) => {
                self.out.push(b'[');
                self.word(w, false);
                self.out.push(b']');
            }
        }
        let colon = |p: &mut Printer, c: bool| {
            if c {
                p.out.push(b':');
            }
        };
        match &p.op {
            ParamOp::Plain | ParamOp::Length | ParamOp::Keys | ParamOp::Bad(_) => {}
            ParamOp::Names(at) => self.put(if *at { "@" } else { "*" }),
            ParamOp::Default(c, w) => {
                colon(self, *c);
                self.out.push(b'-');
                self.word(w, false);
            }
            ParamOp::Assign(c, w) => {
                colon(self, *c);
                self.out.push(b'=');
                self.word(w, false);
            }
            ParamOp::Error(c, w) => {
                colon(self, *c);
                self.out.push(b'?');
                self.word(w, false);
            }
            ParamOp::Alternate(c, w) => {
                colon(self, *c);
                self.out.push(b'+');
                self.word(w, false);
            }
            ParamOp::TrimPrefix(long, w) => {
                self.put(if *long { "##" } else { "#" });
                self.word(w, false);
            }
            ParamOp::TrimSuffix(long, w) => {
                self.put(if *long { "%%" } else { "%" });
                self.word(w, false);
            }
            ParamOp::Substring(off, len) => {
                self.out.push(b':');
                self.word(off, true);
                if let Some(len) = len {
                    self.out.push(b':');
                    self.word(len, true);
                }
            }
            ParamOp::Replace(mode, pat, rep) => {
                self.put(match mode {
                    ReplaceMode::First => "/",
                    ReplaceMode::All => "//",
                    ReplaceMode::Prefix => "/#",
                    ReplaceMode::Suffix => "/%",
                });
                self.word(pat, false);
                if let Some(rep) = rep {
                    self.out.push(b'/');
                    self.word(rep, false);
                }
            }
            ParamOp::Case(op, all, w) => {
                let c = match op {
                    CaseOp::Upper => "^",
                    CaseOp::Lower => ",",
                    CaseOp::Toggle => "~",
                };
                self.put(c);
                if *all {
                    self.put(c);
                }
                self.word(w, false);
            }
            ParamOp::Transform(c) => {
                self.out.push(b'@');
                self.out.push(*c);
            }
        }
        self.out.push(b'}');
    }
}

/// Whether `name` starts like an assignment: `a=`, `a+=`, `a[1]=`.
fn reads_as_assignment(name: &[u8]) -> bool {
    let n = name
        .iter()
        .position(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
        .unwrap_or(name.len());
    if n == 0 || name[0].is_ascii_digit() {
        return false;
    }
    let mut rest = &name[n..];
    if rest.first() == Some(&b'[') {
        match rest.iter().position(|&b| b == b']') {
            Some(close) => rest = &rest[close + 1..],
            None => return false,
        }
    }
    let rest = rest.strip_prefix(b"+").unwrap_or(rest);
    rest.first() == Some(&b'=')
}

/// `'text'`, each `'` inside written `'\''`.
fn single_quote(s: &[u8]) -> Vec<u8> {
    let mut out = vec![b'\''];
    for &b in s {
        if b == b'\'' {
            out.extend_from_slice(b"'\\''");
        } else {
            out.push(b);
        }
    }
    out.push(b'\'');
    out
}

/// A here-document delimiter with its quotes and backslashes removed.
fn unquote(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b'\'' => {
                i += 1;
                while i < s.len() && s[i] != b'\'' {
                    out.push(s[i]);
                    i += 1;
                }
            }
            b'"' => {
                i += 1;
                while i < s.len() && s[i] != b'"' {
                    if s[i] == b'\\' && matches!(s.get(i + 1), Some(b'$' | b'`' | b'"' | b'\\')) {
                        i += 1;
                    }
                    out.push(s[i]);
                    i += 1;
                }
            }
            b'\\' if i + 1 < s.len() => {
                i += 1;
                out.push(s[i]);
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

fn trim_start_blanks(s: &[u8]) -> &[u8] {
    let n = s.iter().take_while(|&&b| matches!(b, b' ' | b'\t')).count();
    &s[n..]
}

fn into_string(v: Vec<u8>) -> String {
    match String::from_utf8(v) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    }
}

/// Prints with `f` in plain layout, as `jobs` and `$BASH_COMMAND` show
/// commands (here-document bodies at the end).
fn plain(f: impl FnOnce(&mut Printer)) -> String {
    let mut p = Printer::new(Layout::Plain, false);
    f(&mut p);
    p.finish()
}

/// The text of a list on one line (`a; b && c &`).
pub fn program(p: &Program) -> String {
    plain(|pr| pr.list(p))
}

/// Bash executes a normalized command list in `$(...)` and `${ ...; }`.
/// A loop header introduces new lines, while semicolon-separated simple
/// commands share a line. Use that layout for diagnostics and LINENO
/// while executing the original parsed commands without reparsing text.
pub(crate) fn substitution_program(p: &Program, mut line: usize) -> std::borrow::Cow<'_, Program> {
    use std::borrow::Cow;
    if line == 0
        || p.is_empty()
        || (p.len() == 1
            && p[0].and_or.rest.is_empty()
            && matches!(p[0].and_or.first.commands.as_slice(), [Command::Simple(s)] if s.line == line))
    {
        return Cow::Borrowed(p);
    }
    let mut pr = Printer::new(Layout::Plain, false);
    pr.subst = true;
    pr.offsets = Some(Vec::new());
    pr.list(p);
    let mut previous = 0;
    let mut lines = pr.offsets.unwrap().into_iter().map(|offset| {
        line += pr.out[previous..offset]
            .iter()
            .filter(|&&c| c == b'\n')
            .count();
        previous = offset;
        line
    });
    let mut body = p.clone();
    set_list_lines(&mut body, &mut lines);
    Cow::Owned(body)
}

fn set_list_lines(p: &mut Program, lines: &mut impl Iterator<Item = usize>) {
    for item in p {
        let ao = &mut item.and_or;
        for pl in std::iter::once(&mut ao.first).chain(ao.rest.iter_mut().map(|(_, pl)| pl)) {
            for cmd in &mut pl.commands {
                set_command_lines(cmd, lines);
            }
        }
    }
}

fn set_command_lines(cmd: &mut Command, lines: &mut impl Iterator<Item = usize>) {
    match cmd {
        Command::Simple(s) => s.line = lines.next().unwrap_or(s.line),
        Command::FuncDef(_, body, ..) => set_command_lines(std::rc::Rc::make_mut(body), lines),
        Command::Compound(c, _) => match c.as_mut() {
            Compound::Brace(p)
            | Compound::Subshell(p)
            | Compound::For { body: p, .. }
            | Compound::ArithFor { body: p, .. }
            | Compound::Select { body: p, .. } => set_list_lines(p, lines),
            Compound::If {
                branches,
                otherwise,
            } => {
                for (cond, body) in branches {
                    set_list_lines(cond, lines);
                    set_list_lines(body, lines);
                }
                if let Some(body) = otherwise {
                    set_list_lines(body, lines);
                }
            }
            Compound::Loop { cond, body, .. } => {
                set_list_lines(cond, lines);
                set_list_lines(body, lines);
            }
            Compound::Case { arms, .. } => {
                for arm in arms {
                    set_list_lines(&mut arm.body, lines);
                }
            }
            Compound::Time {
                pipeline: Some(pl), ..
            } => {
                for c in &mut pl.commands {
                    set_command_lines(c, lines);
                }
            }
            Compound::Coproc { body, .. } => set_command_lines(body, lines),
            Compound::Time { pipeline: None, .. } | Compound::Arith(..) | Compound::Cond(..) => {}
        },
    }
}

/// The text of a background and-or list, as `jobs` shows it (see
/// [`job_and_or`]).
pub fn and_or(ao: &AndOr) -> String {
    job_and_or(ao)
}

/// The text of a pipeline on one line.
pub fn pipeline(pl: &Pipeline) -> String {
    plain(|pr| pr.pipeline(pl))
}

/// The text of a command on one line (multi-line compound commands keep
/// their lines).
pub fn command(c: &Command) -> String {
    plain(|pr| pr.command(c))
}

/// The text of a compound command, without redirections.
pub fn compound(c: &Compound) -> String {
    plain(|pr| pr.compound(c))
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
    out.push_str(&plain(|pr| pr.simple(c)));
}

/// The text of a word, quoted as written.
pub fn word(w: &Word) -> String {
    plain(|pr| pr.word(w, false))
}

/// The head of a `for` or `select` loop as `$BASH_COMMAND` shows it:
/// `for i in a b`.
pub fn for_head(keyword: &str, var: &[u8], words: Option<&[Word]>) -> String {
    plain(|pr| {
        pr.put(keyword);
        pr.out.push(b' ');
        pr.put_bytes(var);
        pr.loop_words(words);
    })
}

/// The head of a `case` command as `$BASH_COMMAND` shows it: `case w in `.
pub fn case_head(w: &Word) -> String {
    plain(|pr| {
        pr.put("case ");
        pr.word(w, false);
        pr.put(" in ");
    })
}

/// Appends an expression of `for ((...))` as `$BASH_COMMAND` shows it:
/// `((expr))`, leading blanks dropped, `1` for an empty one.
pub fn arith_part_into(out: &mut String, w: &Word) {
    out.push_str(&plain(|pr| {
        pr.put("((");
        pr.arith_expr(w);
        pr.put("))");
    }));
}

/// A word whose quoted parts are plain text (the offset or length of
/// `${x:off:len}`), as written.
pub fn raw_word(w: &Word) -> String {
    plain(|pr| pr.word(w, true))
}

/// The text of a background and-or list as `jobs` shows it: a lone
/// pipeline of simple commands is shown process by process, without `!`.
pub fn job_and_or(ao: &AndOr) -> String {
    let pl = &ao.first;
    let by_process = ao.rest.is_empty()
        && (pl.commands.len() > 1 || matches!(pl.commands.as_slice(), [Command::Simple(_)]));
    if by_process {
        let texts: Vec<String> = pl.commands.iter().map(job_command).collect();
        return texts.join(" | ");
    }
    plain(|pr| pr.and_or(ao))
}

/// The text of one process of a job (see [`job_and_or`]).
pub fn job_command(c: &Command) -> String {
    command(c)
}

/// A function as `declare -f` prints it, with a final newline.
pub fn function(name: &[u8], body: &Command) -> String {
    function_in(name, body, false)
}

/// A function as `declare -f` prints it, with a final newline; `posix`:
/// in POSIX mode (no `function` keyword on nested definitions).
pub fn function_in(name: &[u8], body: &Command, posix: bool) -> String {
    let mut p = Printer::new(Layout::Func, posix);
    p.funcdef(name, body, false);
    p.out.push(b'\n');
    into_string(p.out)
}

/// A function's value as it is exported (`BASH_FUNC_name%%`).
pub fn function_export(body: &Command) -> String {
    function_export_in(body, false)
}

/// Exports a function using the calling shell's POSIX mode.
pub fn function_export_in(body: &Command, posix: bool) -> String {
    let mut p = Printer::new(Layout::Func, posix);
    p.export = true;
    p.put("() ");
    p.function_body(body);
    into_string(p.out)
}

/// A top-level command as `--pretty-print` prints it.
pub fn pretty(p: &Program) -> String {
    pretty_in(p, false)
}

/// Pretty-prints a command using the calling shell's POSIX mode.
pub fn pretty_in(p: &Program, posix: bool) -> String {
    let mut pr = Printer::new(Layout::Plain, posix);
    // A function defined at top level shows no keyword (unless inside a
    // command substitution, which sets its own).
    pr.keyword = false;
    pr.list(p);
    pr.finish()
}
