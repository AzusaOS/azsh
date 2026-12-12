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

use std::cell::RefCell;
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
        }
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
        1 + self.src[..self.pos.min(self.src.len())]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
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
        let mut cmd = SimpleCommand::default();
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
                && let Some((name, value)) = self.try_assignment()?
            {
                cmd.assigns.push((name, value));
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

    fn try_assignment(&mut self) -> R<Option<(Vec<u8>, Word)>> {
        let rest = &self.src[self.pos..];
        let Some(eq) = rest.iter().position(|&b| b == b'=') else {
            return Ok(None);
        };
        let mut name_end = eq;
        if eq > 0 && rest[eq - 1] == b'+' {
            name_end = eq - 1;
        }
        if !is_name(&rest[..name_end]) {
            return Ok(None);
        }
        if name_end != eq {
            return self.err("+= assignments are not supported yet");
        }
        let name = rest[..name_end].to_vec();
        self.pos += eq + 1;
        if self.peek() == Some(b'(') {
            return self.err("array assignments are not supported yet");
        }
        let value = self.parse_word(Mode::Normal)?;
        Ok(Some((name, value)))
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
            if (is_name(user) || user.is_empty())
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
                    Mode::Brace => return self.eof_err("matching `}'"),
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
                b'\'' if matches!(mode, Mode::Normal | Mode::Brace | Mode::Cond) => {
                    flush(&mut parts, &mut lit, text_quoted);
                    self.pos += 1;
                    let rest = &self.src[self.pos..];
                    let Some(end) = rest.iter().position(|&c| c == b'\'') else {
                        return self.eof_err("matching `''");
                    };
                    parts.push(WordPart::Quoted(rest[..end].to_vec()));
                    self.pos += end + 1;
                }
                b'"' if matches!(mode, Mode::Normal | Mode::Brace | Mode::Cond | Mode::Arith) => {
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
                Ok(Some(WordPart::Param(Box::new(Param {
                    name: vec![b],
                    op: ParamOp::Plain,
                }))))
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let rest = &self.src[self.pos..];
                let end = rest
                    .iter()
                    .position(|c| !(c.is_ascii_alphanumeric() || *c == b'_'))
                    .unwrap_or(rest.len());
                let name = rest[..end].to_vec();
                self.pos += end;
                Ok(Some(WordPart::Param(Box::new(Param {
                    name,
                    op: ParamOp::Plain,
                }))))
            }
            _ => Ok(None),
        }
    }

    fn parse_braced_param(&mut self) -> R<WordPart> {
        let mut length = false;
        if self.peek() == Some(b'#') && !matches!(self.peek_at(1), Some(b'}')) {
            length = true;
            self.pos += 1;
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
        if length {
            if !self.eat(b"}") {
                return self.err("bad substitution");
            }
            return Ok(WordPart::Param(Box::new(Param {
                name,
                op: ParamOp::Length,
            })));
        }
        if self.eat(b"}") {
            return Ok(WordPart::Param(Box::new(Param {
                name,
                op: ParamOp::Plain,
            })));
        }
        let colon = self.eat(b":");
        let kind = match self.peek() {
            Some(c @ (b'-' | b'=' | b'?' | b'+')) => {
                self.pos += 1;
                c
            }
            Some(c @ (b'#' | b'%')) if !colon => {
                self.pos += 1;
                let longest = self.eat(&[c]);
                let pat = self.parse_word(Mode::Brace)?;
                if !self.eat(b"}") {
                    return self.eof_err("matching `}'");
                }
                let op = if c == b'#' {
                    ParamOp::TrimPrefix(longest, pat)
                } else {
                    ParamOp::TrimSuffix(longest, pat)
                };
                return Ok(WordPart::Param(Box::new(Param { name, op })));
            }
            None => return self.eof_err("matching `}'"),
            _ => return self.err("bad substitution (this form is not supported yet)"),
        };
        let word = self.parse_word(Mode::Brace)?;
        if !self.eat(b"}") {
            return self.eof_err("matching `}'");
        }
        let op = match kind {
            b'-' => ParamOp::Default(colon, word),
            b'=' => ParamOp::Assign(colon, word),
            b'?' => ParamOp::Error(colon, word),
            _ => ParamOp::Alternate(colon, word),
        };
        Ok(WordPart::Param(Box::new(Param { name, op })))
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
            WordPart::CmdSub(_) | WordPart::Arith(_) | WordPart::ProcSub(..) => {}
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
    fn params_and_substitutions() {
        let p =
            Parser::parse_all(b"echo ${x:-def} ${#y} ${z%%.*} $(ls | wc) `pwd` $((1+2))").unwrap();
        let s = simple(&p);
        assert_eq!(s.words.len(), 7);
        assert!(matches!(&s.words[4][0], WordPart::CmdSub(_)));
        assert!(matches!(&s.words[6][0], WordPart::Arith(_)));
    }
}
