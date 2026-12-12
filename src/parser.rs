//! A recursive-descent parser for the bash grammar, straight from bytes.
//!
//! The parser works one complete command at a time
//! ([`Parser::next_command`]), as bash runs a script: a function defined
//! on one line exists when the next line is parsed, and a syntax error
//! late in a script does not stop what came before it.
//!
//! An error at the end of the input, inside a construct that is not
//! finished, is marked [`ParseError::incomplete`]: the interactive loop
//! then reads another line (with `PS2`) and tries again.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use crate::ast::*;

/// A syntax error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    /// What went wrong.
    pub msg: String,
    /// The input ended inside a construct: more input could complete it.
    pub incomplete: bool,
    /// 1-based line of the error.
    pub line: usize,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.msg)
    }
}

type R<T> = Result<T, ParseError>;

const RESERVED: &[&[u8]] = &[
    b"if",
    b"then",
    b"else",
    b"elif",
    b"fi",
    b"do",
    b"done",
    b"case",
    b"esac",
    b"while",
    b"until",
    b"for",
    b"in",
    b"{",
    b"}",
    b"!",
    b"function",
    b"[[",
    b"]]",
];

/// Where a word ends, and how quotes and backslashes are read in it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// A shell word: ends at a blank or an operator.
    Normal,
    /// Inside `"..."`: ends at `"`.
    DQuote,
    /// The word of `${name-word}`: ends at `}`; blanks are text.
    Brace,
    /// An unquoted here-document body: ends at the end of the input,
    /// where `"` and `'` are text.
    HereDoc,
    /// Inside `$((...))` or `((...))`: ends at the `))` that closes it.
    Arith,
    /// A `[[ ]]` operand: as `Normal`, but `(`, `)`, `<` and `>` end it
    /// only as whole tokens, which the caller sees first.
    Cond,
    /// The pattern of `${name/pat/rep}`: as `Brace`, but `/` ends it too.
    BraceSlash,
    /// A subscript, `name[...]`: ends at the `]` that closes it; blanks
    /// are text.
    Index,
}

struct PendingHereDoc {
    delim: Vec<u8>,
    strip_tabs: bool,
    quoted: bool,
    body: Rc<RefCell<Word>>,
}

/// The parser, over one input buffer.
pub struct Parser<'a> {
    src: &'a [u8],
    pos: usize,
    pending: Vec<PendingHereDoc>,
    /// Reading the right side of `[[ =~ ]]`: `(`, `)` and `|` are text.
    regex: bool,
    /// The last line number computed, and where: lines are counted from
    /// there.
    line_cache: Cell<(usize, usize)>,
}

fn is_meta(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t' | b'\n' | b';' | b'&' | b'|' | b'<' | b'>' | b'(' | b')'
    )
}

/// Whether `s` is a valid variable name.
pub fn is_name(s: &[u8]) -> bool {
    match s.first() {
        Some(c) if c.is_ascii_alphabetic() || *c == b'_' => {
            s.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
        }
        _ => false,
    }
}

impl<'a> Parser<'a> {
    /// A parser for `src`.
    pub fn new(src: &'a [u8]) -> Self {
        Parser {
            src,
            pos: 0,
            pending: Vec::new(),
            regex: false,
            line_cache: Cell::new((0, 1)),
        }
    }

    /// Counts lines from `line` (1-based) instead of 1: for input read
    /// in pieces, so that `$LINENO` and messages give the line in the
    /// whole input.
    pub fn starting_at_line(self, line: usize) -> Self {
        self.line_cache.set((0, line.max(1)));
        self
    }

    /// How far the parser has read.
    pub fn offset(&self) -> usize {
        self.pos
    }

    /// Parses a whole buffer.
    pub fn parse_all(src: &[u8]) -> R<Program> {
        let mut p = Parser::new(src);
        let mut out = Vec::new();
        while let Some(mut c) = p.next_command()? {
            out.append(&mut c);
        }
        Ok(out)
    }

    fn line(&self) -> usize {
        let pos = self.pos.min(self.src.len());
        let (mut from, mut line) = self.line_cache.get();
        if pos < from {
            // Count back to the start.
            line -= self.src[pos..from].iter().filter(|&&b| b == b'\n').count();
            from = pos;
        }
        line += self.src[from..pos].iter().filter(|&&b| b == b'\n').count();
        self.line_cache.set((pos, line));
        line
    }

    fn err<T>(&self, msg: impl Into<String>) -> R<T> {
        Err(ParseError {
            msg: msg.into(),
            incomplete: false,
            line: self.line(),
        })
    }

    fn eof_err<T>(&self, what: &str) -> R<T> {
        Err(ParseError {
            msg: format!("unexpected end of file (expecting {what})"),
            incomplete: true,
            line: self.line(),
        })
    }

    fn unexpected<T>(&self) -> R<T> {
        if self.at_eof() {
            return self.eof_err("a command");
        }
        let tok = self.peek_token();
        self.err(format!(
            "syntax error near unexpected token `{}'",
            String::from_utf8_lossy(tok)
        ))
    }

