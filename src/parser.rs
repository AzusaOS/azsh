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
use std::collections::HashMap;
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
    /// Messages printed before this one, each with its own line (what
    /// `[[ ]]` found wrong before its `syntax error near`).
    pub notes: Vec<(usize, String)>,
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
    b"time",
    b"select",
    b"coproc",
];

/// The alias table: name to replacement text.
pub type Aliases = HashMap<Vec<u8>, Vec<u8>>;

/// Text an alias expansion put in the input: no alias in `names` is
/// expanded again inside it (no self-recursion), and when the
/// replacement ended with a blank the word after it is checked too.
#[derive(Clone, Debug)]
struct AliasSpan {
    start: usize,
    end: usize,
    names: Vec<Vec<u8>>,
    blank: bool,
}

/// An alias the parser found: the reader replaces `start..end` with
/// `value` and parses the command again.
#[derive(Clone, Debug)]
struct Splice {
    start: usize,
    end: usize,
    name: Vec<u8>,
    value: Vec<u8>,
}

/// The `msg` of the error that asks the [`Reader`] to splice an alias in.
const SPLICE_MSG: &str = "alias expansion";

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
    /// A substring offset or length, already delimited by the caller.
    ArithPart,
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
    line: usize,
    delim: Vec<u8>,
    strip_tabs: bool,
    quoted: bool,
    body: Rc<RefCell<HereDocBody>>,
}

/// The syntax error of more than 16 here-documents on one line, which
/// ends the shell.
pub const HEREDOC_MAX_MSG: &str = "maximum here-document count exceeded";

