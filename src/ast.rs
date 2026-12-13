//! The syntax tree the parser builds and the executor walks.

use std::cell::RefCell;
use std::rc::Rc;

/// A word: the parts it was written with, expanded and joined at run time.
pub type Word = Vec<WordPart>;

/// One piece of a word.
#[derive(Clone, Debug, PartialEq)]
pub enum WordPart {
    /// Unquoted text: subject to globbing.
    Lit(Vec<u8>),
    /// Quoted text (single quotes, `$'...'`, or the plain text of a
    /// double-quoted string): taken as is.
    Quoted(Vec<u8>),
    /// A character quoted with a backslash (`\c`): taken as is, as
    /// [`WordPart::Quoted`], but printed back in its written form.
    Escaped(Vec<u8>),
    /// A double-quoted string: expansions in it are not split or globbed.
    DQuote(Vec<WordPart>),
    /// `~` or `~user` at the start of a word.
    Tilde(Vec<u8>),
    /// `$name`, `${name...}`.
    Param(Box<Param>),
    /// `$(...)`.
    CmdSub(Program),
    /// `` `...` ``: run as [`WordPart::CmdSub`]; the text between the
    /// backquotes is kept as written, as bash prints it back.
    Backquote(Program, Vec<u8>),
    /// `${ list; }` (`false`): the output of the commands, run in the
    /// shell itself as a function body is; `${| list; }` (`true`): the
    /// value they leave in `REPLY` (bash 5.3).
    FunSub(Program, bool),
    /// `$((...))`: the expression, expanded before it is evaluated.
    Arith(Word),
    /// `$[...]`: the old form of [`WordPart::Arith`], kept to be printed
    /// back as written.
    OldArith(Word),
    /// `<(...)` (`false`) or `>(...)` (`true`): process substitution,
    /// replaced by a `/dev/fd/N` path to read the command's output from
    /// or write its input to.
    ProcSub(bool, Program),
    /// An argument of a declaration builtin (`declare`, `local`,
    /// `export`, `readonly`, `typeset`) written as an assignment:
    /// expanded as one (no splitting, tilde after `:`), and an array
    /// value is passed as `name=(...)` with its elements quoted.
    Assign(Box<Assign>),
    /// Text that bash only parses when it expands it, and that does not
    /// parse (a here-document body or the single-quoted span of
    /// `"${x-'$('}"` holding an unclosed `$(`): its text, the error and
    /// the line of the error, reported when expanded.
    Unparsed(Vec<u8>, String, usize),
}

/// A parameter expansion.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    /// The name: an identifier, digits, or one of `@*#?-$!0`.
    pub name: Vec<u8>,
    /// What to do with it.
    pub op: ParamOp,
    /// `${name[sub]}`: the subscript.
    pub index: Option<Subscript>,
    /// `${!name}`: the value names the parameter to expand.
    pub indirect: bool,
    /// Written `$name` without braces, right before a brace or a comma:
    /// brace expansion may put more name characters after it, which then
    /// are part of the name (`$x{a,b}` is `$xa $xb`, as in bash).
    pub bare: bool,
    /// Written with braces (`${name}`), which printing keeps.
    pub braced: bool,
}

impl Param {
    /// `$name` / `${name op}`: no subscript, no indirection.
    pub fn new(name: Vec<u8>, op: ParamOp) -> Param {
        Param {
            name,
            op,
            index: None,
            indirect: false,
            bare: false,
            braced: false,
        }
    }
}

/// The subscript of `${name[...]}`.
#[derive(Clone, Debug, PartialEq)]
pub enum Subscript {
    /// `[@]`: every element, as separate words in `"..."`.
    At,
    /// `[*]`: every element, joined in `"..."`.
    Star,
    /// An index (arithmetic) or key (associative array).
    Expr(Word),
}

/// Where `${name/pat/rep}` replaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplaceMode {
    /// `/`: the first match.
    First,
    /// `//`: every match.
    All,
    /// `/#`: a match at the start.
    Prefix,
    /// `/%`: a match at the end.
    Suffix,
}

/// The case change of `${name^}`, `${name,}`, `${name~}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseOp {
    /// `^`
    Upper,
    /// `,`
    Lower,
    /// `~`
    Toggle,
}