    fn peek_token(&self) -> &'a [u8] {
        let rest = &self.src[self.pos..];
        for op in [
            &b";;&"[..],
            b";;",
            b";&",
            b"&&",
            b"||",
            b"&>>",
            b"&>",
            b"|&",
            b"<<<",
            b"<<-",
            b"<<",
            b">>",
            b"<&",
            b">&",
            b"<>",
            b">|",
        ] {
            if rest.starts_with(op) {
                return op;
            }
        }
        if let Some(&b) = rest.first()
            && is_meta(b)
            && b != b' '
            && b != b'\t'
        {
            return &rest[..1];
        }
        let end = rest.iter().position(|&b| is_meta(b)).unwrap_or(rest.len());
        &rest[..end]
    }

    fn at_eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn peek_at(&self, n: usize) -> Option<u8> {
        self.src.get(self.pos + n).copied()
    }

    fn starts_with(&self, s: &[u8]) -> bool {
        self.src[self.pos..].starts_with(s)
    }

    fn eat(&mut self, s: &[u8]) -> bool {
        if self.starts_with(s) {
            self.pos += s.len();
            true
        } else {
            false
        }
    }

    /// Skips blanks, line continuations and comments; stops at a newline.
    fn skip_blanks(&mut self) {
        loop {
            match self.peek() {
                Some(b' ' | b'\t') => self.pos += 1,
                Some(b'\\') if self.peek_at(1) == Some(b'\n') => self.pos += 2,
                Some(b'#') => {
                    while let Some(b) = self.peek() {
                        if b == b'\n' {
                            break;
                        }
                        self.pos += 1;
                    }
                }
                _ => return,
            }
        }
    }

    /// Consumes one newline, then the bodies of the here-documents
    /// started on that line.
    fn newline(&mut self) -> R<()> {
        debug_assert_eq!(self.peek(), Some(b'\n'));
        self.pos += 1;
        let pending = std::mem::take(&mut self.pending);
        for hd in pending {
            self.read_heredoc(hd)?;
        }
        Ok(())
    }

    /// Skips blanks and newlines.
    fn skip_linebreaks(&mut self) -> R<()> {
        loop {
            self.skip_blanks();
            if self.peek() == Some(b'\n') {
                self.newline()?;
            } else {
                return Ok(());
            }
        }
    }

    fn read_heredoc(&mut self, hd: PendingHereDoc) -> R<()> {
        let mut body = Vec::new();
        loop {
            if self.at_eof() {
                return self.eof_err(&format!(
                    "here-document delimiter `{}'",
                    String::from_utf8_lossy(&hd.delim)
                ));
            }
            let rest = &self.src[self.pos..];
            let (line, next) = match rest.iter().position(|&b| b == b'\n') {
                Some(i) => (&rest[..i], self.pos + i + 1),
                None => (rest, self.src.len()),
            };
            let mut l = line;
            if hd.strip_tabs {
                while let Some(b'\t') = l.first() {
                    l = &l[1..];
                }
            }
            self.pos = next;
            if l == hd.delim.as_slice() {
                break;
            }
            body.extend_from_slice(l);
            body.push(b'\n');
        }
        let word = if hd.quoted {
            vec![WordPart::Quoted(body)]
        } else {
            let mut p = Parser::new(&body);
            p.parse_word(Mode::HereDoc)?
        };
        *hd.body.borrow_mut() = word;
        Ok(())
    }

    /// The bare word at the current position, if it could be a reserved
    /// word: plain characters up to an operator or a blank.
    fn peek_bare(&self) -> &'a [u8] {
        let rest = &self.src[self.pos..];
        let end = rest
            .iter()
            .position(|&b| is_meta(b) || matches!(b, b'"' | b'\'' | b'\\' | b'$' | b'`'))
            .unwrap_or(rest.len());
        let word = &rest[..end];
        // A quote or expansion right after makes it another word.
        match rest.get(end) {
            Some(b'"' | b'\'' | b'\\' | b'$' | b'`') => b"",
            _ => word,
        }
    }

    fn peek_reserved(&self) -> Option<&'a [u8]> {
        let w = self.peek_bare();
        RESERVED.iter().find(|r| **r == w).map(|_| w)
    }

    fn eat_reserved(&mut self, w: &[u8]) -> bool {
        if self.peek_reserved() == Some(w) {
            self.pos += w.len();
            true
        } else {
            false
        }
    }

    fn expect_reserved(&mut self, w: &str) -> R<()> {
        self.skip_linebreaks()?;
        if self.eat_reserved(w.as_bytes()) {
            return Ok(());
        }
        if self.at_eof() {
            return self.eof_err(&format!("`{w}'"));
        }
        self.unexpected()
    }

    /// Parses the next complete command: everything up to the end of its
    /// line. `None` at the end of the input.
    pub fn next_command(&mut self) -> R<Option<Program>> {
        self.skip_linebreaks()?;
        if self.at_eof() {
            return Ok(None);
        }
        let mut items = Vec::new();
        loop {
            let and_or = self.parse_and_or()?;
            self.skip_blanks();
            let mut separated = true;
            let background = if self.starts_with(b"&") && !self.starts_with(b"&&") {
                self.pos += 1;
                true
            } else {
                if self.starts_with(b";") && !self.starts_with(b";;") && !self.starts_with(b";&") {
                    self.pos += 1;
                } else {
                    separated = false;
                }
                false
            };
            items.push(ListItem { and_or, background });
            self.skip_blanks();
            match self.peek() {
                None => break,
                Some(b'\n') => {
                    self.newline()?;
                    break;
                }
                _ if !separated => return self.unexpected(),
                _ => {}
            }
        }
        if !self.pending.is_empty() {
            return self.eof_err("here-document body");
        }
        Ok(Some(items))
    }

    /// A list inside a compound command, up to one of `ends` (reserved
    /// words), a `)` or a `;;`.
    fn parse_compound_list(&mut self, ends: &[&[u8]]) -> R<Program> {
        let mut items = Vec::new();
        loop {
            self.skip_linebreaks()?;
            if self.at_eof() {
                let what = ends
                    .first()
                    .map_or(")".to_string(), |e| String::from_utf8_lossy(e).into_owned());
                return self.eof_err(&format!("`{what}'"));
            }
            if let Some(w) = self.peek_reserved()
                && ends.contains(&w)
            {
                break;
            }
            if self.peek() == Some(b')') || self.starts_with(b";;") || self.starts_with(b";&") {
                break;
            }
            let and_or = self.parse_and_or()?;
            self.skip_blanks();
            let mut background = false;
            if self.starts_with(b"&") && !self.starts_with(b"&&") {
                self.pos += 1;
                background = true;
            } else if self.starts_with(b";") && !self.starts_with(b";;") && !self.starts_with(b";&")
            {
                self.pos += 1;
            } else if self.peek() == Some(b'\n') {
                self.newline()?;
            } else if !(self.at_eof()
                || self.peek() == Some(b')')
                || self.starts_with(b";;")
                || self.starts_with(b";&")
                || self.peek_reserved().is_some_and(|w| ends.contains(&w)))
            {
                return self.unexpected();
            }
            items.push(ListItem { and_or, background });
        }
        if items.is_empty() {
            return self.unexpected();
        }
        Ok(items)
    }

    fn parse_and_or(&mut self) -> R<AndOr> {
        let first = self.parse_pipeline()?;
        let mut rest = Vec::new();
        loop {
            self.skip_blanks();
            let conn = if self.eat(b"&&") {
                Connector::And
            } else if self.eat(b"||") {
                Connector::Or
            } else {
                break;
            };
            self.skip_linebreaks()?;
            rest.push((conn, self.parse_pipeline()?));
        }
        Ok(AndOr { first, rest })
    }

    fn parse_pipeline(&mut self) -> R<Pipeline> {
        self.skip_blanks();
        let mut negate = false;
        while self.eat_reserved(b"!") {
            negate = !negate;
            self.skip_blanks();
        }
        let mut commands = vec![self.parse_command()?];
        loop {
            self.skip_blanks();
            if self.starts_with(b"||") {
                break;
            }
            let both = if self.eat(b"|&") {
                true
            } else if self.eat(b"|") {
                false
            } else {
                break;
            };
            if both {
                let redir = Redirect {
                    fd: Some(2),
                    op: RedirOp::DupOut,
                    target: RedirTarget::Word(vec![WordPart::Lit(b"1".to_vec())]),
                };
                match commands.last_mut() {
                    Some(Command::Simple(s)) => s.redirects.push(redir),
                    Some(Command::Compound(_, r)) => r.push(redir),
                    _ => {}
                }
            }
            self.skip_linebreaks()?;
            commands.push(self.parse_command()?);
        }
        Ok(Pipeline { negate, commands })
    }

    fn parse_command(&mut self) -> R<Command> {
        self.skip_blanks();
        if self.at_eof() {
            return self.eof_err("a command");
        }
        if self.starts_with(b"((") {
            self.pos += 2;
            let expr = self.parse_word(Mode::Arith)?;
            return self.finish_compound(Compound::Arith(expr));
        }
        if self.peek() == Some(b'(') {
            self.pos += 1;
            let body = self.parse_compound_list(&[])?;
            if !self.eat(b")") {
                return self.unexpected();
            }
            return self.finish_compound(Compound::Subshell(body));
        }
        match self.peek_reserved() {
            Some(b"{") => {
                self.pos += 1;
                let body = self.parse_compound_list(&[b"}"])?;
                self.expect_reserved("}")?;
                self.finish_compound(Compound::Brace(body))
            }
            Some(b"if") => {
                self.pos += 2;
                let c = self.parse_if()?;
                self.finish_compound(c)
            }
            Some(w @ (b"while" | b"until")) => {
                self.pos += w.len();
                let cond = self.parse_compound_list(&[b"do"])?;
                self.expect_reserved("do")?;
                let body = self.parse_compound_list(&[b"done"])?;
                self.expect_reserved("done")?;
                self.finish_compound(Compound::Loop {
                    until: w == b"until",
                    cond,
                    body,
                })
            }
            Some(b"for") => {
                self.pos += 3;
                let c = self.parse_for()?;
                self.finish_compound(c)
            }
            Some(b"case") => {
                self.pos += 4;
                let c = self.parse_case()?;
                self.finish_compound(c)
            }
            Some(b"[[") => {
                self.pos += 2;
                let c = self.parse_cond()?;
                self.finish_compound(c)
            }
            Some(b"function") => {
                self.pos += 8;
                self.skip_blanks();
                let name = self.peek_bare();
                if name.is_empty() {
                    return self.unexpected();
                }
                let name = name.to_vec();
                self.pos += name.len();
                self.skip_blanks();
                if self.eat(b"(") {
                    self.skip_blanks();
                    if !self.eat(b")") {
                        return self.unexpected();
                    }
                }
                self.parse_function_body(name)
            }
            Some(b"!") | None => self.parse_simple(),
            Some(_) => self.unexpected(),
        }
    }

    fn parse_function_body(&mut self, name: Vec<u8>) -> R<Command> {
        self.skip_linebreaks()?;
        let body = self.parse_command()?;
        if !matches!(body, Command::Compound(..)) {
            return self.err("syntax error: function body must be a compound command");
        }
        Ok(Command::FuncDef(name, Rc::new(body)))
    }

    fn finish_compound(&mut self, c: Compound) -> R<Command> {
        let mut redirects = Vec::new();
        loop {
            self.skip_blanks();
            match self.try_redirect()? {
                Some(r) => redirects.push(r),
                None => break,
            }
        }
        Ok(Command::Compound(Box::new(c), redirects))
    }

    fn parse_if(&mut self) -> R<Compound> {
        let mut branches = Vec::new();
        let mut otherwise = None;
        loop {
            let cond = self.parse_compound_list(&[b"then"])?;
            self.expect_reserved("then")?;
            let body = self.parse_compound_list(&[b"elif", b"else", b"fi"])?;
            branches.push((cond, body));
            self.skip_linebreaks()?;
            if self.eat_reserved(b"elif") {
                continue;
            }
            if self.eat_reserved(b"else") {
                otherwise = Some(self.parse_compound_list(&[b"fi"])?);
            }
            self.expect_reserved("fi")?;
            return Ok(Compound::If {
                branches,
                otherwise,
            });
        }
    }

    fn parse_for(&mut self) -> R<Compound> {
        self.skip_blanks();
        if self.starts_with(b"((") {
            return self.err("for ((...)) is not supported yet");
        }
        let var = self.peek_bare().to_vec();
        if !is_name(&var) {
            return self.err(format!(
                "`{}': not a valid identifier",
                String::from_utf8_lossy(&var)
            ));
        }
        self.pos += var.len();
        self.skip_linebreaks()?;
        let mut words = None;
        if self.eat_reserved(b"in") {
            let mut list = Vec::new();
            loop {
                self.skip_blanks();
                match self.peek() {
                    None => return self.eof_err("`do'"),
                    Some(b';') => {
                        self.pos += 1;
                        break;
                    }
                    Some(b'\n') => {
                        self.newline()?;
                        break;
                    }
                    _ => {}
                }
                let w = self.parse_word(Mode::Normal)?;
                if w.is_empty() {
                    return self.unexpected();
                }
                list.push(w);
            }
            words = Some(list);
        } else {
            self.skip_blanks();
            if self.peek() == Some(b';') {
                self.pos += 1;
            }
        }
        self.expect_reserved("do")?;
        let body = self.parse_compound_list(&[b"done"])?;
        self.expect_reserved("done")?;
        Ok(Compound::For { var, words, body })
    }

    fn parse_case(&mut self) -> R<Compound> {
        self.skip_blanks();
        let word = self.parse_word(Mode::Normal)?;
        if word.is_empty() {
            return self.unexpected();
        }
        self.expect_reserved("in")?;
        let mut arms = Vec::new();
        loop {
            self.skip_linebreaks()?;
            if self.eat_reserved(b"esac") {
                break;
            }
            if self.at_eof() {
                return self.eof_err("`esac'");
            }
            self.eat(b"(");
            let mut patterns = Vec::new();
            loop {
                self.skip_blanks();
                let p = self.parse_word(Mode::Normal)?;
                if p.is_empty() {
                    return self.unexpected();
                }
                patterns.push(p);
                self.skip_blanks();
                if self.eat(b"|") {
                    continue;
                }
                if self.eat(b")") {
                    break;
                }
                return self.unexpected();
            }
            self.skip_linebreaks()?;
            let body = if self.starts_with(b";;")
                || self.starts_with(b";&")
                || self.peek_reserved() == Some(b"esac")
            {
                Vec::new()
            } else {
                self.parse_compound_list(&[b"esac"])?
            };
            self.skip_linebreaks()?;
            let end = if self.eat(b";;&") {
                CaseEnd::Continue
            } else if self.eat(b";;") {
                CaseEnd::Break
            } else if self.eat(b";&") {
                CaseEnd::FallThrough
            } else if self.peek_reserved() == Some(b"esac") {
                CaseEnd::Break
            } else if self.at_eof() {
                return self.eof_err("`esac'");
            } else {
                return self.unexpected();
            };
            arms.push(CaseArm {
                patterns,
                body,
                end,
            });
        }
        Ok(Compound::Case { word, arms })
    }

    fn parse_cond(&mut self) -> R<Compound> {
        let mut toks = Vec::new();
        loop {
            self.skip_blanks();
            if self.peek() == Some(b'\n') {
                self.newline()?;
                continue;
            }
            if self.at_eof() {
                return self.eof_err("`]]'");
            }
            if self.eat_reserved(b"]]") {
                break;
            }
            let after_regex_op = matches!(toks.last(), Some(CondToken::Word(w)) if op_is(w, b"=~"));
            let t = if self.eat(b"&&") {
                CondToken::And
            } else if self.eat(b"||") {
                CondToken::Or
            } else if !after_regex_op && self.eat(b"(") {
                CondToken::Open
            } else if self.eat(b")") {
                CondToken::Close
            } else if !(self.starts_with(b"!(") && cond_after_match_op(&toks))
                && self.eat_reserved(b"!")
            {
                CondToken::Not
            } else if self.peek() == Some(b'<') || self.peek() == Some(b'>') {
                let op = self.src[self.pos..=self.pos].to_vec();
                self.pos += 1;
                CondToken::Word(vec![WordPart::Quoted(op)])
            } else {
                self.regex = after_regex_op;
                let w = self.parse_word(Mode::Cond);
                self.regex = false;
                let w = w?;
                if w.is_empty() {
                    return self.unexpected();
                }
                CondToken::Word(w)
            };
            toks.push(t);
        }
        Ok(Compound::Cond(toks))
    }

    fn parse_simple(&mut self) -> R<Command> {
        let mut cmd = SimpleCommand {
            line: self.line(),
            ..SimpleCommand::default()
        };
        loop {
            self.skip_blanks();
            if let Some(r) = self.try_redirect()? {
                cmd.redirects.push(r);
                continue;
            }
            match self.peek() {
                None => break,
                Some(b) if is_meta(b) && !self.at_procsub() => {
                    // `name()`: a function definition.
                    if b == b'('
                        && cmd.words.len() == 1
                        && cmd.assigns.is_empty()
                        && cmd.redirects.is_empty()
                        && let [WordPart::Lit(name)] = cmd.words[0].as_slice()
                    {
                        let name = name.clone();
                        self.pos += 1;
                        self.skip_blanks();
                        if !self.eat(b")") {
                            return self.unexpected();
                        }
                        return self.parse_function_body(name);
                    }
                    break;
                }
                _ => {}
            }
            if cmd.words.is_empty()
                && let Some(a) = self.try_assignment()?
            {
                cmd.assigns.push(a);
                continue;
            }
            // `declare a=(1 2)`, `local x=$y`: arguments of declaration
            // builtins written as assignments are parsed as assignments.
            if let Some([WordPart::Lit(first)]) = cmd.words.first().map(Vec::as_slice)
                && is_declaration(first)
                && let Some(a) = self.try_assignment()?
            {
                cmd.words.push(vec![WordPart::Assign(Box::new(a))]);
                continue;
            }
            let w = self.parse_word(Mode::Normal)?;
            if w.is_empty() {
                break;
            }
            cmd.words.push(w);
        }
        if cmd.words.is_empty() && cmd.assigns.is_empty() && cmd.redirects.is_empty() {
            return self.unexpected();
        }
        Ok(Command::Simple(cmd))
    }

    /// `name=value`, `name[sub]=value`, `name+=value`, `name=(...)` at
    /// the current position.
    fn try_assignment(&mut self) -> R<Option<Assign>> {
        let rest = &self.src[self.pos..];
        let n = match rest.first() {
            Some(c) if c.is_ascii_alphabetic() || *c == b'_' => rest
                .iter()
                .position(|c| !(c.is_ascii_alphanumeric() || *c == b'_'))
                .unwrap_or(rest.len()),
            _ => return Ok(None),
        };
        let mut i = n;
        if rest.get(i) == Some(&b'[') {
            match close_bracket(rest, i) {
                Some(end) => i = end + 1,
                None => return Ok(None),
            }
        }
        let append = rest.get(i) == Some(&b'+');
        if append {
            i += 1;
        }
        if rest.get(i) != Some(&b'=') {
            return Ok(None);
        }
        let name = rest[..n].to_vec();
        self.pos += n;
        let index = if self.eat(b"[") {
            let w = self.parse_word(Mode::Index)?;
            if !self.eat(b"]") {
                return self.eof_err("matching `]'");
            }
            Some(w)
        } else {
            None
        };
        self.pos += usize::from(append) + 1;
        if self.peek() == Some(b'(') && index.is_none() {
            self.pos += 1;
            let items = self.parse_array_items()?;
            return Ok(Some(Assign {
                name,
                index,
                append,
                value: AssignValue::Array(items),
            }));
        }
        let value = colon_tildes(self.parse_word(Mode::Normal)?);
        Ok(Some(Assign {
            name,
            index,
            append,
            value: AssignValue::Scalar(value),
        }))
    }

    /// The elements of `name=(...)`, after the `(`; consumes the `)`.
    fn parse_array_items(&mut self) -> R<Vec<ArrayItem>> {
        let mut items = Vec::new();
        loop {
            self.skip_linebreaks()?;
            match self.peek() {
                None => return self.eof_err("matching `)'"),
                Some(b')') => {
                    self.pos += 1;
                    return Ok(items);
                }
                _ => {}
            }
            let rest = &self.src[self.pos..];
            let mut key = None;
            let mut append = false;
            if rest.first() == Some(&b'[')
                && let Some(end) = close_bracket(rest, 0)
                && (rest.get(end + 1) == Some(&b'=') || rest[end + 1..].starts_with(b"+="))
            {
                self.pos += 1;
                let k = self.parse_word(Mode::Index)?;
                self.pos += 1; // `]`
                append = self.eat(b"+");
                self.pos += 1; // `=`
                key = Some(k);
            }
            let value = self.parse_word(Mode::Normal)?;
            if value.is_empty() && key.is_none() {
                return self.unexpected();
            }
            let value = if key.is_some() {
                colon_tildes(value)
            } else {
                value
            };
            items.push(ArrayItem { key, append, value });
        }
    }

    fn try_redirect(&mut self) -> R<Option<Redirect>> {
        let start = self.pos;
        let rest = &self.src[self.pos..];
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let after = &rest[digits..];
        let ops: &[(&[u8], RedirOp)] = &[
            (b"<<<", RedirOp::HereString),
            (b"<<-", RedirOp::HereDoc),
            (b"<<", RedirOp::HereDoc),
            (b"<>", RedirOp::ReadWrite),
            (b"<&", RedirOp::DupIn),
            (b"<", RedirOp::In),
            (b">>", RedirOp::Append),
            (b">&", RedirOp::DupOut),
            (b">|", RedirOp::Clobber),
            (b">", RedirOp::Out),
            (b"&>>", RedirOp::AppendErr),
            (b"&>", RedirOp::OutErr),
        ];
        let Some(&(tok, op)) = ops.iter().find(|(t, _)| after.starts_with(t)) else {
            return Ok(None);
        };
        if digits == 0 && (tok == b"<" || tok == b">") && after.get(1) == Some(&b'(') {
            // `<(cmd)`: a process substitution, not a redirection.
            return Ok(None);
        }
        if digits > 0 && tok[0] == b'&' {
            return Ok(None);
        }
        let fd = if digits > 0 {
            match std::str::from_utf8(&rest[..digits])
                .ok()
                .and_then(|s| s.parse().ok())
            {
                Some(n) => Some(n),
                None => return self.err("bad file descriptor number"),
            }
        } else {
            None
        };
        self.pos += digits + tok.len();
        self.skip_blanks();
        let word = self.parse_word(Mode::Normal)?;
        if word.is_empty() {
            self.pos = self.pos.max(start);
            return self.unexpected();
        }
        let target = if op == RedirOp::HereDoc {
            let quoted = word.iter().any(|p| !matches!(p, WordPart::Lit(_)));
            let mut delim = Vec::new();
            flatten_literal(&word, &mut delim);
            let body = Rc::new(RefCell::new(Vec::new()));
            self.pending.push(PendingHereDoc {
                delim,
                strip_tabs: tok == b"<<-",
                quoted,
                body: body.clone(),
            });
            RedirTarget::HereDoc(body)
        } else {
            RedirTarget::Word(word)
        };
        Ok(Some(Redirect { fd, op, target }))
    }

    /// At `<(` or `>(`: a process substitution.
    fn at_procsub(&self) -> bool {
        matches!(self.peek(), Some(b'<' | b'>')) && self.peek_at(1) == Some(b'(')
    }

    /// Parses one word in `mode`. Empty when there is none here.
    fn parse_word(&mut self, mode: Mode) -> R<Word> {
        let mut parts: Word = Vec::new();
        let mut lit: Vec<u8> = Vec::new();
        let mut arith_depth = 0usize;
        // Inside `@(...)` (an extended pattern) or the parentheses of a
        // regular expression, where blanks and operators are text.
        let mut group_depth = 0usize;
        let regex = std::mem::take(&mut self.regex);

        fn flush(parts: &mut Word, lit: &mut Vec<u8>, quoted: bool) {
            if !lit.is_empty() {
                let l = std::mem::take(lit);
                parts.push(if quoted {
                    WordPart::Quoted(l)
                } else {
                    WordPart::Lit(l)
                });
            }
        }
        // Text in double quotes and here-documents is never globbed.
        let text_quoted = matches!(mode, Mode::DQuote | Mode::HereDoc);

        if matches!(mode, Mode::Normal | Mode::Cond) && self.peek() == Some(b'~') {
            let rest = &self.src[self.pos + 1..];
            let end = rest
                .iter()
                .position(|&b| {
                    b == b'/' || is_meta(b) || matches!(b, b'"' | b'\'' | b'\\' | b'$' | b'`')
                })
                .unwrap_or(rest.len());
            let user = &rest[..end];
            let next = rest.get(end).copied();
            if (is_name(user) || user.is_empty() || user == b"+" || user == b"-")
                && (matches!(next, None | Some(b'/')) || next.is_some_and(is_meta))
            {
                parts.push(WordPart::Tilde(user.to_vec()));
                self.pos += 1 + end;
            }
        }

        loop {
            let Some(b) = self.peek() else {
                match mode {
                    Mode::DQuote => return self.eof_err("matching `\"'"),
                    Mode::Brace | Mode::BraceSlash => return self.eof_err("matching `}'"),
                    Mode::Index => return self.eof_err("matching `]'"),
                    Mode::Arith => return self.eof_err("matching `))'"),
                    _ => break,
                }
            };
            if matches!(mode, Mode::Normal | Mode::Cond) {
                let opens = b == b'('
                    && (group_depth > 0
                        || regex
                        || matches!(lit.last(), Some(b'?' | b'*' | b'+' | b'@' | b'!')));
                let inside = group_depth > 0 && is_meta(b);
                if opens {
                    group_depth += 1;
                } else if group_depth > 0 && b == b')' {
                    group_depth -= 1;
                }
                if opens || inside || (regex && b == b'|' && self.peek_at(1) != Some(b'|')) {
                    lit.push(b);
                    self.pos += 1;
                    continue;
                }
                if mode == Mode::Normal && !regex && self.at_procsub() {
                    flush(&mut parts, &mut lit, text_quoted);
                    let write = b == b'>';
                    self.pos += 2;
                    let prog = self.parse_compound_list(&[])?;
                    self.skip_linebreaks()?;
                    if !self.eat(b")") {
                        return self.unexpected();
                    }
                    parts.push(WordPart::ProcSub(write, prog));
                    continue;
                }
            }
            match mode {
                Mode::Normal | Mode::Cond if is_meta(b) => break,
                Mode::DQuote if b == b'"' => break,
                Mode::Brace if b == b'}' => break,
                Mode::BraceSlash if b == b'}' || b == b'/' => break,
                Mode::Index => {
                    if b == b'[' {
                        arith_depth += 1;
                    } else if b == b']' {
                        if arith_depth == 0 {
                            break;
                        }
                        arith_depth -= 1;
                    }
                }
                Mode::Arith => {
                    if b == b'(' {
                        arith_depth += 1;
                    } else if b == b')' {
                        if arith_depth == 0 {
                            if self.peek_at(1) == Some(b')') {
                                break;
                            }
                            return self
                                .err("syntax error in arithmetic expression: unbalanced `)'");
                        }
                        arith_depth -= 1;
                    }
                }
                _ => {}
            }
            match b {
                b'\\' => {
                    let next = self.peek_at(1);
                    match (mode, next) {
                        (_, Some(b'\n')) if mode != Mode::HereDoc => self.pos += 2,
                        (_, None) => {
                            self.pos += 1;
                            lit.push(b'\\');
                        }
                        (Mode::DQuote | Mode::HereDoc | Mode::Arith, Some(c))
                            if !matches!(c, b'$' | b'`' | b'"' | b'\\' | b'\n')
                                || (mode == Mode::HereDoc && c == b'"') =>
                        {
                            self.pos += 1;
                            lit.push(b'\\');
                        }
                        (_, Some(c)) => {
                            flush(&mut parts, &mut lit, text_quoted);
                            parts.push(WordPart::Quoted(vec![c]));
                            self.pos += 2;
                        }
                    }
                }
                b'\''
                    if matches!(
                        mode,
                        Mode::Normal | Mode::Brace | Mode::BraceSlash | Mode::Cond | Mode::Index
                    ) =>
                {
                    flush(&mut parts, &mut lit, text_quoted);
                    self.pos += 1;
                    let rest = &self.src[self.pos..];
                    let Some(end) = rest.iter().position(|&c| c == b'\'') else {
                        return self.eof_err("matching `''");
                    };
                    parts.push(WordPart::Quoted(rest[..end].to_vec()));
                    self.pos += end + 1;
                }
                b'"' if matches!(
                    mode,
                    Mode::Normal
                        | Mode::Brace
                        | Mode::BraceSlash
                        | Mode::Cond
                        | Mode::Arith
                        | Mode::Index
                ) =>
                {
                    flush(&mut parts, &mut lit, text_quoted);
                    self.pos += 1;
                    let inner = self.parse_word(Mode::DQuote)?;
                    if !self.eat(b"\"") {
                        return self.eof_err("matching `\"'");
                    }
                    parts.push(WordPart::DQuote(inner));
                }
                b'$' => {
                    flush(&mut parts, &mut lit, text_quoted);
                    self.pos += 1;
                    match self.parse_dollar(mode)? {
                        Some(p) => parts.push(p),
                        None => lit.push(b'$'),
                    }
                }
                b'`' => {
                    flush(&mut parts, &mut lit, text_quoted);
                    self.pos += 1;
                    parts.push(self.parse_backquote()?);
                }
                _ => {
                    lit.push(b);
                    self.pos += 1;
                }
            }
        }
        flush(&mut parts, &mut lit, text_quoted);
        if mode == Mode::Arith {
            // The closing `))`.
            self.pos += 2;
        }
        Ok(parts)
    }

    fn parse_backquote(&mut self) -> R<WordPart> {
        let mut inner = Vec::new();
        loop {
            match self.peek() {
                None => return self.eof_err("matching ``'"),
                Some(b'`') => {
                    self.pos += 1;
                    break;
                }
                Some(b'\\') if matches!(self.peek_at(1), Some(b'$' | b'`' | b'\\')) => {
                    inner.push(self.src[self.pos + 1]);
                    self.pos += 2;
                }
                Some(c) => {
                    inner.push(c);
                    self.pos += 1;
                }
            }
        }
        let prog = Parser::parse_all(&inner).map_err(|mut e| {
            e.incomplete = false;
            e
        })?;
        Ok(WordPart::CmdSub(prog))
    }

    /// After a `$`: the expansion, or `None` for a literal `$`.
    fn parse_dollar(&mut self, mode: Mode) -> R<Option<WordPart>> {
        let Some(b) = self.peek() else {
            return Ok(None);
        };
        match b {
            b'(' if self.peek_at(1) == Some(b'(') => {
                self.pos += 2;
                let expr = self.parse_word(Mode::Arith)?;
                Ok(Some(WordPart::Arith(expr)))
            }
            b'(' => {
                self.pos += 1;
                let prog = self.parse_compound_list(&[])?;
                self.skip_linebreaks()?;
                if !self.eat(b")") {
                    return self.unexpected();
                }
                Ok(Some(WordPart::CmdSub(prog)))
            }
            b'{' => {
                self.pos += 1;
                self.parse_braced_param().map(Some)
            }
            b'\'' if !matches!(mode, Mode::DQuote | Mode::HereDoc) => {
                self.pos += 1;
                self.parse_ansi_c().map(Some)
            }
            b'"' if !matches!(mode, Mode::DQuote | Mode::HereDoc) => {
                // $"..." (locale translation): a plain double-quoted string.
                self.pos += 1;
                let inner = self.parse_word(Mode::DQuote)?;
                if !self.eat(b"\"") {
                    return self.eof_err("matching `\"'");
                }
                Ok(Some(WordPart::DQuote(inner)))
            }
            b'@' | b'*' | b'#' | b'?' | b'-' | b'$' | b'!' | b'0'..=b'9' => {
                self.pos += 1;
                Ok(Some(WordPart::Param(Box::new(Param::new(
                    vec![b],
                    ParamOp::Plain,
                )))))
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let rest = &self.src[self.pos..];
                let end = rest
                    .iter()
                    .position(|c| !(c.is_ascii_alphanumeric() || *c == b'_'))
                    .unwrap_or(rest.len());
                let name = rest[..end].to_vec();
                self.pos += end;
                Ok(Some(WordPart::Param(Box::new(Param::new(
                    name,
                    ParamOp::Plain,
                )))))
            }
            _ => Ok(None),
        }
    }

    fn parse_braced_param(&mut self) -> R<WordPart> {
        let mut length = false;
        let mut indirect = false;
        match (self.peek(), self.peek_at(1)) {
            // `${#}`, `${!}`: the parameters `#` and `!`.
            (Some(b'#' | b'!'), Some(b'}')) => {}
            (Some(b'#'), Some(b':' | b'-' | b'=' | b'+' | b'?' | b'%' | b'/'))
                if self.peek_at(2) != Some(b'}') => {}
            (Some(b'#'), _) => {
                length = true;
                self.pos += 1;
            }
            (Some(b'!'), _) => {
                indirect = true;
                self.pos += 1;
            }
            _ => {}
        }
        let rest = &self.src[self.pos..];
        let name_len = match rest.first() {
            Some(c) if c.is_ascii_alphabetic() || *c == b'_' => rest
                .iter()
                .position(|c| !(c.is_ascii_alphanumeric() || *c == b'_'))
                .unwrap_or(rest.len()),
            Some(c) if c.is_ascii_digit() => rest
                .iter()
                .position(|c| !c.is_ascii_digit())
                .unwrap_or(rest.len()),
            Some(b'@' | b'*' | b'#' | b'?' | b'-' | b'$' | b'!') => 1,
            None => return self.eof_err("matching `}'"),
            _ => return self.err("bad substitution"),
        };
        let name = rest[..name_len].to_vec();
        self.pos += name_len;
        let mut param = Param::new(name, ParamOp::Plain);
        param.indirect = indirect;

        // `${!prefix*}`, `${!prefix@}`
        if indirect
            && is_name(&param.name)
            && matches!(self.peek(), Some(b'*' | b'@'))
            && self.peek_at(1) == Some(b'}')
        {
            param.op = ParamOp::Names(self.peek() == Some(b'@'));
            param.indirect = false;
            self.pos += 2;
            return Ok(WordPart::Param(Box::new(param)));
        }

        if self.peek() == Some(b'[') && is_name(&param.name) {
            self.pos += 1;
            param.index = Some(match (self.peek(), self.peek_at(1)) {
                (Some(b'@'), Some(b']')) => {
                    self.pos += 2;
                    Subscript::At
                }
                (Some(b'*'), Some(b']')) => {
                    self.pos += 2;
                    Subscript::Star
                }
                _ => {
                    let w = self.parse_word(Mode::Index)?;
                    if !self.eat(b"]") {
                        return self.eof_err("matching `]'");
                    }
                    Subscript::Expr(w)
                }
            });
            // `${!a[@]}`: the keys.
            if indirect
                && matches!(param.index, Some(Subscript::At | Subscript::Star))
                && self.peek() == Some(b'}')
            {
                param.indirect = false;
                param.op = ParamOp::Keys;
                self.pos += 1;
                return Ok(WordPart::Param(Box::new(param)));
            }
        }

        if length {
            if !self.eat(b"}") {
                return self.err("bad substitution");
            }
            param.op = ParamOp::Length;
            return Ok(WordPart::Param(Box::new(param)));
        }
        if self.eat(b"}") {
            return Ok(WordPart::Param(Box::new(param)));
        }
        let colon = self.eat(b":");
        param.op = match self.peek() {
            Some(c @ (b'-' | b'=' | b'?' | b'+')) => {
                self.pos += 1;
                let word = self.parse_word(Mode::Brace)?;
                match c {
                    b'-' => ParamOp::Default(colon, word),
                    b'=' => ParamOp::Assign(colon, word),
                    b'?' => ParamOp::Error(colon, word),
                    _ => ParamOp::Alternate(colon, word),
                }
            }
            None => return self.eof_err("matching `}'"),
            _ if colon => {
                let off = self.parse_arith_part(true)?;
                let len = if self.eat(b":") {
                    Some(self.parse_arith_part(false)?)
                } else {
                    None
                };
                ParamOp::Substring(off, len)
            }
            Some(c @ (b'#' | b'%')) => {
                self.pos += 1;
                let longest = self.eat(&[c]);
                let pat = self.parse_word(Mode::Brace)?;
                if c == b'#' {
                    ParamOp::TrimPrefix(longest, pat)
                } else {
                    ParamOp::TrimSuffix(longest, pat)
                }
            }
            Some(b'/') => {
                self.pos += 1;
                let mode = match self.peek() {
                    Some(b'/') => ReplaceMode::All,
                    Some(b'#') => ReplaceMode::Prefix,
                    Some(b'%') => ReplaceMode::Suffix,
                    _ => ReplaceMode::First,
                };
                if mode != ReplaceMode::First {
                    self.pos += 1;
                }
                let pat = self.parse_word(Mode::BraceSlash)?;
                let rep = if self.eat(b"/") {
                    Some(self.parse_word(Mode::Brace)?)
                } else {
                    None
                };
                ParamOp::Replace(mode, pat, rep)
            }
            Some(c @ (b'^' | b',' | b'~')) => {
                self.pos += 1;
                let all = self.eat(&[c]);
                let op = match c {
                    b'^' => CaseOp::Upper,
                    b',' => CaseOp::Lower,
                    _ => CaseOp::Toggle,
                };
                ParamOp::Case(op, all, self.parse_word(Mode::Brace)?)
            }
            Some(b'@') => {
                self.pos += 1;
                match self.peek() {
                    Some(
                        c @ (b'Q' | b'E' | b'P' | b'A' | b'a' | b'U' | b'u' | b'L' | b'K' | b'k'),
                    ) => {
                        self.pos += 1;
                        ParamOp::Transform(c)
                    }
                    _ => return self.err("bad substitution"),
                }
            }
            _ => return self.err("bad substitution"),
        };
        if !self.eat(b"}") {
            if self.at_eof() {
                return self.eof_err("matching `}'");
            }
            return self.err("bad substitution");
        }
        Ok(WordPart::Param(Box::new(param)))
    }

    /// The offset (`stop_colon`) or length of `${name:off:len}`: text up
    /// to a `:` or the closing `}`, parsed as an arithmetic word.
    fn parse_arith_part(&mut self, stop_colon: bool) -> R<Word> {
        let start = self.pos;
        let mut depth = 0usize;
        // `a ? b : c`: that `:` is part of the expression.
        let mut ternary = 0usize;
        loop {
            let Some(b) = self.peek() else {
                return self.eof_err("matching `}'");
            };
            match b {
                b'(' | b'[' => depth += 1,
                b')' | b']' => depth = depth.saturating_sub(1),
                b'}' if depth == 0 => break,
                b'?' if depth == 0 => ternary += 1,
                b':' if depth == 0 && ternary > 0 => ternary -= 1,
                b':' if depth == 0 && stop_colon => break,
                b'$' if matches!(self.peek_at(1), Some(b'{' | b'(')) => {
                    // A nested expansion: skip it whole.
                    self.pos += 1;
                    let mut p = Parser::new(self.src);
                    p.pos = self.pos;
                    p.parse_dollar(Mode::HereDoc)?;
                    self.pos = p.pos;
                    continue;
                }
                b'\\' => self.pos += 1,
                _ => {}
            }
            self.pos += 1;
        }
        let text = &self.src[start..self.pos];
        let mut p = Parser::new(text);
        p.parse_word(Mode::HereDoc)
    }

    fn parse_ansi_c(&mut self) -> R<WordPart> {
        let mut out = Vec::new();
        loop {
            let Some(b) = self.peek() else {
                return self.eof_err("matching `''");
            };
            self.pos += 1;
            match b {
                b'\'' => break,
                b'\\' => {
                    let Some(c) = self.peek() else { continue };
                    self.pos += 1;
                    match c {
                        b'n' => out.push(b'\n'),
                        b't' => out.push(b'\t'),
                        b'r' => out.push(b'\r'),
                        b'a' => out.push(7),
                        b'b' => out.push(8),
                        b'e' | b'E' => out.push(27),
                        b'f' => out.push(12),
                        b'v' => out.push(11),
                        b'0'..=b'7' => {
                            let mut v = u32::from(c - b'0');
                            for _ in 0..2 {
                                match self.peek() {
                                    Some(d @ b'0'..=b'7') => {
                                        v = v * 8 + u32::from(d - b'0');
                                        self.pos += 1;
                                    }
                                    _ => break,
                                }
                            }
                            out.push(v as u8);
                        }
                        b'x' => {
                            let mut v = 0u32;
                            let mut n = 0;
                            while n < 2 {
                                match self.peek().and_then(|d| (d as char).to_digit(16)) {
                                    Some(d) => {
                                        v = v * 16 + d;
                                        self.pos += 1;
                                        n += 1;
                                    }
                                    None => break,
                                }
                            }
                            if n == 0 {
                                out.extend_from_slice(b"\\x");
                            } else {
                                out.push(v as u8);
                            }
                        }
                        b'\\' | b'\'' | b'"' | b'?' => out.push(c),
                        _ => {
                            out.push(b'\\');
                            out.push(c);
                        }
                    }
                }
                _ => out.push(b),
            }
        }
        Ok(WordPart::Quoted(out))
    }
}