/// The parser, over one input buffer.
pub struct Parser<'a> {
    src: &'a [u8],
    pos: usize,
    pending: Vec<PendingHereDoc>,
    /// At a true EOF, an unterminated here-document still supplies input.
    final_input: bool,
    /// While reading incrementally, the next line is here-document text.
    waiting_for_heredoc: bool,
    /// A closing parenthesis may follow a here-document delimiter.
    in_substitution: bool,
    warnings: Vec<(usize, String)>,
    /// Parse extended glob groups as part of ordinary words.
    extglob: bool,
    /// POSIX quoting rules inside double-quoted parameter expansions.
    posix: bool,
    pub(crate) encoding: crate::encoding::Encoding,
    /// A syntax error occurred within a current-shell substitution.
    substitution_error: bool,
    /// An operator where an array element should have been.
    invalid_array_item: bool,
    /// Reading the right side of `[[ =~ ]]`: `(`, `)` and `|` are text.
    regex: bool,
    /// The last line number computed, and where: lines are counted from
    /// there.
    line_cache: Cell<(usize, usize)>,
    aliases: Option<&'a Aliases>,
    spans: Vec<AliasSpan>,
    splice: Option<Splice>,
    /// Compound commands being parsed, with the line each started on, for
    /// "unexpected end of file from `if' command on line 1".
    open: Vec<(&'static str, usize)>,
    /// Reading a `${...}` that is in double quotes.
    in_dq_param: bool,
    /// Reading the word of `${x-word}` (`-`, `=`, `+`) in double
    /// quotes.
    dq_default: bool,
    /// Reading a `"..."` inside the word of a `"${x-word}"`: there a
    /// backslash quotes any character, as outside double quotes.
    dq_unescape: bool,
    /// Reading an unquoted here-document body (outside any `$(...)`):
    /// `$'...'` in a `${...}` there is text.
    heredoc: bool,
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
            final_input: false,
            waiting_for_heredoc: false,
            in_substitution: false,
            warnings: Vec::new(),
            extglob: false,
            posix: false,
            encoding: crate::encoding::Encoding::Utf8,
            substitution_error: false,
            invalid_array_item: false,
            regex: false,
            line_cache: Cell::new((0, 1)),
            aliases: None,
            spans: Vec::new(),
            splice: None,
            open: Vec::new(),
            in_dq_param: false,
            dq_default: false,
            dq_unescape: false,
            heredoc: false,
        }
    }

    /// Counts lines from `line` (1-based) instead of 1: for input read
    /// in pieces, so that `$LINENO` and messages give the line in the
    /// whole input.
    pub fn starting_at_line(self, line: usize) -> Self {
        self.line_cache.set((0, line.max(1)));
        self
    }

    /// Enables or disables parsing extended glob groups outside `[[ ... ]]`.
    pub fn with_extglob(mut self, enabled: bool) -> Self {
        self.extglob = enabled;
        self
    }

    fn nested<'b>(&self, src: &'b [u8]) -> Parser<'b> {
        let mut parser = Parser::new(src).with_extglob(self.extglob);
        parser.posix = self.posix;
        parser.encoding = self.encoding;
        parser
    }

    /// A parser for `src` that expands the aliases of `aliases`. An alias
    /// found makes [`next_command`](Parser::next_command) fail with an
    /// error that only a [`Reader`] handles: use a [`Reader`] to parse
    /// with aliases.
    pub fn with_aliases(src: &'a [u8], aliases: &'a Aliases) -> Self {
        let mut p = Parser::new(src);
        p.aliases = Some(aliases);
        p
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
            line -= self.newlines(pos, from);
            from = pos;
        }
        line += self.newlines(from, pos);
        self.line_cache.set((pos, line));
        line
    }

    /// The newlines in `src[a..b]`, except those of alias text spliced
    /// in: as bash, an alias does not move the line number.
    fn newlines(&self, a: usize, b: usize) -> usize {
        self.src[a..b]
            .iter()
            .enumerate()
            .filter(|&(i, &c)| {
                c == b'\n' && !self.spans.iter().any(|s| s.start <= a + i && a + i < s.end)
            })
            .count()
    }

    fn err<T>(&self, msg: impl Into<String>) -> R<T> {
        Err(ParseError {
            msg: msg.into(),
            incomplete: false,
            line: self.line(),
            notes: Vec::new(),
        })
    }

    fn eof_err<T>(&self, what: &str) -> R<T> {
        // As bash words it: the end of a `-c` string or file counts as one
        // more line.
        let mut line = self.line();
        let msg = if what.starts_with("matching") {
            format!("unexpected EOF while looking for {what}")
        } else {
            if !self.src.ends_with(b"\n") {
                line += 1;
            }
            // A line continuation at the very end counts one more.
            let body = self.src.strip_suffix(b"\n").unwrap_or(self.src);
            if body.iter().rev().take_while(|&&b| b == b'\\').count() % 2 == 1 {
                line += 1;
            }
            match self.open.last() {
                Some((kw, l)) => {
                    format!("syntax error: unexpected end of file from `{kw}' command on line {l}")
                }
                None => "syntax error: unexpected end of file".to_string(),
            }
        };
        Err(ParseError {
            msg,
            incomplete: true,
            line,
            notes: Vec::new(),
        })
    }

    fn unexpected<T>(&self) -> R<T> {
        if self.at_eof() {
            return self.eof_err("a command");
        }
        let tok = self.peek_token();
        let tok = if tok == b"\n" { &b"newline"[..] } else { tok };
        self.err(format!(
            "syntax error near unexpected token `{}'",
            String::from_utf8_lossy(tok)
        ))
    }

    /// After `name(`: the `)` is missing (bash names the end of the input
    /// `newline` there).
    fn unexpected_in_funcdef<T>(&self) -> R<T> {
        if self.at_eof() {
            return self.err("syntax error near unexpected token `newline'");
        }
        self.unexpected()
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
        let mut end_line = hd.line;
        let warn = |line| {
            (
                line,
                format!(
                    "warning: here-document at line {} delimited by end-of-file (wanted `{}')",
                    hd.line,
                    String::from_utf8_lossy(&hd.delim)
                ),
            )
        };
        // Test the logical line after joining unquoted continuations.
        // Track its start in the output to avoid copying long lines.
        let mut logical_start = 0;
        let mut continued = false;
        loop {
            if self.at_eof() {
                if self.final_input {
                    self.warnings.push(warn(end_line));
                    break;
                }
                self.waiting_for_heredoc = true;
                return self.eof_err(&format!(
                    "here-document delimiter `{}'",
                    String::from_utf8_lossy(&hd.delim)
                ));
            }
            end_line = self.line();
            let rest = &self.src[self.pos..];
            let (line, next) = match rest.iter().position(|&b| b == b'\n') {
                Some(i) => (&rest[..i], self.pos + i + 1),
                None => (rest, self.src.len()),
            };
            let mut l = line;
            if hd.strip_tabs && !continued {
                // A quoted delimiter may itself start with a tab.
                if l == hd.delim {
                    self.pos = next;
                    break;
                }
                while let Some(b'\t') = l.first() {
                    l = &l[1..];
                }
            }
            // Bash accepts `EOF)` (and blanks before the closing
            // parenthesis) inside a substitution, with an EOF warning.
            if self.in_substitution
                && !continued
                && let Some(suffix) = l.strip_prefix(hd.delim.as_slice())
                && let Some(n) = suffix.iter().position(|&b| !matches!(b, b' ' | b'\t'))
                && suffix[n] == b')'
            {
                self.pos += line.len() - suffix.len() + n;
                self.warnings.push(warn(end_line));
                break;
            }
            self.pos = next;
            let backslashes = l.iter().rev().take_while(|&&b| b == b'\\').count();
            continued = !hd.quoted && backslashes % 2 == 1 && line.len() < rest.len();
            if continued {
                body.extend_from_slice(&l[..l.len() - 1]);
            } else {
                body.extend_from_slice(l);
                if body[logical_start..] == hd.delim {
                    body.truncate(logical_start);
                    break;
                }
                body.push(b'\n');
                logical_start = body.len();
            }
        }
        let text = body.clone();
        let word = if hd.quoted {
            vec![WordPart::Quoted(body)]
        } else {
            // As bash, a body that does not parse is an error when it is
            // expanded.
            let mut p = self.nested(&body);
            p.heredoc = true;
            match p.parse_word(Mode::HereDoc) {
                Ok(w) => w,
                Err(e) => vec![WordPart::Unparsed(body.clone(), e.msg, hd.line + e.line)],
            }
        };
        *hd.body.borrow_mut() = HereDocBody { word, text };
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
            self.skip_blanks();
            let newline = !separated && self.peek() == Some(b'\n');
            items.push(ListItem {
                and_or,
                background,
                newline,
            });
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
            if !self.final_input {
                return self.eof_err("here-document body");
            }
            for hd in std::mem::take(&mut self.pending) {
                self.read_heredoc(hd)?;
            }
        }
        Ok(Some(items))
    }

    /// A list inside a compound command, up to one of `ends` (reserved
    /// words), a `)` or a `;;`.
    fn parse_compound_list(&mut self, ends: &[&[u8]]) -> R<Program> {
        self.parse_list_until(ends, false)
    }

    fn parse_list_until(&mut self, ends: &[&[u8]], brace_sub: bool) -> R<Program> {
        let mut items = Vec::new();
        loop {
            self.skip_linebreaks()?;
            // A closing brace after a list terminator ends a substitution
            // even when followed by another part of the same word.
            if brace_sub && self.peek() == Some(b'}') {
                break;
            }
            if self.at_eof() {
                if brace_sub {
                    return self.eof_err("matching `}'").map_err(|mut e| {
                        e.line += usize::from(!self.src.ends_with(b"\n"));
                        e
                    });
                }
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
            let mut newline = false;
            if self.starts_with(b"&") && !self.starts_with(b"&&") {
                self.pos += 1;
                background = true;
            } else if self.starts_with(b";") && !self.starts_with(b";;") && !self.starts_with(b";&")
            {
                self.pos += 1;
            } else if self.peek() == Some(b'\n') {
                self.newline()?;
                newline = true;
            } else if !(self.at_eof()
                || self.peek() == Some(b')')
                || (brace_sub && self.peek() == Some(b'}'))
                || self.starts_with(b";;")
                || self.starts_with(b";&")
                || self.peek_reserved().is_some_and(|w| ends.contains(&w)))
            {
                return self.unexpected();
            }
            items.push(ListItem {
                and_or,
                background,
                newline,
            });
        }
        if items.is_empty() && !brace_sub {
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
        // `time`, `time -p` and `!` are flags on one pipeline. Collect
        // them before parsing the commands, even when interleaved.
        let (mut negate, mut timed, mut posix) = (false, false, false);
        let pipeline = loop {
            self.check_alias()?;
            if self.eat_reserved(b"time") {
                timed = true;
                loop {
                    self.skip_blanks();
                    let w = self.peek_bare();
                    match w {
                        b"-p" => posix = true,
                        b"--" => {
                            // `time --` prints back as `time -p`.
                            posix = true;
                            self.pos += 2;
                            self.skip_blanks();
                            break;
                        }
                        _ => break,
                    }
                    self.pos += w.len();
                }
                if self.at_command_end() {
                    break None;
                }
                continue;
            }
            if !self.eat_reserved(b"!") {
                break Some(self.parse_pipeline_commands()?);
            }
            negate = !negate;
            self.skip_blanks();
            // A bare `!` negates the status of an empty simple command.
            if matches!(self.peek(), None | Some(b'\n'))
                || (self.peek() == Some(b';') && !matches!(self.peek_at(1), Some(b';' | b'&')))
                || (self.peek() == Some(b'&')
                    && !self.starts_with(b"&&")
                    && !self.starts_with(b"&>"))
            {
                break Some(vec![Command::Simple(SimpleCommand {
                    line: self.line(),
                    ..SimpleCommand::default()
                })]);
            }
        };
        let commands = if timed {
            let pipeline = pipeline.map(|commands| {
                Box::new(Pipeline {
                    negate: false,
                    commands,
                })
            });
            vec![Command::Compound(
                Box::new(Compound::Time { posix, pipeline }),
                Vec::new(),
            )]
        } else {
            pipeline.expect("only a bare time has no commands")
        };
        Ok(Pipeline { negate, commands })
    }

    fn parse_pipeline_commands(&mut self) -> R<Vec<Command>> {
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
                    var: None,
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
        Ok(commands)
    }

    /// Whether nothing of a command follows: the end of the input, a
    /// newline, or an operator that ends a pipeline.
    fn at_command_end(&self) -> bool {
        match self.peek() {
            None | Some(b'\n' | b';' | b')') => true,
            Some(b'&') => !self.starts_with(b"&>"),
            Some(b'|') => true,
            _ => false,
        }
    }

    /// At a word in command position: when it is an alias to expand here,
    /// asks the reader for the splice (with an error only it handles).
    fn check_alias(&mut self) -> R<()> {
        let Some(map) = self.aliases else {
            return Ok(());
        };
        let rest = &self.src[self.pos..];
        let end = rest
            .iter()
            .position(|&b| is_meta(b) || matches!(b, b'"' | b'\'' | b'\\' | b'`'))
            .unwrap_or(rest.len());
        if end == 0 || matches!(rest.get(end), Some(b'"' | b'\'' | b'\\' | b'`')) {
            return Ok(());
        }
        let word = &rest[..end];
        // POSIX reserves these words before alias expansion, including
        // when a preceding alias ended with whitespace.
        if self.posix && RESERVED.contains(&word) {
            return Ok(());
        }
        let Some(value) = map.get(word) else {
            return Ok(());
        };
        let p = self.pos;
        if self
            .spans
            .iter()
            .any(|s| s.start <= p && p < s.end && s.names.iter().any(|n| n == word))
        {
            return Ok(());
        }
        self.splice = Some(Splice {
            start: p,
            end: p + end,
            name: word.to_vec(),
            value: value.clone(),
        });
        self.err(SPLICE_MSG)
    }

    /// After a word: whether the next one follows an alias whose text
    /// ended with a blank, and is to be checked for an alias too.
    fn after_blank_alias(&self) -> bool {
        let p = self.pos;
        self.spans.iter().any(|s| {
            s.blank && s.end <= p && self.src[s.end..p].iter().all(|b| matches!(b, b' ' | b'\t'))
        })
    }

    fn parse_command(&mut self) -> R<Command> {
        self.skip_blanks();
        if self.at_eof() {
            return self.eof_err("a command");
        }
        self.check_alias()?;
        let line = self.line();
        let kw = match self.peek_reserved() {
            Some(b"if") => "if",
            Some(b"while") => "while",
            Some(b"until") => "until",
            Some(b"for") => "for",
            Some(b"select") => "select",
            Some(b"case") => "case",
            Some(b"{") => "{",
            Some(b"[[") => "[[",
            _ if self.peek() == Some(b'(') && !self.starts_with(b"((") => "(",
            _ => "",
        };
        if kw.is_empty() {
            return self.parse_command_inner();
        }
        self.open.push((kw, line));
        let r = self.parse_command_inner();
        if r.is_ok() {
            self.open.pop();
        }
        r
    }

    /// `( list )`, from its `(`.
    fn parse_subshell(&mut self) -> R<Command> {
        self.pos += 1;
        let body = self.parse_compound_list(&[])?;
        if !self.eat(b")") {
            return self.unexpected();
        }
        self.finish_compound(Compound::Subshell(body))
    }

    fn parse_command_inner(&mut self) -> R<Command> {
        if self.starts_with(b"((") {
            let (start, pending) = (self.pos, self.pending.len());
            self.pos += 2;
            match self.parse_word(Mode::Arith) {
                Ok(expr) => return self.finish_compound(Compound::Arith(expr, self.line())),
                // `((cmd) )`: nested subshells, as bash reads it.
                Err(e) if !e.incomplete => {
                    self.pos = start;
                    self.pending.truncate(pending);
                    return self.parse_subshell();
                }
                Err(e) => return Err(e),
            }
        }
        if self.peek() == Some(b'(') {
            return self.parse_subshell();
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
            Some(b"select") => {
                self.pos += 6;
                let c = self.parse_select()?;
                self.finish_compound(c)
            }
            Some(b"coproc") => {
                self.pos += 6;
                self.parse_coproc()
            }
            Some(b"time") => {
                // `time` after `|`: a command of that name.
                self.parse_simple()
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
                // Preserve raw names. Quoting and substitutions cause a
                // diagnostic only if the definition actually executes.
                let start = self.pos;
                if self.parse_word(Mode::Normal)?.is_empty() {
                    return self.unexpected();
                }
                let name = self.src[start..self.pos].to_vec();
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
        let line = self.line();
        self.skip_linebreaks()?;
        let opening = self.line();
        let body = self.parse_command()?;
        if !matches!(body, Command::Compound(..)) {
            return self.err("syntax error: function body must be a compound command");
        }
        Ok(Command::FuncDef(
            name,
            Rc::new(body),
            line,
            opening,
            self.line(),
        ))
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

    /// The body of `for` and `select`: `do list; done`, or `{ list; }`.
    fn parse_do_body(&mut self) -> R<Program> {
        self.skip_linebreaks()?;
        if self.eat_reserved(b"{") {
            let body = self.parse_compound_list(&[b"}"])?;
            self.expect_reserved("}")?;
            return Ok(body);
        }
        self.expect_reserved("do")?;
        let body = self.parse_compound_list(&[b"done"])?;
        self.expect_reserved("done")?;
        Ok(body)
    }

    /// `for (( init; cond; step ))`, after the `((`.
    fn parse_arith_for(&mut self) -> R<Compound> {
        let line = self.line();
        let start = self.pos;
        let expr = self.parse_word(Mode::Arith)?;
        let mut parts = split_word(expr, b';');
        if parts.len() != 3 {
            // Bash's two lines: the error, then the text.
            let what = if parts.len() < 3 {
                "arithmetic expression required"
            } else {
                "`;' unexpected"
            };
            return self.err(format!(
                "syntax error: {what}\nsyntax error: `(({}'",
                String::from_utf8_lossy(&self.src[start..self.pos])
            ));
        }
        let step = parts.pop().unwrap_or_default();
        let cond = parts.pop().unwrap_or_default();
        let init = parts.pop().unwrap_or_default();
        self.skip_blanks();
        if self.peek() == Some(b';') {
            self.pos += 1;
        }
        let body = self.parse_do_body()?;
        Ok(Compound::ArithFor {
            line,
            init,
            cond,
            step,
            body,
        })
    }

    /// The `name [in words];` of `for` and `select`.
    fn parse_for_head(&mut self) -> R<(Vec<u8>, Option<Vec<Word>>)> {
        self.skip_blanks();
        // The name is checked when the loop runs, without expanding it.
        let start = self.pos;
        if self.parse_word(Mode::Normal)?.is_empty() {
            return self.unexpected();
        }
        let var = self.src[start..self.pos].to_vec();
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
        Ok((var, words))
    }

    fn parse_select(&mut self) -> R<Compound> {
        let line = self.line();
        let (var, words) = self.parse_for_head()?;
        let body = self.parse_do_body()?;
        Ok(Compound::Select {
            var,
            words,
            body,
            line,
        })
    }

    /// `coproc [NAME] command`, after `coproc`.
    fn parse_coproc(&mut self) -> R<Command> {
        self.skip_blanks();
        let mut name = b"COPROC".to_vec();
        let w = self.peek_bare();
        // A name before a compound command is validated when the
        // coprocess runs, so an invalid identifier does not stop parsing.
        if !w.is_empty() && !RESERVED.contains(&w) {
            let save = self.pos;
            self.pos += w.len();
            self.skip_blanks();
            let compound = self.starts_with(b"(")
                || matches!(
                    self.peek_reserved(),
                    Some(b"{" | b"if" | b"while" | b"until" | b"for" | b"select" | b"case" | b"[[")
                );
            if compound {
                name = w.to_vec();
            } else {
                self.pos = save;
            }
        }
        let body = self.parse_command()?;
        Ok(Command::Compound(
            Box::new(Compound::Coproc {
                name,
                body: Box::new(body),
            }),
            Vec::new(),
        ))
    }

    fn parse_for(&mut self) -> R<Compound> {
        self.skip_blanks();
        let line = self.line();
        if self.starts_with(b"((") {
            self.pos += 2;
            return self.parse_arith_for();
        }
        let (var, words) = self.parse_for_head()?;
        let body = self.parse_do_body()?;
        Ok(Compound::For {
            var,
            words,
            body,
            line,
        })
    }

    fn parse_case(&mut self) -> R<Compound> {
        self.skip_blanks();
        let line = self.line();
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
        Ok(Compound::Case { word, arms, line })
    }

    /// `[[ ... ]]`, after the `[[`. The expression is checked as it is
    /// read, so that an error names the first token that does not fit,
    /// as bash does; [`CondToken`]s are kept in source order.
    fn parse_cond(&mut self) -> R<Compound> {
        let line = self.line();
        let mut st = CondState {
            toks: Vec::new(),
            cur: CondTok::Eof,
            text: Vec::new(),
            line,
            prev: (Vec::new(), line),
            notes: Vec::new(),
        };
        self.cond_read(&mut st, true)?;
        self.cond_or(&mut st)?;
        match st.cur {
            CondTok::End => Ok(Compound::Cond(st.toks, line)),
            CondTok::Eof => {
                st.notes
                    .push((self.line(), "unexpected EOF while looking for `]]'".into()));
                self.cond_eof(st)
            }
            _ => {
                let t = String::from_utf8_lossy(&st.text).into_owned();
                self.cond_fail(
                    st,
                    format!("syntax error in conditional expression: unexpected token `{t}'"),
                )
            }
        }
    }

    /// Reads the next token of `[[ ]]` into `st.cur`. `skip_newlines`:
    /// where an operand or an operator must follow, a newline (or the
    /// end of the input) is a token of its own, which is an error.
    fn cond_read(&mut self, st: &mut CondState, skip_newlines: bool) -> R<()> {
        st.prev = (std::mem::take(&mut st.text), st.line);
        loop {
            self.skip_blanks();
            if self.peek() == Some(b'\n') && skip_newlines {
                self.newline()?;
                continue;
            }
            break;
        }
        st.line = self.line();
        if self.peek() == Some(b'\n') || (self.at_eof() && !skip_newlines) {
            st.cur = CondTok::Newline;
            st.text = b"newline".to_vec();
            return Ok(());
        }
        if self.at_eof() {
            st.cur = CondTok::Eof;
            st.text = b"EOF".to_vec();
            return Ok(());
        }
        let start = self.pos;
        // After an operator, `!` and `(` may start an operand.
        let after_op = matches!(st.toks.last(), Some(CondToken::Word(w))
            if is_cond_unary(w) || is_cond_binary(w));
        let after_regex_op = matches!(st.toks.last(), Some(CondToken::Word(w)) if op_is(w, b"=~"));
        st.cur = if self.eat_reserved(b"]]") {
            CondTok::End
        } else if self.eat(b"&&") {
            CondTok::Tok(CondToken::And)
        } else if self.eat(b"||") {
            CondTok::Tok(CondToken::Or)
        } else if !after_regex_op && self.eat(b"(") {
            CondTok::Tok(CondToken::Open)
        } else if self.eat(b")") {
            CondTok::Tok(CondToken::Close)
        } else if !(self.starts_with(b"!(") && cond_after_match_op(&st.toks))
            && !after_op
            && self.eat_reserved(b"!")
        {
            CondTok::Tok(CondToken::Not)
        } else if self.peek() == Some(b'<') || self.peek() == Some(b'>') {
            self.pos += 1;
            CondTok::Angle
        } else {
            self.regex = after_regex_op;
            let w = self.parse_word(Mode::Cond);
            self.regex = false;
            let w = w?;
            if w.is_empty() {
                // An operator that has no place here (`&`, `;`, `|`...).
                self.pos += self.peek_token().len().max(1);
                CondTok::Other
            } else {
                CondTok::Tok(CondToken::Word(w))
            }
        };
        st.text = self.src[start..self.pos].to_vec();
        Ok(())
    }

    /// Keeps the current token and reads the next one.
    fn cond_take(&mut self, st: &mut CondState, skip_newlines: bool) -> R<()> {
        if let CondTok::Tok(t) = std::mem::replace(&mut st.cur, CondTok::Eof) {
            st.toks.push(t);
        }
        self.cond_read(st, skip_newlines)
    }

    /// A syntax error at the current token, after `note`.
    fn cond_fail<T>(&mut self, mut st: CondState, note: String) -> R<T> {
        // A newline is named by the token before it.
        let (text, line) = match st.cur {
            CondTok::Newline => st.prev.clone(),
            _ => (st.text.clone(), st.line),
        };
        if !note.is_empty() {
            st.notes.push((st.line, note));
        }
        // `&&` and `||` are named by their first character there.
        let near = match text.as_slice() {
            b"&&" | b"||" => &text[..1],
            t => t,
        };
        let mut msg = String::new();
        msg.push_str(&format!(
            "syntax error near `{}'",
            String::from_utf8_lossy(near)
        ));
        Err(ParseError {
            msg,
            incomplete: false,
            line,
            notes: st.notes,
        })
    }

    /// The input ended inside `[[ ]]`, after the notes in `st`.
    fn cond_eof<T>(&mut self, st: CondState) -> R<T> {
        match self.eof_err::<T>("`]]'") {
            Err(mut e) => {
                e.notes = st.notes;
                Err(e)
            }
            ok => ok,
        }
    }

    /// The right operand of a binary operator.
    fn cond_operand(&mut self, st: &mut CondState) -> R<()> {
        if !matches!(st.cur, CondTok::Tok(CondToken::Word(_))) {
            let t = String::from_utf8_lossy(&st.text).into_owned();
            return self.cond_fail(
                std::mem::take(st),
                format!("unexpected argument `{t}' to conditional binary operator"),
            );
        }
        self.cond_take(st, true)
    }

    fn cond_or(&mut self, st: &mut CondState) -> R<()> {
        self.cond_and(st)?;
        while st.cur == CondTok::Tok(CondToken::Or) {
            self.cond_take(st, true)?;
            self.cond_and(st)?;
        }
        Ok(())
    }

    fn cond_and(&mut self, st: &mut CondState) -> R<()> {
        self.cond_term(st)?;
        while st.cur == CondTok::Tok(CondToken::And) {
            self.cond_take(st, true)?;
            self.cond_term(st)?;
        }
        Ok(())
    }

    fn cond_term(&mut self, st: &mut CondState) -> R<()> {
        let text = String::from_utf8_lossy(&st.text).into_owned();
        match &st.cur {
            CondTok::Eof => {
                let line = self.line() + usize::from(!self.src.ends_with(b"\n"));
                st.notes
                    .push((line, "unexpected token `EOF' in conditional command".into()));
                self.cond_eof(std::mem::take(st))
            }
            CondTok::End => self.cond_fail(std::mem::take(st), String::new()),
            CondTok::Tok(CondToken::Not) => {
                self.cond_take(st, true)?;
                self.cond_term(st)
            }
            CondTok::Tok(CondToken::Open) => {
                let open_line = st.line;
                self.cond_take(st, true)?;
                if let Err(mut e) = self.cond_or(st) {
                    // After what went wrong inside the group.
                    e.notes.push((open_line, "expected `)'".into()));
                    return Err(e);
                }
                match &st.cur {
                    CondTok::Tok(CondToken::Close) => self.cond_take(st, true),
                    CondTok::Eof => {
                        st.notes
                            .push((self.line(), "unexpected token `EOF', expected `)'".into()));
                        self.cond_eof(std::mem::take(st))
                    }
                    _ => {
                        let t = String::from_utf8_lossy(&st.text).into_owned();
                        self.cond_fail(
                            std::mem::take(st),
                            format!("unexpected token `{t}', expected `)'"),
                        )
                    }
                }
            }
            CondTok::Tok(CondToken::Word(w)) if is_cond_unary(w) => {
                self.cond_take(st, false)?;
                if !matches!(st.cur, CondTok::Tok(CondToken::Word(_))) {
                    let t = String::from_utf8_lossy(&st.text).into_owned();
                    return self.cond_fail(
                        std::mem::take(st),
                        format!("unexpected argument `{t}' to conditional unary operator"),
                    );
                }
                self.cond_take(st, true)
            }
            CondTok::Tok(CondToken::Word(_)) => {
                self.cond_take(st, false)?;
                match &st.cur {
                    CondTok::End
                    | CondTok::Tok(CondToken::And | CondToken::Or | CondToken::Close) => Ok(()),
                    CondTok::Tok(CondToken::Word(op)) if is_cond_binary(op) => {
                        self.cond_take(st, false)?;
                        self.cond_operand(st)
                    }
                    CondTok::Angle => {
                        let op = st.text.clone();
                        st.toks.push(CondToken::Word(vec![WordPart::Lit(op)]));
                        self.cond_read(st, false)?;
                        self.cond_operand(st)
                    }
                    _ => {
                        let t = String::from_utf8_lossy(&st.text).into_owned();
                        self.cond_fail(
                            std::mem::take(st),
                            format!("unexpected token `{t}', conditional binary operator expected"),
                        )
                    }
                }
            }
            _ => self.cond_fail(
                std::mem::take(st),
                format!("unexpected token `{text}' in conditional command"),
            ),
        }
    }

    fn parse_simple(&mut self) -> R<Command> {
        let mut first_word = 0..0;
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
                    {
                        let name = self.src[first_word].to_vec();
                        self.pos += 1;
                        self.skip_blanks();
                        if !self.eat(b")") {
                            return self.unexpected_in_funcdef();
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
                if cmd.assigns.is_empty() && cmd.redirects.is_empty() {
                    cmd.line = self.line();
                }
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
            // `eval a=(1 2)`, `let x=(1+2)*3`: the parenthesized part is
            // text of the word, its words joined by single spaces.
            if let Some([WordPart::Lit(first)]) = cmd.words.first().map(Vec::as_slice)
                && matches!(first.as_slice(), b"eval" | b"let")
                && let Some(w) = self.try_paren_assignment_word()?
            {
                cmd.words.push(w);
                continue;
            }
            if cmd.words.is_empty() || self.after_blank_alias() {
                self.check_alias()?;
            }
            let start = self.pos;
            let w = self.parse_word(Mode::Normal)?;
            if w.is_empty() {
                break;
            }
            if cmd.words.is_empty() {
                first_word = start..self.pos;
                if cmd.assigns.is_empty() && cmd.redirects.is_empty() {
                    cmd.line = self.line();
                }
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
                None => {
                    // As bash, the subscript goes on to its `]` across
                    // blanks, operators and lines; none is an error.
                    let save = self.pos;
                    self.pos += i + 1;
                    let r = self.parse_word(Mode::Index);
                    let closed = r.is_ok() && self.eat(b"]");
                    let after = self.pos - save;
                    self.pos = save;
                    r?;
                    let rest = &self.src[self.pos..];
                    if !closed
                        || !(rest[after..].starts_with(b"=") || rest[after..].starts_with(b"+="))
                    {
                        return Ok(None);
                    }
                    i = after;
                }
            }
        }
        let rest = &self.src[self.pos..];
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
        // An array element followed by a list is rejected when the
        // assignment executes. The next input line still runs.
        if self.peek() == Some(b'(') {
            self.pos += 1;
            let items = self.parse_array_items()?;
            if self
                .peek()
                .is_some_and(|c| !is_meta(c) && !c.is_ascii_whitespace())
            {
                // A suffix attached to the closing parenthesis makes
                // this a scalar word, e.g. an integer's `n=(2+4)/3`.
                let mut value = vec![WordPart::Lit(vec![b'('])];
                for (i, item) in items.into_iter().enumerate() {
                    if i != 0 {
                        value.push(WordPart::Lit(vec![b' ']));
                    }
                    if let Some(key) = item.key {
                        value.push(WordPart::Lit(vec![b'[']));
                        value.extend(key);
                        value.push(WordPart::Lit(if item.append {
                            b"]+=".to_vec()
                        } else {
                            b"]=".to_vec()
                        }));
                    }
                    value.extend(item.value);
                }
                value.push(WordPart::Lit(vec![b')']));
                value.extend(self.parse_word(Mode::Normal)?);
                return Ok(Some(Assign {
                    name,
                    index,
                    append,
                    value: AssignValue::Scalar(value),
                }));
            }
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

    /// `name=(...)rest` (or `name+=(`) as one word, for `eval` and `let`.
    fn try_paren_assignment_word(&mut self) -> R<Option<Word>> {
        let rest = &self.src[self.pos..];
        let n = match rest.first() {
            Some(c) if c.is_ascii_alphabetic() || *c == b'_' => rest
                .iter()
                .position(|c| !(c.is_ascii_alphanumeric() || *c == b'_'))
                .unwrap_or(rest.len()),
            _ => return Ok(None),
        };
        let open = if rest[n..].starts_with(b"=(") {
            n + 2
        } else if rest[n..].starts_with(b"+=(") {
            n + 3
        } else {
            return Ok(None);
        };
        let mut word = vec![WordPart::Lit(rest[..open].to_vec())];
        self.pos += open;
        let mut first = true;
        loop {
            self.skip_linebreaks()?;
            match self.peek() {
                None => return self.eof_err("matching `)'"),
                Some(b')') => {
                    self.pos += 1;
                    word.push(WordPart::Lit(b")".to_vec()));
                    break;
                }
                _ => {}
            }
            let w = self.parse_word(Mode::Normal)?;
            if w.is_empty() {
                return self.unexpected();
            }
            if !first {
                word.push(WordPart::Lit(b" ".to_vec()));
            }
            first = false;
            word.extend(w);
        }
        if !matches!(self.peek(), Some(b) if is_meta(b) || b == b' ' || b == b'\t') {
            word.extend(self.parse_word(Mode::Normal)?);
        }
        Ok(Some(word))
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
            // As bash, a `)` in a `[...]` that starts an element is text.
            let mut head = Vec::new();
            if key.is_none() && rest.first() == Some(&b'[') {
                let end = rest.iter().position(|&b| {
                    matches!(
                        b,
                        b']' | b' '
                            | b'\t'
                            | b'\n'
                            | b';'
                            | b'&'
                            | b'|'
                            | b'<'
                            | b'>'
                            | b'\''
                            | b'"'
                            | b'\\'
                            | b'$'
                            | b'`'
                    )
                });
                let paren = rest[..end.unwrap_or(rest.len())].contains(&b')');
                match end {
                    None if paren => return self.eof_err("matching `]'"),
                    Some(i) if paren && rest[i] == b']' => {
                        head.push(WordPart::Lit(rest[..=i].to_vec()));
                        self.pos += i + 1;
                    }
                    _ => {}
                }
            }
            let mut value = self.parse_word(Mode::Normal)?;
            if !head.is_empty() {
                head.append(&mut value);
                value = head;
            }
            if value.is_empty() && key.is_none() {
                self.invalid_array_item = true;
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
        let mut rest = &self.src[self.pos..];
        // `{name}>`: a descriptor the shell chooses, kept in `name`.
        let mut var = None;
        if rest.first() == Some(&b'{')
            && let Some(close) = rest.iter().position(|&b| b == b'}')
            && crate::params::valid_ref_target(&rest[1..close])
            && matches!(rest.get(close + 1), Some(b'<' | b'>'))
            && rest.get(close + 2) != Some(&b'(')
        {
            var = Some(rest[1..close].to_vec());
            self.pos += close + 1;
            rest = &rest[close + 1..];
        }
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        // Digits that end an alias's text are a word of their own
        // (`alias foo='echo 0'; foo>&2`).
        if digits > 0 && self.spans.iter().any(|s| s.end == self.pos + digits) {
            self.pos = start;
            return Ok(None);
        }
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
            self.pos = start;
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
                // A decimal word outside the descriptor range is an
                // ordinary argument immediately before the redirect.
                None => return Ok(None),
            }
        } else {
            None
        };
        self.pos += digits + tok.len();
        self.skip_blanks();
        // After an alias ending in a blank, the target is checked too.
        if self.after_blank_alias() {
            self.check_alias()?;
        }
        let word_start = self.pos;
        let word = self.read_word(Mode::Normal, op == RedirOp::HereDoc)?;
        if word.is_empty() {
            self.pos = self.pos.max(start);
            return self.unexpected();
        }
        let target = if op == RedirOp::HereDoc {
            let quoted = word.iter().any(|p| {
                matches!(
                    p,
                    WordPart::Quoted(_) | WordPart::Escaped(_) | WordPart::DQuote(_)
                )
            });
            let mut delim = Vec::new();
            flatten_literal(&word, &mut delim);
            // As bash (HEREDOC_MAX): an error that ends the shell.
            if self.pending.len() >= 16 {
                return self.err(HEREDOC_MAX_MSG);
            }
            let body = Rc::new(RefCell::new(HereDocBody::default()));
            self.pending.push(PendingHereDoc {
                line: self.line(),
                delim,
                strip_tabs: tok == b"<<-",
                quoted,
                body: body.clone(),
            });
            let mut written = if tok == b"<<-" {
                b"-".to_vec()
            } else {
                Vec::new()
            };
            written.extend_from_slice(&self.src[word_start..self.pos]);
            RedirTarget::HereDoc(body, written)
        } else {
            RedirTarget::Word(word)
        };
        Ok(Some(Redirect {
            fd,
            var,
            op,
            target,
        }))
    }

    /// At `<(` or `>(`: a process substitution.
    fn at_procsub(&self) -> bool {
        matches!(self.peek(), Some(b'<' | b'>')) && self.peek_at(1) == Some(b'(')
    }

    /// Parses one word in `mode`. Empty when there is none here.
    fn parse_word(&mut self, mode: Mode) -> R<Word> {
        self.read_word(mode, false)
    }

    // A here-document delimiter is subject to quote removal only. Parse
    // substitutions to find their extent, preserving their exact spelling.
    fn read_word(&mut self, mode: Mode, delimiter: bool) -> R<Word> {
        let mut parts: Word = Vec::new();
        let mut lit: Vec<u8> = Vec::new();
        let mut arith_depth = 0usize;
        // Inside `@(...)` (an extended pattern) or the parentheses of a
        // regular expression, where blanks and operators are text.
        let mut group_depth = 0usize;
        let regex = std::mem::take(&mut self.regex);
        // The word of `"${x-word}"` follows double-quote rules.
        let dq_word = mode == Mode::Brace && self.dq_default;
        // Single quotes in such a word are literal, including any
        // expansions between them. Outside POSIX mode they still have
        // to match and protect a literal closing brace.
        let mut single_in_default = false;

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

        // `~`, and the word of `${x-~/dir}` (`}` ends the user name).
        let in_brace = matches!(mode, Mode::Brace | Mode::BraceSlash);
        if (matches!(mode, Mode::Normal | Mode::Cond | Mode::Index) || in_brace)
            && self.peek() == Some(b'~')
        {
            let rest = &self.src[self.pos + 1..];
            let end = rest
                .iter()
                .position(|&b| {
                    b == b'/'
                        || is_meta(b)
                        || matches!(b, b'"' | b'\'' | b'\\' | b'$' | b'`')
                        || (in_brace && b == b'}')
                        || (mode == Mode::Index && b == b']')
                })
                .unwrap_or(rest.len());
            let user = &rest[..end];
            let next = rest.get(end).copied();
            if is_tilde_user(user)
                && (matches!(next, None | Some(b'/'))
                    || (in_brace && next == Some(b'}'))
                    || (mode == Mode::Index && next == Some(b']'))
                    || (!in_brace && mode != Mode::Index && next.is_some_and(is_meta)))
            {
                parts.push(WordPart::Tilde(user.to_vec()));
                self.pos += 1 + end;
            }
        }

        let start_line = self.line();
        loop {
            let Some(b) = self.peek() else {
                let what = match mode {
                    Mode::DQuote => "matching `\"'",
                    Mode::Brace if single_in_default => "matching `''",
                    Mode::Brace | Mode::BraceSlash => "matching `}'",
                    Mode::Index => "matching `]'",
                    Mode::Arith => "matching `)'",
                    _ => break,
                };
                return self.eof_err(what).map_err(|mut e: ParseError| {
                    e.line = start_line;
                    e
                });
            };
            if self.encoding.big5_pair(&self.src[self.pos..]) {
                lit.extend_from_slice(&self.src[self.pos..self.pos + 2]);
                self.pos += 2;
                continue;
            }
            if matches!(mode, Mode::Normal | Mode::Cond) {
                let opens = b == b'('
                    && (group_depth > 0
                        || regex
                        || ((self.extglob || mode == Mode::Cond)
                            && matches!(lit.last(), Some(b'?' | b'*' | b'+' | b'@' | b'!'))));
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
            }
            if !regex && (mode == Mode::Normal || (in_brace && !dq_word)) && self.at_procsub() {
                flush(&mut parts, &mut lit, text_quoted);
                let start = self.pos;
                let write = b == b'>';
                self.pos += 2;
                let prog = self.subst_list()?;
                if delimiter {
                    lit.extend_from_slice(&self.src[start..self.pos]);
                } else {
                    parts.push(WordPart::ProcSub(write, prog));
                }
                continue;
            }
            match mode {
                Mode::Normal | Mode::Cond if is_meta(b) => break,
                Mode::DQuote if b == b'"' => break,
                Mode::Brace if b == b'}' && !single_in_default => break,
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
                        (_, Some(c))
                            if dq_word && !matches!(c, b'$' | b'`' | b'"' | b'\\' | b'}') =>
                        {
                            lit.push(b'\\');
                            self.pos += 1;
                            if c != b'\'' || !single_in_default {
                                lit.push(c);
                                self.pos += 1;
                            }
                        }
                        (Mode::DQuote | Mode::HereDoc | Mode::Arith | Mode::ArithPart, Some(c))
                            if (!matches!(c, b'$' | b'`' | b'"' | b'\\' | b'\n')
                                || (mode == Mode::HereDoc && c == b'"'))
                                && !(mode == Mode::DQuote && self.dq_unescape) =>
                        {
                            self.pos += 1;
                            lit.push(b'\\');
                        }
                        (_, Some(c)) => {
                            flush(&mut parts, &mut lit, text_quoted);
                            parts.push(WordPart::Escaped(vec![c]));
                            self.pos += 2;
                        }
                    }
                }
                b'\'' if dq_word => {
                    if !self.posix {
                        if !single_in_default && !self.src[self.pos + 1..].contains(&b'\'') {
                            return self.eof_err("matching `''");
                        }
                        single_in_default = !single_in_default;
                    }
                    lit.push(b);
                    self.pos += 1;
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
                        let line = self.line();
                        return self.eof_err("matching `''").map_err(|mut e: ParseError| {
                            e.line = line;
                            e
                        });
                    };
                    parts.push(WordPart::Quoted(rest[..end].to_vec()));
                    self.pos += end + 1;
                }
                // A double quote between literal apostrophes in the word
                // of "${v-default}" is removed without ending the outer
                // quotes or opening a nested quoted string.
                b'"' if single_in_default => self.pos += 1,
                b'"' if matches!(
                    mode,
                    Mode::Normal
                        | Mode::Brace
                        | Mode::BraceSlash
                        | Mode::Cond
                        | Mode::Arith
                        | Mode::ArithPart
                        | Mode::Index
                ) =>
                {
                    flush(&mut parts, &mut lit, text_quoted);
                    self.pos += 1;
                    let line = self.line();
                    let unescape = std::mem::replace(&mut self.dq_unescape, dq_word);
                    let inner = self.read_word(Mode::DQuote, delimiter);
                    self.dq_unescape = unescape;
                    let inner = inner.map_err(|mut e| {
                        if e.incomplete && e.msg.ends_with("matching `\"'") {
                            e.line = line;
                        }
                        e
                    })?;
                    if !self.eat(b"\"") {
                        return self.eof_err("matching `\"'");
                    }
                    parts.push(WordPart::DQuote(inner));
                }
                b'$' => {
                    flush(&mut parts, &mut lit, text_quoted);
                    if single_in_default
                        && self.starts_with(b"$(")
                        && let Some(bad) = self.unclosed_operand_substitution()
                    {
                        // An unused default or alternate word is never
                        // expanded, so its error must wait until execution.
                        parts.push(bad);
                        single_in_default = false;
                        continue;
                    }
                    let start = self.pos;
                    self.pos += 1;
                    match self.parse_dollar(mode)? {
                        Some(p)
                            if delimiter
                                && !matches!(p, WordPart::Quoted(_) | WordPart::DQuote(_)) =>
                        {
                            lit.extend_from_slice(&self.src[start..self.pos]);
                        }
                        Some(p) => parts.push(p),
                        None => lit.push(b'$'),
                    }
                }
                b'`' => {
                    flush(&mut parts, &mut lit, text_quoted);
                    let start = self.pos;
                    self.pos += 1;
                    let part = self.parse_backquote(mode == Mode::DQuote)?;
                    if delimiter {
                        lit.extend_from_slice(&self.src[start..self.pos]);
                    } else {
                        parts.push(part);
                    }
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

    /// `` `...` ``, from after the opening backquote. In double quotes
    /// (`in_dq`), `\"` stands for `"` too.
    fn parse_backquote(&mut self, in_dq: bool) -> R<WordPart> {
        let line = self.line();
        let start = self.pos;
        let mut inner = Vec::new();
        loop {
            match self.peek() {
                None => return self.eof_err("matching ``'"),
                Some(b'`') => {
                    self.pos += 1;
                    break;
                }
                Some(b'\\')
                    if matches!(self.peek_at(1), Some(b'$' | b'`' | b'\\'))
                        || (in_dq && self.peek_at(1) == Some(b'"')) =>
                {
                    inner.push(self.src[self.pos + 1]);
                    self.pos += 2;
                }
                // A line continuation goes, even inside quotes there.
                Some(b'\\') if self.peek_at(1) == Some(b'\n') => self.pos += 2,
                Some(c) => {
                    inner.push(c);
                    self.pos += 1;
                }
            }
        }
        // Aliases are expanded inside, as bash does.
        let prog = match self.aliases {
            Some(map) => {
                let mut r = Reader::new(&inner).starting_at_line(line);
                r.set_posix(self.posix);
                r.encoding = self.encoding;
                let mut out = Vec::new();
                loop {
                    match r.next_command_with_extglob(Some(map), self.extglob) {
                        Ok(Some(mut c)) => out.append(&mut c),
                        Ok(None) => break Ok(out),
                        Err(e) => break Err(e),
                    }
                }
            }
            // Lines are counted as in the text around it (`$LINENO`).
            None => {
                let mut p = self.nested(&inner).starting_at_line(line);
                let mut out = Vec::new();
                loop {
                    match p.next_command() {
                        Ok(Some(mut c)) => out.append(&mut c),
                        Ok(None) => break Ok(out),
                        Err(e) => break Err(e),
                    }
                }
            }
        }
        .map_err(|mut e| {
            e.incomplete = false;
            e
        })?;
        let raw = self.src[start..self.pos - 1].to_vec();
        Ok(WordPart::Backquote(prog, raw))
    }

    /// A single-quoted span protects its `$(` while finding the end of
    /// `"${v-word}"`. The quotes become literal in the selected operand.
    /// Diagnose an unclosed substitution within that operand, without
    /// letting its parser read into subsequent input lines.
    fn unclosed_operand_substitution(&mut self) -> Option<WordPart> {
        let rest = &self.src[self.pos..];
        let quote = rest.iter().position(|&b| b == b'\'')?;
        let end = quote + rest[quote..].iter().position(|&b| b == b'}')?;
        if rest[..end].contains(&b')') {
            return None;
        }
        let operand = &rest[..end];
        let mut parser = self.nested(operand).starting_at_line(self.line() + 1);
        parser.pos = 1;
        let error = parser.parse_dollar(Mode::Brace).err()?;
        self.pos += end;
        Some(WordPart::Unparsed(operand.to_vec(), error.msg, error.line))
    }

    /// `$(...)` from its `(`.
    fn parse_dollar_paren(&mut self) -> R<Option<WordPart>> {
        self.pos += 1;
        let prog = self.subst_list()?;
        Ok(Some(WordPart::CmdSub(prog)))
    }

    /// The commands of `$(...)`, `<(...)` or `>(...)`, and the closing
    /// `)`.
    fn subst_list(&mut self) -> R<Program> {
        let unescape = std::mem::take(&mut self.dq_unescape);
        let heredoc = std::mem::take(&mut self.heredoc);
        let in_substitution = std::mem::replace(&mut self.in_substitution, true);
        // Newlines inside a substitution cannot start an outer body.
        let mut pending = std::mem::take(&mut self.pending);
        let r = self.subst_list_inner();
        if r.is_ok() {
            let line = self.line();
            for doc in &mut pending {
                doc.line = line;
            }
            let n = self.pending.len();
            if n != 0 {
                let plural = if n == 1 { "" } else { "s" };
                self.warnings.push((
                    line,
                    format!(
                        "warning: command substitution: {n} unterminated here-document{plural}"
                    ),
                ));
                pending.append(&mut self.pending);
            }
        }
        self.pending = pending;
        self.in_substitution = in_substitution;
        (self.dq_unescape, self.heredoc) = (unescape, heredoc);
        r.map_err(|mut e| {
            if e.incomplete && e.msg == "syntax error: unexpected end of file" {
                e.msg = "unexpected EOF while looking for matching `)'".into();
            }
            self.substitution_diagnostic(e, ')')
        })
    }

    fn subst_list_inner(&mut self) -> R<Program> {
        // Nothing but blanks, newlines and comments: no command at all.
        // (Scanned by hand: reading a newline would also read the bodies
        // of pending here-documents.)
        let start = self.pos;
        loop {
            self.skip_blanks();
            if self.peek() != Some(b'\n') {
                break;
            }
            self.pos += 1;
        }
        if self.eat(b")") {
            return Ok(Vec::new());
        }
        self.pos = start;
        let prog = self.parse_compound_list(&[])?;
        self.skip_linebreaks()?;
        if !self.eat(b")") {
            return self.unexpected();
        }
        Ok(prog)
    }

    /// A brace substitution has an independent command list, even in
    /// double quotes and in the middle of a pending here-document.
    fn brace_substitution(&mut self) -> R<WordPart> {
        let reply = self.eat(b"|");
        let unescape = std::mem::take(&mut self.dq_unescape);
        let heredoc = std::mem::take(&mut self.heredoc);
        let pending = std::mem::take(&mut self.pending);
        let list = self.parse_list_until(&[b"}"], true).and_then(|body| {
            if self.eat(b"}") {
                Ok(WordPart::FunctionSub { body, reply })
            } else {
                self.unexpected()
            }
        });
        (self.dq_unescape, self.heredoc, self.pending) = (unescape, heredoc, pending);
        list.map_err(|e| self.substitution_diagnostic(e, '}'))
    }

    /// Give a syntax error inside a substitution its delimiter context
    /// and preserve the innermost diagnostic for nested substitutions.
    fn substitution_diagnostic(&mut self, mut e: ParseError, closer: char) -> ParseError {
        if !self.substitution_error
            && !e.incomplete
            && e.msg.starts_with("syntax error near unexpected token")
        {
            self.substitution_error = true;
            if !e.msg.ends_with(&format!("`{closer}'")) {
                e.msg
                    .push_str(&format!(" while looking for matching `{closer}'"));
            }
        }
        e
    }

    /// After a `$`: the expansion, or `None` for a literal `$`.
    fn parse_dollar(&mut self, mode: Mode) -> R<Option<WordPart>> {
        let Some(b) = self.peek() else {
            return Ok(None);
        };
        match b {
            b'(' if self.peek_at(1) == Some(b'(') => {
                let (start, pending) = (self.pos, self.pending.len());
                self.pos += 2;
                match self.parse_word(Mode::Arith) {
                    Ok(expr) => Ok(Some(WordPart::Arith(expr))),
                    // `$((cmd) )` is not arithmetic: bash reads it as a
                    // command substitution of a subshell.
                    Err(e) if !e.incomplete => {
                        self.pos = start;
                        self.pending.truncate(pending);
                        self.parse_dollar_paren().map_err(|_| e)
                    }
                    Err(e) => Err(e),
                }
            }
            b'(' => self.parse_dollar_paren(),
            b'{' => {
                let start = self.pos - 1;
                self.pos += 1;
                if matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'|')) {
                    return self.brace_substitution().map(Some);
                }
                // Inside double quotes (directly, or in the word of a
                // `${...}` that is).
                let saved = (self.in_dq_param, self.dq_default, self.dq_unescape);
                self.in_dq_param = matches!(mode, Mode::DQuote | Mode::HereDoc)
                    || (saved.0 && matches!(mode, Mode::Brace | Mode::BraceSlash));
                self.dq_default = false;
                self.dq_unescape = false;
                let r = match self.parse_braced_param() {
                    Err(e) if e.msg == "bad substitution" => self.bad_substitution(start, e),
                    r => r.map(Some),
                };
                (self.in_dq_param, self.dq_default, self.dq_unescape) = saved;
                r
            }
            b'[' => {
                // `$[expr]`: the old form of `$((expr))`.
                self.pos += 1;
                let rest = &self.src[self.pos..];
                let mut depth = 0usize;
                let mut end = None;
                for (i, &c) in rest.iter().enumerate() {
                    match c {
                        b'[' => depth += 1,
                        b']' if depth == 0 => {
                            end = Some(i);
                            break;
                        }
                        b']' => depth -= 1,
                        _ => {}
                    }
                }
                let Some(end) = end else {
                    return self.eof_err("matching `]'");
                };
                let mut inner = rest[..end].to_vec();
                inner.extend_from_slice(b"))");
                self.pos += end + 1;
                let mut p = self.nested(&inner);
                let expr = p.parse_word(Mode::Arith)?;
                Ok(Some(WordPart::OldArith(expr)))
            }
            b'\''
                if !matches!(mode, Mode::DQuote | Mode::HereDoc)
                    && !((self.heredoc || self.posix) && self.dq_default) =>
            {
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
                let mut p = Param::new(name, ParamOp::Plain);
                p.bare = matches!(self.peek(), Some(b'{' | b'}' | b','));
                Ok(Some(WordPart::Param(Box::new(p))))
            }
            _ => Ok(None),
        }
    }

    /// A `${...}` starting at `start` that is not a valid expansion: up
    /// to its closing `}`, kept as text to report when expanded, as bash
    /// does. `e` when there is no closing `}`.
    fn bad_substitution(&mut self, start: usize, e: ParseError) -> R<Option<WordPart>> {
        self.pos = start + 2;
        match self.parse_word(Mode::Brace) {
            Err(e) if e.incomplete => return Err(e),
            Err(_) => return Err(e),
            Ok(_) if self.at_eof() => return self.eof_err("matching `}'"),
            Ok(_) => {}
        }
        if !self.eat(b"}") {
            return Err(e);
        }
        let text = ansi_c_as_single(&self.src[start..self.pos]);
        Ok(Some(WordPart::Param(Box::new(Param::new(
            Vec::new(),
            ParamOp::Bad(text),
        )))))
    }

    fn parse_braced_param(&mut self) -> R<WordPart> {
        let mut length = false;
        let mut indirect = false;
        match (self.peek(), self.peek_at(1)) {
            // `${#}`, `${!}`: the parameters `#` and `!`.
            (Some(b'#' | b'!'), Some(b'}')) => {}
            (Some(b'#'), Some(b':' | b'-' | b'=' | b'+' | b'?' | b'%' | b'/'))
                if self.peek_at(2) != Some(b'}') => {}
            // A parameter operator on `$!` takes precedence. Bash also
            // recognizes indirection through `$?` and `$#` outside POSIX mode.
            (Some(b'!'), Some(b':' | b'-' | b'=' | b'+' | b'%' | b'/')) => {}
            (Some(b'!'), Some(b'?' | b'#')) if self.posix => {}
            (Some(b'!'), Some(b'$' | b'!')) => return self.err("bad substitution"),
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
        // In double quotes, `${$'x1'}` is `${x1}`, as bash reads it.
        if self.in_dq_param && self.starts_with(b"$'") {
            let start = self.pos;
            self.pos += 2;
            if let WordPart::Quoted(name) = self.parse_ansi_c()?
                && is_name(&name)
            {
                let mut src = name;
                src.extend_from_slice(&self.src[self.pos..]);
                let mut sub = self.nested(&src).starting_at_line(self.line());
                (sub.in_dq_param, sub.heredoc) = (true, self.heredoc);
                let consumed = src.len() - (self.src.len() - self.pos);
                let r = sub.parse_braced_param();
                // Map the position back to this input.
                if sub.pos >= consumed {
                    self.pos += sub.pos - consumed;
                    return r;
                }
            }
            self.pos = start;
            return self.err("bad substitution");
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
        param.braced = true;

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
                // The word of `?` is read as if unquoted.
                self.dq_default = self.in_dq_param && c != b'?';
                let word = self.parse_word(Mode::Brace);
                self.dq_default = false;
                let word = word?;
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
                // `${a///}`: after `//`, a `/` starts the pattern (bash).
                let slash = mode == ReplaceMode::All && self.eat(b"/");
                let mut pat = self.parse_word(Mode::BraceSlash)?;
                if slash {
                    pat.insert(0, WordPart::Lit(b"/".to_vec()));
                }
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
                    let mut p = self.nested(self.src);
                    p.pos = self.pos;
                    p.parse_dollar(Mode::HereDoc)?;
                    self.pos = p.pos;
                    continue;
                }
                b'`' => {
                    // `${x:`echo }`}`: skip the substitution whole.
                    self.pos += 1;
                    let mut p = self.nested(self.src);
                    p.pos = self.pos;
                    p.parse_backquote(false)?;
                    self.pos = p.pos;
                    continue;
                }
                b'\\' => self.pos += 1,
                _ => {}
            }
            self.pos += 1;
        }
        let text = &self.src[start..self.pos];
        let mut p = self.nested(text);
        p.parse_word(Mode::ArithPart)
    }

    fn parse_ansi_c(&mut self) -> R<WordPart> {
        // The text up to the closing quote, then its escapes decoded.
        let mut raw = Vec::new();
        loop {
            let Some(b) = self.peek() else {
                return self.eof_err("matching `''");
            };
            if self.encoding.big5_pair(&self.src[self.pos..]) {
                raw.extend_from_slice(&self.src[self.pos..self.pos + 2]);
                self.pos += 2;
                continue;
            }
            self.pos += 1;
            match b {
                b'\'' => break,
                b'\\' => {
                    raw.push(b);
                    if let Some(c) = self.peek() {
                        self.pos += 1;
                        raw.push(c);
                    }
                }
                _ => raw.push(b),
            }
        }
        Ok(WordPart::Quoted(crate::params::decode_escapes(
            &raw,
            true,
            self.encoding,
        )))
    }
}

/// Whether `w` is the plain word `op`.
fn op_is(w: &Word, op: &[u8]) -> bool {
    matches!(w.as_slice(), [WordPart::Lit(s)] if s == op)
}

/// A token of `[[ ]]` as it is read.
#[derive(Debug, Default, PartialEq)]
enum CondTok {
    /// A token of the expression.
    Tok(CondToken),
    /// The closing `]]`.
    End,
    /// A newline where an operand or an operator must follow.
    Newline,
    /// The end of the input.
    #[default]
    Eof,
    /// `<` or `>`: an operator, never an operand.
    Angle,
    /// An operator that has no place in `[[ ]]` (`&`, `;`...).
    Other,
}

/// Where the reading of a `[[ ]]` expression is.
#[derive(Default)]
struct CondState {
    /// The tokens kept so far.
    toks: Vec<CondToken>,
    /// The token being looked at, its source text and its line.
    cur: CondTok,
    text: Vec<u8>,
    line: usize,
    /// The text and line of the token before it.
    prev: (Vec<u8>, usize),
    /// Messages to print before the syntax error, with their lines.
    notes: Vec<(usize, String)>,
}

/// Unquoted literal unary operators of `[[ ]]`.
fn is_cond_unary(w: &Word) -> bool {
    matches!(w.as_slice(), [WordPart::Lit(s)]
        if matches!(s.as_slice(), [b'-', c] if b"abcdefghknoprstuvwxzGLNORS".contains(c)))
}

/// Unquoted literal binary operators of `[[ ]]`.
fn is_cond_binary(w: &Word) -> bool {
    matches!(w.as_slice(), [WordPart::Lit(s)] if matches!(
        s.as_slice(),
        b"=" | b"==" | b"!=" | b"=~" | b"<" | b">" | b"-eq" | b"-ne" | b"-lt" | b"-le"
            | b"-gt" | b"-ge" | b"-nt" | b"-ot" | b"-ef"
    ))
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
            // A substitution can contain an unquoted `]` of its own.
            // Use the word parser for those keys, including the keys
            // in compound assignments.
            b'`' | b'$' if s[i] == b'`' || matches!(s.get(i + 1), Some(b'(' | b'{')) => {
                let mut p = Parser::new(&s[open + 1..]);
                p.parse_word(Mode::Index).ok()?;
                return Some(open + 1 + p.pos);
            }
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

/// `text` with each `$'...'` (outside other quotes) written as the
/// single-quoted string it stands for, as bash shows a bad `${...}`.
fn ansi_c_as_single(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut dq = false;
    while i < text.len() {
        match text[i] {
            b'\\' => {
                out.extend_from_slice(&text[i..(i + 2).min(text.len())]);
                i += 2;
                continue;
            }
            b'"' => dq = !dq,
            b'\'' if !dq => {
                let end = text[i + 1..]
                    .iter()
                    .position(|&b| b == b'\'')
                    .map_or(text.len(), |e| i + 1 + e + 1);
                out.extend_from_slice(&text[i..end]);
                i = end;
                continue;
            }
            b'$' if !dq && text.get(i + 1) == Some(&b'\'') => {
                let mut p = Parser::new(&text[i + 2..]);
                if let Ok(WordPart::Quoted(s)) = p.parse_ansi_c() {
                    out.push(b'\'');
                    for &b in &s {
                        if b == b'\'' {
                            out.extend_from_slice(b"'\\''");
                        } else {
                            out.push(b);
                        }
                    }
                    out.push(b'\'');
                    i += 2 + p.pos;
                    continue;
                }
            }
            _ => {}
        }
        out.push(text[i]);
        i += 1;
    }
    out
}

/// Parses `sub`, the text between the brackets of `name[sub]` that
/// came from a string at run time (`test -v 'a[$i]'`), into a word to
/// expand. `None` if it does not parse as one subscript.
pub(crate) fn parse_subscript(sub: &[u8]) -> Option<Word> {
    let mut text = sub.to_vec();
    text.push(b']');
    let mut p = Parser::new(&text);
    let w = p.parse_word(Mode::Index).ok()?;
    (p.pos == sub.len()).then_some(w)
}

/// The parenthesized string given to a declaration builtin. Consume one
/// complete list only, including its closing parenthesis.
pub(crate) fn parse_array_literal(text: &[u8]) -> Option<Vec<ArrayItem>> {
    let mut parser = Parser::new(text);
    parser.eat(b"(").then_some(())?;
    let items = parser.parse_array_items().ok()?;
    (parser.pos == text.len()).then_some(items)
}

/// Parses an indexed array subscript with the expansion rules of
/// arithmetic expressions. Require the closing delimiter we supply.
pub(crate) fn parse_arith_subscript(sub: &[u8]) -> Option<Word> {
    let mut text = sub.to_vec();
    text.extend_from_slice(b"))");
    let mut p = Parser::new(&text);
    let w = p.parse_word(Mode::Arith).ok()?;
    (p.pos == text.len()).then_some(w)
}

/// What may follow `~` in a tilde prefix: a user name, nothing, `+`,
/// `-`, or a directory stack index (`~2`, `~+1`, `~-0`).
pub(crate) fn is_tilde_user(user: &[u8]) -> bool {
    let digits = match user.first() {
        Some(b'+' | b'-') => &user[1..],
        _ => user,
    };
    is_name(user) || digits.iter().all(u8::is_ascii_digit)
}

/// Tilde expansion at the start of an assignment value and after `:`
/// (`PATH=~/bin:~x/bin`): splits the unquoted text into `Tilde` parts.
pub(crate) fn colon_tildes(word: Word) -> Word {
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
            if text[i] == b'~' && ((pi == 0 && i == 0) || (i > 0 && text[i - 1] == b':')) {
                let start = i + 1;
                let end = text[start..]
                    .iter()
                    .position(|&b| b == b'/' || b == b':')
                    .map_or(text.len(), |e| start + e);
                let user = &text[start..end];
                if (end < text.len() || last) && is_tilde_user(user) {
                    if !lit.is_empty() {
                        out.push(WordPart::Lit(std::mem::take(&mut lit)));
                    }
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

/// Reads complete commands from a buffer it owns, expanding aliases: an
/// alias found in command position is replaced in the buffer by its text,
/// and the command is parsed again.
///
/// The alias table is given to each [`next_command`](Reader::next_command)
/// call, so that aliases defined by one command apply from the next one.
pub struct Reader {
    buf: Vec<u8>,
    final_input: bool,
    pub(crate) waiting_for_heredoc: bool,
    warnings: Vec<(usize, String)>,
    /// Saved only when aliases change the input named in diagnostics.
    original: Option<Vec<u8>>,
    posix: bool,
    pub(crate) encoding: crate::encoding::Encoding,
    pos: usize,
    /// How much longer the buffer is than the input before `pos`.
    delta: isize,
    spans: Vec<AliasSpan>,
    last: usize,
    splices: usize,
    substitution_error: bool,
    /// Position and line after a malformed compound assignment.
    array_recovery: Option<(usize, usize)>,
    first_line: usize,
    /// A position and its line number, so that lines are not counted
    /// from the start for every command.
    line_at: (usize, usize),
}

impl Reader {
    /// A reader of `src`.
    pub fn new(src: &[u8]) -> Self {
        Reader {
            buf: src.to_vec(),
            final_input: true,
            waiting_for_heredoc: false,
            warnings: Vec::new(),
            original: None,
            posix: false,
            encoding: crate::encoding::Encoding::Utf8,
            pos: 0,
            delta: 0,
            spans: Vec::new(),
            last: 0,
            splices: 0,
            substitution_error: false,
            array_recovery: None,
            first_line: 1,
            line_at: (0, 1),
        }
    }

    /// Counts lines from `line` instead of 1 (see
    /// [`Parser::starting_at_line`]).
    pub fn starting_at_line(mut self, line: usize) -> Self {
        self.first_line = line.max(1);
        self.line_at = (0, self.first_line);
        self
    }

    /// How far the reader has read, in bytes of the input it was given.
    pub fn offset(&self) -> usize {
        (self.pos as isize - self.delta).max(0) as usize
    }

    /// The next source line and the unparsed input starting there.
    pub(crate) fn remaining_input(&self) -> (usize, &[u8]) {
        (self.line_at.1, &self.buf[self.pos..])
    }

    /// Advance over input read separately for history expansion.
    pub(crate) fn advance_input(&mut self, bytes: usize, expanded: &[u8]) {
        let end = self.pos + bytes;
        // A discarded expansion (including :p) consumes input, but
        // does not advance the script line number.
        let lines = expanded.iter().filter(|&&b| b == b'\n').count();
        self.line_at = (end, self.line_at.1 + lines);
        self.pos = end;
    }

    /// The text of the last command read (aliases expanded).
    pub fn last_text(&self) -> &[u8] {
        &self.buf[self.last.min(self.pos)..self.pos]
    }

    /// The last physical line of the complete input just consumed.
    pub(crate) fn last_line(&self) -> usize {
        self.line_at
            .1
            .saturating_sub(usize::from(self.last_text().ends_with(b"\n")))
    }

    /// Sets the quoting rules to use for the next complete command.
    pub fn set_posix(&mut self, posix: bool) {
        self.posix = posix;
    }

    /// A reader fed a line at a time must wait for the actual EOF before
    /// accepting a here-document with a missing delimiter.
    pub fn set_input_complete(&mut self, complete: bool) {
        self.final_input = complete;
    }

    /// Non-fatal diagnostics from the last command, with their source lines.
    pub fn warnings(&self) -> &[(usize, String)] {
        &self.warnings
    }

    /// Whether the last syntax error occurred inside a substitution.
    pub fn substitution_syntax_error(&self) -> bool {
        self.substitution_error
    }

    /// After an unexpected operator in a compound assignment, discard
    /// the rest of its input line. Other syntax errors do not recover here.
    pub fn recover_compound_assignment(&mut self) -> bool {
        let Some(next) = self.array_recovery.take() else {
            return false;
        };
        self.last = self.pos;
        self.pos = next.0;
        self.line_at = next;
        self.spans.retain(|s| s.end > self.pos);
        true
    }

    /// The line `n` (1-based) of the input, for error messages.
    pub fn line_text(&self, n: usize) -> &[u8] {
        self.original
            .as_deref()
            .unwrap_or(&self.buf)
            .split(|&b| b == b'\n')
            .nth(n.saturating_sub(self.first_line))
            .unwrap_or_default()
    }

    /// Parses the next complete command. `None` at the end of the input.
    pub fn next_command(&mut self, aliases: Option<&Aliases>) -> R<Option<Program>> {
        self.next_command_with_extglob(aliases, false)
    }

    /// Parses one complete command using the current `shopt -s extglob` state.
    pub fn next_command_with_extglob(
        &mut self,
        aliases: Option<&Aliases>,
        extglob: bool,
    ) -> R<Option<Program>> {
        loop {
            let mut p = Parser::new(&self.buf).with_extglob(extglob);
            p.final_input = self.final_input;
            p.posix = self.posix;
            p.encoding = self.encoding;
            p.line_cache.set(self.line_at);
            p.pos = self.pos;
            if let Some(map) = aliases.filter(|m| !m.is_empty()) {
                p.aliases = Some(map);
                p.spans = self.spans.clone();
            }
            let r = p.next_command();
            self.substitution_error = r.is_err() && p.substitution_error;
            self.array_recovery = (r.is_err() && p.invalid_array_item).then(|| {
                let rest = &p.src[p.pos..];
                let pos = rest
                    .iter()
                    .position(|&b| b == b'\n')
                    .map_or(p.src.len(), |n| p.pos + n + 1);
                (pos, p.line() + p.newlines(p.pos, pos))
            });
            let Some(sp) = p.splice.take() else {
                self.splices = 0;
                self.warnings = std::mem::take(&mut p.warnings);
                self.waiting_for_heredoc = p.waiting_for_heredoc;
                if r.is_ok() {
                    self.last = self.pos;
                    self.pos = p.pos;
                    self.line_at = (p.pos, p.line());
                    self.spans.retain(|s| s.end > self.pos);
                }
                return r;
            };
            drop(p);
            self.splices += 1;
            if self.splices > 10_000 {
                return Err(ParseError {
                    msg: "alias expansion loops".into(),
                    incomplete: false,
                    line: 1,
                    notes: Vec::new(),
                });
            }
            let grow = sp.value.len() as isize - (sp.end - sp.start) as isize;
            let mut names: Vec<Vec<u8>> = self
                .spans
                .iter()
                .filter(|s| s.start <= sp.start && sp.start < s.end)
                .flat_map(|s| s.names.iter().cloned())
                .collect();
            names.push(sp.name.clone());
            for s in &mut self.spans {
                if s.start > sp.start {
                    s.start = (s.start as isize + grow) as usize;
                }
                if s.end > sp.start {
                    s.end = (s.end as isize + grow) as usize;
                }
            }
            let blank = sp.value.last().is_some_and(|b| matches!(b, b' ' | b'\t'));
            self.original.get_or_insert_with(|| self.buf.clone());
            self.buf.splice(sp.start..sp.end, sp.value.iter().copied());
            self.spans.push(AliasSpan {
                start: sp.start,
                end: sp.start + sp.value.len(),
                names,
                blank,
            });
            self.delta += grow;
        }
    }
}

/// Splits a word at each unquoted `sep` byte of its literal parts.
fn split_word(word: Word, sep: u8) -> Vec<Word> {
    let mut out = vec![Vec::new()];
    for part in word {
        match part {
            WordPart::Lit(text) if text.contains(&sep) => {
                let mut pieces = text.split(|&b| b == sep);
                if let Some(first) = pieces.next()
                    && !first.is_empty()
                {
                    out.last_mut().unwrap().push(WordPart::Lit(first.to_vec()));
                }
                for piece in pieces {
                    let mut w = Vec::new();
                    if !piece.is_empty() {
                        w.push(WordPart::Lit(piece.to_vec()));
                    }
                    out.push(w);
                }
            }
            other => out.last_mut().unwrap().push(other),
        }
    }
    out
}

/// The text of a word with quotes removed and no expansion: for
/// here-document delimiters.
fn flatten_literal(word: &Word, out: &mut Vec<u8>) {
    for p in word {
        match p {
            WordPart::Lit(s) | WordPart::Quoted(s) | WordPart::Escaped(s) => {
                out.extend_from_slice(s)
            }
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
            | WordPart::FunctionSub { .. }
            | WordPart::Backquote(..)
            | WordPart::Arith(_)
            | WordPart::OldArith(_)
            | WordPart::ProcSub(..)
            | WordPart::Assign(_)
            | WordPart::Unparsed(..) => {}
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
                WordPart::Escaped(b" ".to_vec()),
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
            RedirTarget::HereDoc(b, _) => assert_eq!(b.borrow().word.len(), 3),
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
    fn new_compounds() {
        let p = Parser::parse_all(
            b"for ((i=0; i<3; i++)); do :; done\nselect x in a b; do :; done\ntime -p a | b\ncoproc N { :; }\necho $[1+2]\n",
        )
        .unwrap();
        assert_eq!(p.len(), 5);
        let compound = |i: usize| match &p[i].and_or.first.commands[0] {
            Command::Compound(c, _) => (**c).clone(),
            c => panic!("not compound: {c:?}"),
        };
        assert!(matches!(compound(0), Compound::ArithFor { .. }));
        assert!(matches!(compound(1), Compound::Select { .. }));
        match compound(2) {
            Compound::Time { posix, pipeline } => {
                assert!(posix);
                assert_eq!(pipeline.unwrap().commands.len(), 2);
            }
            c => panic!("{c:?}"),
        }
        match compound(3) {
            Compound::Coproc { name, .. } => assert_eq!(name, b"N"),
            c => panic!("{c:?}"),
        }
        assert!(matches!(
            simple(&p[4..].to_vec()).words[1][0],
            WordPart::OldArith(_)
        ));
    }

    #[test]
    fn aliases_expand_in_command_position() {
        let mut map = Aliases::new();
        map.insert(b"ll".to_vec(), b"ls -l ".to_vec());
        map.insert(b"ls".to_vec(), b"ls --color".to_vec());
        map.insert(b"x".to_vec(), b"y".to_vec());
        map.insert(b"y".to_vec(), b"x".to_vec());
        let mut r = Reader::new(b"ll x\necho ll\nx\n");
        let words = |p: Program| -> Vec<Vec<u8>> {
            simple(&p)
                .words
                .iter()
                .map(|w| {
                    let mut o = Vec::new();
                    flatten_literal(w, &mut o);
                    o
                })
                .collect()
        };
        let p = r.next_command(Some(&map)).unwrap().unwrap();
        // `ls` is expanded once inside `ll`; the blank expands `x` too.
        assert_eq!(words(p), [&b"ls"[..], b"--color", b"-l", b"x"]);
        let p = r.next_command(Some(&map)).unwrap().unwrap();
        assert_eq!(words(p), [&b"echo"[..], b"ll"]);
        let p = r.next_command(Some(&map)).unwrap().unwrap();
        assert_eq!(words(p), [&b"x"[..]]);
        assert_eq!(r.offset(), 15);
        assert!(r.next_command(Some(&map)).unwrap().is_none());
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