/// The operator of a `${...}` expansion.
#[derive(Clone, Debug, PartialEq)]
pub enum ParamOp {
    /// `$name`, `${name}`
    Plain,
    /// `${#name}`
    Length,
    /// `${name-word}`, `${name:-word}` (the bool is the colon: also when empty)
    Default(bool, Word),
    /// `${name=word}`, `${name:=word}`
    Assign(bool, Word),
    /// `${name?word}`, `${name:?word}`
    Error(bool, Word),
    /// `${name+word}`, `${name:+word}`
    Alternate(bool, Word),
    /// `${name#pat}`, `${name##pat}` (the bool: longest match)
    TrimPrefix(bool, Word),
    /// `${name%pat}`, `${name%%pat}`
    TrimSuffix(bool, Word),
    /// `${name:offset}`, `${name:offset:length}` (arithmetic words)
    Substring(Word, Option<Word>),
    /// `${name/pat/rep}` and its `//`, `/#`, `/%` forms; `None`: no `/rep`
    Replace(ReplaceMode, Word, Option<Word>),
    /// `${name^pat}`, `${name^^pat}`... (the bool: every match, not just
    /// the first character)
    Case(CaseOp, bool, Word),
    /// `${name@X}`: `Q`, `E`, `P`, `A`, `a`, `U`, `u`, `L`, `K`, `k`
    Transform(u8),
    /// `${!prefix*}`, `${!prefix@}` (the bool: `@`)
    Names(bool),
    /// `${!name[@]}`, `${!name[*]}`: the keys of an array
    Keys,
    /// A `${...}` that is not a valid expansion: its whole text. As in
    /// bash, it is an error when expanded, not when parsed.
    Bad(Vec<u8>),
}

/// An assignment: `name=value`, `name[sub]=value`, `name+=value`,
/// `name=(...)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Assign {
    /// The variable.
    pub name: Vec<u8>,
    /// `name[sub]=`: the subscript.
    pub index: Option<Word>,
    /// `+=`
    pub append: bool,
    /// The value.
    pub value: AssignValue,
}

/// The value of an assignment.
#[derive(Clone, Debug, PartialEq)]
pub enum AssignValue {
    /// `name=word`
    Scalar(Word),
    /// `name=(...)`
    Array(Vec<ArrayItem>),
}

/// An element of `name=(...)`.
#[derive(Clone, Debug, PartialEq)]
pub struct ArrayItem {
    /// `[key]=value`: the key.
    pub key: Option<Word>,
    /// `[key]+=value`
    pub append: bool,
    /// The value: a word that may expand to several elements when it has
    /// no key.
    pub value: Word,
}

/// A list of commands, run in order.
pub type Program = Vec<ListItem>;

/// One command of a list: an and-or list, maybe run in the background.
#[derive(Clone, Debug, PartialEq)]
pub struct ListItem {
    /// The commands.
    pub and_or: AndOr,
    /// Ended with `&`.
    pub background: bool,
    /// Ended with a newline rather than `;` or `&`: bash keeps that
    /// difference when it prints a command substitution back.
    pub newline: bool,
}

/// `a && b || c`
#[derive(Clone, Debug, PartialEq)]
pub struct AndOr {
    /// The first pipeline.
    pub first: Pipeline,
    /// The rest, each with the operator before it.
    pub rest: Vec<(Connector, Pipeline)>,
}

/// `&&` or `||`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connector {
    /// `&&`
    And,
    /// `||`
    Or,
}

/// `[!] a | b | c`
#[derive(Clone, Debug, PartialEq)]
pub struct Pipeline {
    /// Started with `!`.
    pub negate: bool,
    /// The commands, at least one.
    pub commands: Vec<Command>,
}

/// A command.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Assignments, words and redirections.
    Simple(SimpleCommand),
    /// A compound command with its redirections.
    Compound(Box<Compound>, Vec<Redirect>),
    /// `name() body`, and the lines the definition starts and ends on
    /// (1-based; 0 when unknown).
    FuncDef(Vec<u8>, Rc<Command>, usize, usize),
}

/// `A=1 cmd arg >file`
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SimpleCommand {
    /// `NAME=value` before the command name.
    pub assigns: Vec<Assign>,
    /// The command name and its arguments.
    pub words: Vec<Word>,
    /// Redirections, in order.
    pub redirects: Vec<Redirect>,
    /// The line it starts on (1-based; 0 when unknown), for `$LINENO`.
    pub line: usize,
}