/// Whether `w` is the plain word `op`.
fn op_is(w: &Word, op: &[u8]) -> bool {
    matches!(w.as_slice(), [WordPart::Lit(s)] if s == op)
}

/// Whether the last `[[ ]]` token is a pattern-matching operator, so that
/// `!(` next starts an extended pattern rather than negating.
fn cond_after_match_op(toks: &[CondToken]) -> bool {
    matches!(toks.last(), Some(CondToken::Word(w))
        if op_is(w, b"==") || op_is(w, b"=") || op_is(w, b"!="))
}

/// Builtins whose arguments may be assignments (`declare a=(1 2)`).
fn is_declaration(w: &[u8]) -> bool {
    matches!(
        w,
        b"declare" | b"typeset" | b"local" | b"export" | b"readonly"
    )
}

/// The index of the `]` that closes the `[` at `open` in `s`, if it
/// comes before the end of the word.
fn close_bracket(s: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open + 1;
    while i < s.len() {
        match s[i] {
            b'[' => depth += 1,
            b']' if depth == 0 => return Some(i),
            b']' => depth -= 1,
            b'\\' => i += 1,
            q @ (b'\'' | b'"') => {
                i += 1;
                while i < s.len() && s[i] != q {
                    if q == b'"' && s[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'\n' | b';' | b'|' | b'&' | b'<' | b'>' => return None,
            _ => {}
        }
        i += 1;
    }
    None
}

/// Tilde expansion after the `:`s of an assignment value
/// (`PATH=~/bin:~x/bin`): splits the unquoted text into `Tilde` parts.
fn colon_tildes(word: Word) -> Word {
    let n = word.len();
    let mut out = Vec::with_capacity(n);
    for (pi, part) in word.into_iter().enumerate() {
        let WordPart::Lit(text) = part else {
            out.push(part);
            continue;
        };
        let last = pi + 1 == n;
        let mut lit = Vec::new();
        let mut i = 0;
        while i < text.len() {
            if text[i] == b':' && text.get(i + 1) == Some(&b'~') {
                let start = i + 2;
                let end = text[start..]
                    .iter()
                    .position(|&b| b == b'/' || b == b':')
                    .map_or(text.len(), |e| start + e);
                let user = &text[start..end];
                if (end < text.len() || last)
                    && (user.is_empty() || is_name(user) || user == b"+" || user == b"-")
                {
                    lit.push(b':');
                    out.push(WordPart::Lit(std::mem::take(&mut lit)));
                    out.push(WordPart::Tilde(user.to_vec()));
                    i = end;
                    continue;
                }
            }
            lit.push(text[i]);
            i += 1;
        }
        if !lit.is_empty() {
            out.push(WordPart::Lit(lit));
        }
    }
    out
}

/// The text of a word with quotes removed and no expansion: for
/// here-document delimiters.
fn flatten_literal(word: &Word, out: &mut Vec<u8>) {
    for p in word {
        match p {
            WordPart::Lit(s) | WordPart::Quoted(s) => out.extend_from_slice(s),
            WordPart::DQuote(inner) => flatten_literal(inner, out),
            WordPart::Tilde(u) => {
                out.push(b'~');
                out.extend_from_slice(u);
            }
            WordPart::Param(p) => {
                out.push(b'$');
                out.extend_from_slice(&p.name);
            }
            WordPart::CmdSub(_)
            | WordPart::Arith(_)
            | WordPart::ProcSub(..)
            | WordPart::Assign(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lit(s: &str) -> Word {
        vec![WordPart::Lit(s.as_bytes().to_vec())]
    }

    fn simple(p: &Program) -> &SimpleCommand {
        match &p[0].and_or.first.commands[0] {
            Command::Simple(s) => s,
            c => panic!("not simple: {c:?}"),
        }
    }

    #[test]
    fn words_and_quotes() {
        let p = Parser::parse_all(b"echo a 'b c' \"d $x\" e\\ f").unwrap();
        let s = simple(&p);
        assert_eq!(s.words.len(), 5);
        assert_eq!(s.words[0], lit("echo"));
        assert_eq!(s.words[2], vec![WordPart::Quoted(b"b c".to_vec())]);
        assert_eq!(
            s.words[4],
            vec![
                WordPart::Lit(b"e".to_vec()),
                WordPart::Quoted(b" ".to_vec()),
                WordPart::Lit(b"f".to_vec())
            ]
        );
    }

    #[test]
    fn pipelines_and_lists() {
        let p = Parser::parse_all(b"a | b && ! c || d; e &").unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].and_or.first.commands.len(), 2);
        assert_eq!(p[0].and_or.rest.len(), 2);
        assert!(p[0].and_or.rest[0].1.negate);
        assert!(p[1].background);
    }

    #[test]
    fn compound_commands() {
        let src = b"if a; then b; elif c; then d; else e; fi\nfor i in 1 2; do echo $i; done\nwhile x; do y; done\ncase $v in a|b) one;; *) two;; esac\nf() { echo hi; }\n";
        let p = Parser::parse_all(src).unwrap();
        assert_eq!(p.len(), 5);
        assert!(matches!(
            p[4].and_or.first.commands[0],
            Command::FuncDef(..)
        ));
    }

    #[test]
    fn redirections_and_heredoc() {
        let p = Parser::parse_all(b"cat <<EOF >out 2>&1\nhello $x\nEOF\necho done").unwrap();
        assert_eq!(p.len(), 2);
        let s = simple(&p);
        assert_eq!(s.redirects.len(), 3);
        match &s.redirects[0].target {
            RedirTarget::HereDoc(b) => assert_eq!(b.borrow().len(), 3),
            t => panic!("{t:?}"),
        }
        assert_eq!(s.redirects[2].fd, Some(2));
    }

    #[test]
    fn incomplete_input() {
        for src in [
            &b"if true; then"[..],
            b"echo 'abc",
            b"echo \"x",
            b"for i in a; do",
            b"cat <<E\nx\n",
            b"a |",
            b"{ echo",
        ] {
            let e = Parser::parse_all(src).unwrap_err();
            assert!(e.incomplete, "{}: {e}", String::from_utf8_lossy(src));
        }
        let e = Parser::parse_all(b"fi").unwrap_err();
        assert!(!e.incomplete);
    }

    #[test]
    fn assignments() {
        let p = Parser::parse_all(b"A=1 B=\"x y\" cmd C=2").unwrap();
        let s = simple(&p);
        assert_eq!(s.assigns.len(), 2);
        assert_eq!(s.words.len(), 2);
    }

    #[test]
    fn array_assignments_and_operators() {
        let p = Parser::parse_all(b"a[i+1]=x b+=(1 [k]=v) c=~/x:~/y declare d=(2)").unwrap();
        let s = simple(&p);
        assert_eq!(s.assigns.len(), 3);
        assert!(s.assigns[0].index.is_some());
        let AssignValue::Array(items) = &s.assigns[1].value else {
            panic!("not an array");
        };
        assert!(s.assigns[1].append && items.len() == 2 && items[1].key.is_some());
        let AssignValue::Scalar(w) = &s.assigns[2].value else {
            panic!("not a scalar");
        };
        assert_eq!(
            w.iter().filter(|p| matches!(p, WordPart::Tilde(_))).count(),
            2
        );
        assert!(matches!(s.words[1][0], WordPart::Assign(_)));

        let p =
            Parser::parse_all(b"echo ${a[@]:1:2} ${x//a/b} ${!p*} ${!a[@]} ${y@Q} ${z^^}").unwrap();
        let ops: Vec<_> = simple(&p).words[1..]
            .iter()
            .map(|w| match &w[0] {
                WordPart::Param(p) => p.op.clone(),
                w => panic!("{w:?}"),
            })
            .collect();
        assert!(matches!(ops[0], ParamOp::Substring(_, Some(_))));
        assert!(matches!(ops[1], ParamOp::Replace(ReplaceMode::All, ..)));
        assert_eq!(ops[2], ParamOp::Names(false));
        assert_eq!(ops[3], ParamOp::Keys);
        assert_eq!(ops[4], ParamOp::Transform(b'Q'));
        assert!(matches!(ops[5], ParamOp::Case(CaseOp::Upper, true, _)));
    }

    #[test]
    fn params_and_substitutions() {
        let p =
            Parser::parse_all(b"echo ${x:-def} ${#y} ${z%%.*} $(ls | wc) `pwd` $((1+2))").unwrap();
        let s = simple(&p);
        assert_eq!(s.words.len(), 7);
        assert!(matches!(&s.words[4][0], WordPart::CmdSub(_)));
        assert!(matches!(&s.words[6][0], WordPart::Arith(_)));
    }
}