/// A compound command.
#[derive(Clone, Debug, PartialEq)]
pub enum Compound {
    /// `{ list; }`
    Brace(Program),
    /// `( list )`
    Subshell(Program),
    /// `if c; then a; elif d; then b; else e; fi`
    If {
        /// Each condition with its body.
        branches: Vec<(Program, Program)>,
        /// The `else` body.
        otherwise: Option<Program>,
    },
    /// `while c; do b; done`, `until c; do b; done`
    Loop {
        /// `until` rather than `while`.
        until: bool,
        /// The condition.
        cond: Program,
        /// The body.
        body: Program,
    },
    /// `for name in words; do body; done`
    For {
        /// The variable.
        var: Vec<u8>,
        /// The words, `None` for `"$@"`.
        words: Option<Vec<Word>>,
        /// The body.
        body: Program,
        /// The line it starts on, for `$LINENO` and error messages.
        line: usize,
    },
    /// `case word in pat) list;; esac`
    Case {
        /// The word matched.
        word: Word,
        /// The arms.
        arms: Vec<CaseArm>,
        /// The line it starts on.
        line: usize,
    },
    /// `[[ expression ]]`, and the line it starts on.
    Cond(Vec<CondToken>, usize),
    /// `(( expression ))`, and the line it starts on.
    Arith(Word, usize),
    /// `for (( init; cond; step )); do body; done` (each part may be empty)
    ArithFor {
        /// The line it starts on.
        line: usize,
        /// The initialization.
        init: Word,
        /// The condition: an empty one is true.
        cond: Word,
        /// The step.
        step: Word,
        /// The body.
        body: Program,
    },
    /// `select name [in words]; do body; done`
    Select {
        /// The variable.
        var: Vec<u8>,
        /// The words, `None` for `"$@"`.
        words: Option<Vec<Word>>,
        /// The body.
        body: Program,
        /// The line it starts on, for `$LINENO`.
        line: usize,
    },
    /// `time [-p] pipeline`
    Time {
        /// `-p`: the POSIX output format.
        posix: bool,
        /// The pipeline timed; `None` for a bare `time`.
        pipeline: Option<Box<Pipeline>>,
    },
    /// `coproc [NAME] command`
    Coproc {
        /// The name (`COPROC` when not given).
        name: Vec<u8>,
        /// The command run as a coprocess.
        body: Box<Command>,
    },
}

/// One arm of a `case`.
#[derive(Clone, Debug, PartialEq)]
pub struct CaseArm {
    /// The patterns, any of which selects the arm.
    pub patterns: Vec<Word>,
    /// The body.
    pub body: Program,
    /// How it ends.
    pub end: CaseEnd,
}

/// `;;`, `;&` or `;;&`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseEnd {
    /// `;;`: stop.
    Break,
    /// `;&`: run the next arm's body too.
    FallThrough,
    /// `;;&`: go on testing the next patterns.
    Continue,
}

/// A token of a `[[ ]]` expression.
#[derive(Clone, Debug, PartialEq)]
pub enum CondToken {
    /// An operand or operator word (`-f`, `==`, `$x`...).
    Word(Word),
    /// `&&`
    And,
    /// `||`
    Or,
    /// `!`
    Not,
    /// `(`
    Open,
    /// `)`
    Close,
}

/// A redirection.
#[derive(Clone, Debug, PartialEq)]
pub struct Redirect {
    /// The descriptor redirected, when written (`2>`).
    pub fd: Option<i32>,
    /// `{name}>file`: the shell picks a descriptor (10 or more) and
    /// stores its number in `name`.
    pub var: Option<Vec<u8>>,
    /// The operator.
    pub op: RedirOp,
    /// The file, descriptor or here-document.
    pub target: RedirTarget,
    /// The line it is on (0 when unknown), for the messages of a
    /// compound command's redirections.
    pub line: usize,
}

/// A redirection operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedirOp {
    /// `<`
    In,
    /// `>`
    Out,
    /// `>|`
    Clobber,
    /// `>>`
    Append,
    /// `<>`
    ReadWrite,
    /// `<&`
    DupIn,
    /// `>&`
    DupOut,
    /// `&>`
    OutErr,
    /// `&>>`
    AppendErr,
    /// `<<<`
    HereString,
    /// `<<`, `<<-`
    HereDoc,
}

/// What a redirection points at.
#[derive(Clone, Debug, PartialEq)]
pub enum RedirTarget {
    /// A word: a file name or a descriptor number.
    Word(Word),
    /// A here-document body, filled in when the parser reaches it, and
    /// what followed `<<` as written (`EOF`, `'EOF'`, `-X`), for printing.
    HereDoc(Rc<RefCell<HereDocBody>>, Vec<u8>),
}

/// The body of a here-document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HereDocBody {
    /// The text, with its expansions when the delimiter is unquoted.
    pub word: Word,
    /// The lines as read (tabs stripped for `<<-`), printed back as is.
    pub text: Vec<u8>,
    /// The line of its delimiter: where the command it ends was read to.
    pub end_line: usize,
}
