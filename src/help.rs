//! azsh's documentation of its builtins: what `help` prints, and what
//! `docs/builtins.md` is generated from.
//!
//! Every topic has a usage line, a one-line summary (`help -d`) and a
//! long text in parts (what it does, options, operands, exit status),
//! which [`page`] lays out for `help NAME`, [`manual`] for `help -m NAME`
//! and [`markdown`] for the reference page.
//!
//! In [`Topic::description`], paragraphs are separated by a blank line
//! and wrapped to the width of the output; a line that starts with `| `
//! is printed as it is, without those two characters (an example, a
//! table).

/// One help topic: a builtin, or the `time` keyword.
#[derive(Debug, Clone, Copy)]
pub struct Topic {
    /// The name, as `help` matches its patterns against it.
    pub name: &'static str,
    /// The usage line.
    pub synopsis: &'static str,
    /// What it is for, in one line (`help -d`).
    pub summary: &'static str,
    /// What it does, in more detail.
    pub description: &'static str,
    /// Each option it takes, and what it does.
    pub options: &'static [(&'static str, &'static str)],
    /// Its operands.
    pub operands: &'static [(&'static str, &'static str)],
    /// When it succeeds and when it fails.
    pub exit_status: &'static str,
}

/// The topic named `name`.
pub fn find(name: &str) -> Option<&'static Topic> {
    TOPICS.iter().find(|t| t.name == name)
}

/// The width `help` wraps its text to.
const WIDTH: usize = 76;

/// Appends `text` wrapped to [`WIDTH`], each line starting with `indent`
/// spaces (`first` for the first line, whose start may already be
/// written).
fn wrap(out: &mut String, text: &str, first: usize, indent: usize) {
    let mut col = first;
    let mut line_start = true;
    for word in text.split_whitespace() {
        if !line_start && col + 1 + word.len() > WIDTH {
            out.push('\n');
            out.push_str(&" ".repeat(indent));
            col = indent;
            line_start = true;
        }
        if !line_start {
            out.push(' ');
            col += 1;
        }
        out.push_str(word);
        col += word.len();
        line_start = false;
    }
    out.push('\n');
}

/// Appends `text` (paragraphs, and lines kept as they are) indented by
/// `indent`.
fn paragraphs(out: &mut String, text: &str, indent: usize) {
    for (n, para) in text.split("\n\n").enumerate() {
        if n > 0 {
            out.push('\n');
        }
        let mut prose = String::new();
        for line in para.lines() {
            if let Some(kept) = line.strip_prefix("| ") {
                if !prose.is_empty() {
                    out.push_str(&" ".repeat(indent));
                    wrap(out, &prose, indent, indent);
                    prose.clear();
                }
                out.push_str(&" ".repeat(indent + 2));
                out.push_str(kept);
                out.push('\n');
            } else {
                if !prose.is_empty() {
                    prose.push(' ');
                }
                prose.push_str(line.trim());
            }
        }
        if !prose.is_empty() {
            out.push_str(&" ".repeat(indent));
            wrap(out, &prose, indent, indent);
        }
    }
}

/// Appends a list of terms and their texts: the text beside a short
/// term, under a long one.
fn terms(out: &mut String, list: &[(&str, &str)], indent: usize) {
    const COLUMN: usize = 14;
    for (term, text) in list {
        out.push_str(&" ".repeat(indent));
        out.push_str(term);
        let at = indent + term.len();
        if at + 2 <= indent + COLUMN {
            out.push_str(&" ".repeat(indent + COLUMN - at));
        } else {
            out.push('\n');
            out.push_str(&" ".repeat(indent + COLUMN));
        }
        wrap(out, text, indent + COLUMN, indent + COLUMN);
    }
}

/// What `help NAME` prints: the usage line, then the text indented.
pub fn page(t: &Topic) -> String {
    let mut s = format!("{}: {}\n", t.name, t.synopsis);
    s.push_str("    ");
    wrap(&mut s, t.summary, 4, 4);
    s.push('\n');
    paragraphs(&mut s, t.description, 4);
    if !t.options.is_empty() {
        s.push_str("\n    Options:\n");
        terms(&mut s, t.options, 6);
    }
    if !t.operands.is_empty() {
        s.push_str("\n    Operands:\n");
        terms(&mut s, t.operands, 6);
    }
    s.push_str("\n    Exit status:\n");
    paragraphs(&mut s, t.exit_status, 6);
    s
}

/// What `help -m NAME` prints: a manual page, in sections.
pub fn manual(t: &Topic) -> String {
    let mut s = String::from("NAME\n    ");
    s.push_str(t.name);
    s.push_str(" - ");
    wrap(&mut s, t.summary, 7 + t.name.len(), 8);
    s.push_str("\nSYNOPSIS\n    ");
    s.push_str(t.synopsis);
    s.push_str("\n\nDESCRIPTION\n");
    paragraphs(&mut s, t.description, 4);
    if !t.options.is_empty() {
        s.push_str("\nOPTIONS\n");
        terms(&mut s, t.options, 4);
    }
    if !t.operands.is_empty() {
        s.push_str("\nOPERANDS\n");
        terms(&mut s, t.operands, 4);
    }
    s.push_str("\nEXIT STATUS\n");
    paragraphs(&mut s, t.exit_status, 4);
    s
}

/// Appends `text` as Markdown: paragraphs, and the lines kept as they
/// are in code blocks.
fn md_paragraphs(out: &mut String, text: &str) {
    for para in text.split("\n\n") {
        let mut prose = String::new();
        let mut code = String::new();
        let flush_prose = |out: &mut String, prose: &mut String| {
            if !prose.is_empty() {
                out.push_str(prose);
                out.push_str("\n\n");
                prose.clear();
            }
        };
        let flush_code = |out: &mut String, code: &mut String| {
            if !code.is_empty() {
                out.push_str("```\n");
                out.push_str(code);
                out.push_str("```\n\n");
                code.clear();
            }
        };
        for line in para.lines() {
            if let Some(kept) = line.strip_prefix("| ") {
                flush_prose(out, &mut prose);
                code.push_str(kept);
                code.push('\n');
            } else {
                flush_code(out, &mut code);
                if !prose.is_empty() {
                    prose.push(' ');
                }
                prose.push_str(line.trim());
            }
        }
        flush_prose(out, &mut prose);
        flush_code(out, &mut code);
    }
}

/// The reference page of every builtin, `docs/builtins.md`.
pub fn markdown() -> String {
    let mut s = String::from(
        "# azsh builtins\n\n\
         <!-- Generated from src/help.rs: edit the texts there, then run\n\
         `AZSH_REGEN_DOCS=1 cargo test --test docs` to rewrite this file. -->\n\n\
         The commands built into azsh, as `help` describes them. In a\n\
         synopsis, `[x]` is optional and `x ...` may be repeated.\n\n\
         | Builtin | What it does |\n\
         | --- | --- |\n",
    );
    for t in TOPICS {
        s.push_str(&format!("| `{}` | {} |\n", t.name, t.summary));
    }
    for t in TOPICS {
        while s.ends_with("\n\n") {
            s.pop();
        }
        s.push_str(&format!("\n## `{}`\n\n{}\n\n", t.name, t.summary));
        s.push_str(&format!("```\n{}\n```\n\n", t.synopsis));
        md_paragraphs(&mut s, t.description);
        for (title, list) in [("Options", t.options), ("Operands", t.operands)] {
            if list.is_empty() {
                continue;
            }
            s.push_str(&format!("**{title}**\n\n"));
            for (term, text) in list {
                s.push_str(&format!("- `{term}`: {text}\n"));
            }
            s.push('\n');
        }
        s.push_str("**Exit status**\n\n");
        md_paragraphs(&mut s, t.exit_status);
    }
    while s.ends_with("\n\n") {
        s.pop();
    }
    s
}

// ---- the texts ------------------------------------------------------------

const DOT: Topic = Topic {
    name: ".",
    synopsis: ". [-p path] filename [arguments]",
    summary: "Run the commands of a file in the current shell.",
    description: "Reads FILENAME and runs its commands in the current shell, \
        not in a child: the variables, functions and options it sets stay \
        set afterwards. A `return` in the file ends it early.\n\n\
        A FILENAME without a slash is looked for in the directories of \
        `PATH` when the `sourcepath` shell option is on (the default), \
        then in the current directory unless the shell is in POSIX mode. \
        The file does not need to be executable.\n\n\
        With ARGUMENTS, the positional parameters are set to them while \
        the file runs, and restored after it.",
    options: &[(
        "-p PATH",
        "Look for FILENAME in the directories of PATH (separated by \
         colons) instead of `PATH`.",
    )],
    operands: &[
        ("filename", "The file to read."),
        ("arguments", "The positional parameters for the file."),
    ],
    exit_status: "The status of the last command the file ran, 0 when it \
        ran none. 1 when the file cannot be found or read, 2 for a usage \
        error.",
};

const COLON: Topic = Topic {
    name: ":",
    synopsis: ": [arguments]",
    summary: "Do nothing, successfully.",
    description: "Expands its arguments and ignores them. Handy where the \
        syntax wants a command, or to run expansions only for their side \
        effects, as in `: ${VAR:=default}`.",
    options: &[],
    operands: &[("arguments", "Expanded, then ignored.")],
    exit_status: "Always 0.",
};

/// The conditions `test` and `[` check: each line says when it holds.
const TEST_OPERANDS: &[(&str, &str)] = &[
    ("WORD", "A word on its own: it has at least one character."),
    ("-n WORD", "WORD has at least one character."),
    ("-z WORD", "WORD has no characters at all."),
    ("A = B, A == B", "A and B are the same string."),
    ("A != B", "A and B are different strings."),
    (
        "A < B, A > B",
        "A comes before (after) B in byte order. Quote the \
        operator, or the shell takes it for a redirection.",
    ),
    (
        "X -eq Y",
        "X and Y compared as integers. The other comparisons: \
        `-ne` (not equal), `-lt` (less), `-le` (at most), `-gt` \
        (greater), `-ge` (at least).",
    ),
    (
        "-e PATH",
        "Something exists at PATH (`-a PATH` is an older \
        spelling).",
    ),
    ("-f PATH", "PATH leads to a plain file."),
    ("-d PATH", "PATH leads to a directory."),
    ("-h PATH, -L PATH", "PATH itself is a symbolic link."),
    (
        "-b PATH, -c PATH",
        "PATH is a block (character) device node.",
    ),
    ("-p PATH", "PATH is a FIFO."),
    ("-S PATH", "PATH is a socket."),
    ("-s PATH", "PATH has a size above zero."),
    (
        "-r, -w, -x PATH",
        "The shell may read, write or execute (for a \
        directory: search) PATH.",
    ),
    (
        "-u, -g, -k PATH",
        "PATH carries the setuid, setgid or sticky mode \
        bit.",
    ),
    (
        "-O, -G PATH",
        "PATH belongs to the shell's effective user (group).",
    ),
    (
        "-N PATH",
        "PATH's modification time is later than its access \
        time.",
    ),
    ("-t FD", "Descriptor FD is a terminal."),
    (
        "P -nt Q",
        "P's modification time is later than Q's, or only P \
        exists.",
    ),
    (
        "P -ot Q",
        "The other way round: Q is the newer one, or only Q \
        exists.",
    ),
    (
        "P -ef Q",
        "P and Q lead to one file: same device, same inode.",
    ),
    ("-o NAME", "The `set -o` option NAME is on."),
    (
        "-v NAME",
        "Variable NAME, or the array element `NAME[KEY]`, has a \
        value.",
    ),
    ("-R NAME", "NAME is a nameref variable."),
    ("! E", "Inverts E."),
    ("( E )", "Groups E, to override precedence."),
    ("E1 -a E2", "Both E1 and E2 hold."),
    ("E1 -o E2", "At least one of E1 and E2 holds."),
];

const TEST_DESCRIPTION: &str = "Checks the condition its arguments \
    spell out and answers through the exit status alone: success when it \
    holds, failure when it does not. Every operator and every operand is \
    an argument of its own. The operands below list the conditions and \
    when each one holds.\n\n\
    How the arguments are read depends on how many there are: with one, \
    the test is whether it is not empty; with two or three, a unary or \
    binary operator is looked for first, so `test -f` and `test = = =` \
    do what one would hope. `!` has the highest precedence, then `-a`, \
    then `-o`.\n\n\
    Files given as `/dev/fd/N` name the shell's descriptor N.";

const TEST_EXIT: &str = "0 if the expression is true, 1 if it is false, \
    2 if it is not a valid expression.";

const BRACKET: Topic = Topic {
    name: "[",
    synopsis: "[ arg... ]",
    summary: "Check a condition, like `test`, with a closing `]`.",
    description: TEST_DESCRIPTION,
    options: &[],
    operands: TEST_OPERANDS,
    exit_status: TEST_EXIT,
};

const ALIAS: Topic = Topic {
    name: "alias",
    synopsis: "alias [-p] [name[=value] ... ]",
    summary: "Define or show aliases.",
    description: "With `NAME=VALUE`, makes NAME an alias for VALUE: when \
        NAME is the first word of a simple command, VALUE replaces it \
        before the command is parsed. If VALUE ends with a blank, the next \
        word is checked for an alias too.\n\n\
        With a NAME alone, shows that alias. With no operand, shows every \
        alias, in a form that can be read back as input.\n\n\
        Aliases are expanded in interactive shells, and in scripts once \
        `shopt -s expand_aliases` is on.",
    options: &[(
        "-p",
        "Show every alias as an `alias` command, before \
        handling the operands.",
    )],
    operands: &[
        ("name=value", "Define alias NAME."),
        ("name", "Show alias NAME."),
    ],
    exit_status: "0, or 1 if some NAME is not an alias. 2 for an invalid \
        option.",
};

const BG: Topic = Topic {
    name: "bg",
    synopsis: "bg [job_spec ...]",
    summary: "Resume stopped jobs in the background.",
    description: "Lets each job continue, in the background, as if it had \
        been started with `&`. With no JOB_SPEC, the current job.\n\n\
        Job control must be on (`set -m`, the default in interactive \
        shells).",
    options: &[],
    operands: &[(
        "job_spec",
        "A job: `%N` (its number), `%+` or `%%` (the current one), `%-` \
         (the previous one), `%STRING` (the one whose command starts with \
         STRING), `%?STRING` (the one whose command contains it).",
    )],
    exit_status: "0, or 1 if job control is off or a job cannot be \
        found or resumed.",
};

const BIND: Topic = Topic {
    name: "bind",
    synopsis: "bind [-lpsvPSVX] [-m keymap] [-f filename] [-q name] [-u name] [-r keyseq] [-x keyseq:shell-command] [keyseq:readline-function or readline-command]",
    summary: "Show or change the key bindings and settings of the line editor.",
    description: "Without options, each operand is a line as an inputrc \
        file would have it: `\"KEYSEQ\": FUNCTION` binds a key sequence to \
        an editing function, `\"KEYSEQ\": \"TEXT\"` makes it type TEXT, and \
        `set VARIABLE VALUE` changes a setting. Quote the whole line so it \
        stays one argument:\n\n\
        | bind '\"\\C-t\": transpose-words'\n\n\
        The listing options print the current state; the upper-case ones \
        print it in inputrc form, ready to be read back.",
    options: &[
        (
            "-m KEYMAP",
            "Work on KEYMAP (emacs, vi, vi-insert, vi-command...) \
            instead of the current one.",
        ),
        ("-l", "List the names of the editing functions."),
        (
            "-p",
            "List the functions and their bindings, in inputrc form.",
        ),
        ("-P", "List the functions and the keys bound to them."),
        (
            "-s",
            "List the key sequences that type text, in inputrc form.",
        ),
        ("-S", "List the key sequences that type text, and the text."),
        ("-v", "List the settings, in inputrc form."),
        ("-V", "List the settings and their values."),
        (
            "-X",
            "List the key sequences bound to shell commands with `-x`, \
            in a form `bind` reads back.",
        ),
        ("-f FILE", "Read bindings from FILE."),
        ("-q FUNCTION", "Tell which keys run FUNCTION."),
        ("-u FUNCTION", "Remove every binding of FUNCTION."),
        (
            "-r KEYSEQ",
            "Unbind KEYSEQ: typing it does nothing special any more.",
        ),
        (
            "-x KEYSEQ:COMMAND",
            "Run the shell command COMMAND when KEYSEQ is \
            typed. COMMAND sees the line in `READLINE_LINE` and the cursor \
            in `READLINE_POINT`, and may change both.",
        ),
    ],
    operands: &[(
        "binding",
        "A key binding or setting, as in an inputrc \
        file.",
    )],
    exit_status: "0, or 1 for an unknown function, a bad binding or an \
        unreadable file. 2 for a usage error.",
};

const BREAK: Topic = Topic {
    name: "break",
    synopsis: "break [n]",
    summary: "Leave a for, while, until or select loop.",
    description: "Ends the innermost enclosing loop, and the shell goes on \
        after its `done`. With N, ends N nested loops at once; a larger N \
        than there are loops ends them all.",
    options: &[],
    operands: &[("n", "How many loops to leave, at least 1 (default 1).")],
    exit_status: "A zero or negative count exits all enclosing loops with status 1. \
        A nonnumeric count fails with status 2. Outside a loop, \
        `break` does nothing and succeeds.",
};

const BUILTIN: Topic = Topic {
    name: "builtin",
    synopsis: "builtin [shell-builtin [arg ...]]",
    summary: "Run a builtin, bypassing functions of the same name.",
    description: "Runs SHELL-BUILTIN with ARGs even if a function has the \
        same name: a function named `cd` can call `builtin cd` to do the \
        real work.",
    options: &[],
    operands: &[
        ("shell-builtin", "The builtin to run."),
        ("arg", "Its arguments."),
    ],
    exit_status: "That of the builtin; 1 if SHELL-BUILTIN is not one (or \
        was turned off with `enable -n`). 0 with no operand.",
};

const CALLER: Topic = Topic {
    name: "caller",
    synopsis: "caller [expr]",
    summary: "Tell where the current function or sourced file was called from.",
    description: "Without EXPR, prints the line number and the file of the \
        current call. With EXPR, prints the line, the function name and \
        the file of the call EXPR frames up the stack: 0 is the current \
        one, 1 its caller, and so on. A loop over increasing values gives \
        a stack trace.",
    options: &[],
    operands: &[("expr", "How many frames to go up, from 0.")],
    exit_status: "0, or 1 outside of any function or sourced file, or \
        when EXPR goes past the top of the stack. 2 if EXPR is not a \
        number.",
};

const CD: Topic = Topic {
    name: "cd",
    synopsis: "cd [-L|[-P [-e]]] [-@] [dir]",
    summary: "Change the current directory.",
    description: "Makes DIR the current directory, and updates `PWD` and \
        `OLDPWD`. With no DIR, goes to `HOME`; `cd -` goes back to \
        `OLDPWD` and prints it.\n\n\
        A relative DIR that does not start with `.` or `..` is looked for \
        in each directory of `CDPATH` first; when it is found there \
        through a non-empty entry, the new directory is printed.\n\n\
        By default (`-L`), symbolic links are kept in the path: `..` \
        removes the last component of `PWD` rather than going to the real \
        parent.",
    options: &[
        (
            "-L",
            "Follow `..` in the logical path, keeping symbolic links \
            (the default).",
        ),
        (
            "-P",
            "Resolve symbolic links: `PWD` becomes the physical path. \
            The default when `set -o physical` is on.",
        ),
        (
            "-e",
            "Accepted with `-P` for compatibility; azsh ignores it.",
        ),
        ("-@", "Accepted for compatibility; has no effect."),
    ],
    operands: &[("dir", "The new directory, or `-` for the previous one.")],
    exit_status: "0 if the directory changed, 1 if not (or if `HOME` or \
        `OLDPWD` is needed and unset). 2 for an invalid option or too \
        many operands.",
};

const COMMAND: Topic = Topic {
    name: "command",
    synopsis: "command [-pVv] command [arg ...]",
    summary: "Run a command without looking up functions, or tell what it is.",
    description: "Runs COMMAND with ARGs as a builtin or a program, \
        skipping any function or alias of that name. A special builtin \
        run this way loses its special properties: an error in it does \
        not end the shell.\n\n\
        With `-v` or `-V`, runs nothing and tells instead how COMMAND \
        would be found.",
    options: &[
        (
            "-p",
            "Search a default `PATH` that finds the standard \
            utilities, instead of the current one.",
        ),
        (
            "-v",
            "Print how the shell would find COMMAND: the path of a \
            program, or the word itself for a builtin, function or keyword, \
            or the definition of an alias.",
        ),
        ("-V", "Same, as a sentence (`cd is a shell builtin`)."),
    ],
    operands: &[
        ("command", "The command to run or describe."),
        ("arg", "Its arguments."),
    ],
    exit_status: "That of COMMAND, 127 if it cannot be found, 126 if it \
        cannot be run. With `-v` or `-V`: 0 if COMMAND was found, 1 if \
        not.",
};

/// The options `complete` and `compgen` share.
const COMP_OPTIONS: &[(&str, &str)] = &[
    (
        "-o OPTION",
        "Set a completion option: `bashdefault` (fall back to \
        the shell's own completion), `default` (fall back to file names), \
        `dirnames` (fall back to directory names), `filenames` (the words \
        are file names: quote them, add `/` to directories), `fullquote`, \
        `noquote`, `nosort`, `nospace` (add no space after a word), \
        `plusdirs` (add directory names).",
    ),
    (
        "-A ACTION",
        "Add the words of ACTION: `alias`, `arrayvar`, \
        `binding`, `builtin`, `command`, `directory`, `disabled`, \
        `enabled`, `export`, `file`, `function`, `group`, `helptopic`, \
        `hostname`, `job`, `keyword`, `running`, `service`, `setopt`, \
        `shopt`, `signal`, `stopped`, `user` or `variable`.",
    ),
    (
        "-a",
        "Same as `-A alias`; likewise `-b` builtin, `-c` command, \
        `-d` directory, `-e` export, `-f` file, `-g` group, `-j` job, \
        `-k` keyword, `-s` service, `-u` user, `-v` variable.",
    ),
    ("-G GLOB", "Add the file names that match GLOB."),
    (
        "-W WORDS",
        "Add the words of WORDS, split on `IFS` after \
        expansion.",
    ),
    (
        "-F FUNCTION",
        "Call shell function FUNCTION with the command name, \
        the word and the word before it; it leaves its words in the \
        `COMPREPLY` array. It also sees `COMP_WORDS`, `COMP_CWORD`, \
        `COMP_LINE` and `COMP_POINT`.",
    ),
    (
        "-C COMMAND",
        "Run COMMAND like `-F`; each line of its output is a \
        word.",
    ),
    (
        "-X PATTERN",
        "Remove the words that match PATTERN; with a leading \
        `!`, keep only them.",
    ),
    ("-P PREFIX", "Put PREFIX before each word."),
    ("-S SUFFIX", "Put SUFFIX after each word."),
];

const COMPGEN: Topic = Topic {
    name: "compgen",
    synopsis: "compgen [-V varname] [-abcdefgjksuv] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [word]",
    summary: "Print the completions that options would give for a word.",
    description: "Makes the list of words the options describe, as \
        `complete` would for a command, keeps those that start with WORD, \
        and prints them one per line. It is meant for completion \
        functions, and handy to try out a completion setting.",
    options: &[
        (
            "-V NAME",
            "Put the words in the indexed array NAME instead of \
            printing them.",
        ),
        COMP_OPTIONS[0],
        COMP_OPTIONS[1],
        COMP_OPTIONS[2],
        COMP_OPTIONS[3],
        COMP_OPTIONS[4],
        COMP_OPTIONS[5],
        COMP_OPTIONS[6],
        COMP_OPTIONS[7],
        COMP_OPTIONS[8],
        COMP_OPTIONS[9],
    ],
    operands: &[(
        "word",
        "Keep only the words that start with it; with \
        none, keep them all.",
    )],
    exit_status: "0 if some word was produced, 1 if none was. 2 for a \
        usage error.",
};

const COMPLETE: Topic = Topic {
    name: "complete",
    synopsis: "complete [-abcdefgjksuv] [-pr] [-DEI] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [name ...]",
    summary: "Say how Tab completes the arguments of commands.",
    description: "Stores, for each NAME, how the line editor completes \
        the arguments of the command NAME: the options describe the words \
        to offer, as for `compgen`.\n\n\
        With no option and no NAME, or with `-p`, prints the settings as \
        `complete` commands.",
    options: &[
        ("-p", "Print the settings of each NAME, or of all."),
        ("-r", "Remove the settings of each NAME, or of all."),
        (
            "-D",
            "Set the default completion, for commands that have none.",
        ),
        ("-E", "Set the completion of an empty line."),
        (
            "-I",
            "Set the completion of the first word (the command \
            name).",
        ),
        COMP_OPTIONS[0],
        COMP_OPTIONS[1],
        COMP_OPTIONS[2],
        COMP_OPTIONS[3],
        COMP_OPTIONS[4],
        COMP_OPTIONS[5],
        COMP_OPTIONS[6],
        COMP_OPTIONS[7],
        COMP_OPTIONS[8],
        COMP_OPTIONS[9],
    ],
    operands: &[("name", "A command name, or a path.")],
    exit_status: "0, or 1 when `-p` or `-r` finds no setting for a NAME. \
        2 for a usage error.",
};

const COMPOPT: Topic = Topic {
    name: "compopt",
    synopsis: "compopt [-o|+o option] [-DEI] [name ...]",
    summary: "Change the completion options of a command, or of the running completion.",
    description: "Turns completion options (those of `complete -o`) on or \
        off for each NAME. Without NAME, works on the completion being \
        computed, so a completion function can change how its words are \
        shown. With no `-o` or `+o`, prints the options.",
    options: &[
        ("-o OPTION", "Turn OPTION on."),
        ("+o OPTION", "Turn OPTION off."),
        ("-D", "Work on the default completion."),
        ("-E", "Work on the completion of an empty line."),
        ("-I", "Work on the completion of the first word."),
    ],
    operands: &[("name", "A command that has a completion setting.")],
    exit_status: "0, or 1 if a NAME has no completion setting, or there \
        is none running. 2 for a usage error.",
};

const CONTINUE: Topic = Topic {
    name: "continue",
    synopsis: "continue [n]",
    summary: "Go on to the next turn of a for, while, until or select loop.",
    description: "Skips the rest of the body of the innermost loop and \
        starts its next turn (a `while` or `until` loop tests its \
        condition again). With N, does so for the Nth enclosing loop, \
        leaving the inner ones.",
    options: &[],
    operands: &[("n", "Which loop, counted outwards from 1 (default 1).")],
    exit_status: "A zero or negative count exits all enclosing loops with status 1. \
        A nonnumeric count fails with status 2. Outside a loop, \
        `continue` does nothing and succeeds.",
};

/// The attribute options of `declare`, `typeset` and `local`.
const DECLARE_OPTIONS: &[(&str, &str)] = &[
    (
        "-p",
        "Print each NAME (or every variable) as a `declare` command \
        that recreates it.",
    ),
    (
        "-f",
        "Work on functions: print their definitions, or set their \
        attributes.",
    ),
    ("-F", "Print only the names of functions."),
    (
        "-g",
        "Create or change global variables, even inside a function.",
    ),
    ("-a", "Make each NAME an indexed array."),
    ("-A", "Make each NAME an associative array."),
    (
        "-i",
        "Give the integer attribute: values assigned are evaluated as \
        arithmetic.",
    ),
    ("-l", "Turn the value to lower case on each assignment."),
    ("-u", "Turn the value to upper case on each assignment."),
    ("-c", "Capitalize the value on each assignment."),
    (
        "-n",
        "Make NAME a reference: using it uses the variable named by \
        its value.",
    ),
    ("-r", "Make NAME read-only."),
    ("-x", "Export NAME to the commands the shell runs."),
    (
        "-t",
        "Give the trace attribute: a function inherits the `DEBUG` \
        and `RETURN` traps.",
    ),
    (
        "-I",
        "For a new local variable: start with the value and \
        attributes of the variable of that name outside the function.",
    ),
];

const DECLARE_DESCRIPTION: &str = "Each NAME becomes a variable with \
    the attributes the options ask for. A value can be given at the same \
    time, `NAME=VALUE`, or for an \
    array a list, `NAME=(...)`.\n\n\
    An option with `+` instead of `-` takes the attribute away (except \
    that read-only stays). Inside a function, the variables are local to \
    it unless `-g` is given.\n\n\
    With no NAME, lists the variables with the attributes given, or all \
    variables and their values.";

const DECLARE_EXIT: &str = "0, or 1 when an assignment fails (a \
    read-only variable, an invalid name) or `-f`/`-p` finds no such \
    NAME. 2 for an invalid option.";

const DECLARE: Topic = Topic {
    name: "declare",
    synopsis: "declare [-aAfFgiIlnrtux] [name[=value] ...] or declare -p [-aAfFilnrtux] [name ...]",
    summary: "Set variables and their attributes, or show them.",
    description: DECLARE_DESCRIPTION,
    options: DECLARE_OPTIONS,
    operands: &[("name[=value]", "A variable to declare, and its value.")],
    exit_status: DECLARE_EXIT,
};

const DIRS: Topic = Topic {
    name: "dirs",
    synopsis: "dirs [-clpv] [+N] [-N]",
    summary: "Show the directory stack.",
    description: "Prints the directory stack that `pushd` and `popd` \
        manage, on one line: the current directory first, then the saved \
        ones. The home directory shows as `~`.",
    options: &[
        ("-c", "Empty the stack (the current directory stays)."),
        ("-l", "Print full paths, without `~`."),
        ("-p", "Print one entry per line."),
        ("-v", "Print one entry per line, with its position."),
    ],
    operands: &[
        ("+N", "Print only entry N, counting from 0 at the left."),
        ("-N", "Print only entry N, counting from 0 at the right."),
    ],
    exit_status: "0, or 1 if N is past the end of the stack. 2 for an \
        invalid option.",
};

const DISOWN: Topic = Topic {
    name: "disown",
    synopsis: "disown [-h] [-ar] [jobspec ... | pid ...]",
    summary: "Forget jobs, so the shell no longer tracks or signals them.",
    description: "Takes each job out of the job table: it keeps running, \
        but `jobs` no longer shows it and the shell does not send it \
        `SIGHUP` when it exits. With no operand, the current job.",
    options: &[
        (
            "-h",
            "Keep the jobs in the table, only mark them to not get \
            `SIGHUP`.",
        ),
        ("-a", "With no operand: all jobs."),
        ("-r", "Only the running jobs."),
    ],
    operands: &[
        ("jobspec", "A job, as `%N` and the forms `bg` takes."),
        ("pid", "The process id of a job."),
    ],
    exit_status: "0, or 1 if a job cannot be found. 2 for an invalid \
        option.",
};

const ECHO: Topic = Topic {
    name: "echo",
    synopsis: "echo [-neE] [arg ...]",
    summary: "Print the arguments.",
    description: "Writes its arguments to standard output, separated by \
        spaces and followed by a newline. Only arguments made of the \
        option letters below are options; anything else, `--` included, \
        is printed.\n\n\
        With `-e` (or the `xpg_echo` shell option), these escapes are \
        replaced:\n\n\
        | \\a  bell             \\b  backspace      \\c  stop all output\n\
        | \\e  escape           \\f  form feed      \\n  newline\n\
        | \\r  carriage return  \\t  tab            \\v  vertical tab\n\
        | \\\\  backslash        \\0NNN  octal byte  \\xHH  hexadecimal byte\n\
        | \\uHHHH, \\UHHHHHHHH  the character with that code point",
    options: &[
        ("-n", "Do not print the final newline."),
        ("-e", "Replace the escapes."),
        ("-E", "Do not replace the escapes (the default)."),
    ],
    operands: &[("arg", "The words to print.")],
    exit_status: "0, or 1 if writing fails.",
};

const ENABLE: Topic = Topic {
    name: "enable",
    synopsis: "enable [-a] [-dnps] [-f filename] [name ...]",
    summary: "Turn builtins off and on, or list them.",
    description: "A builtin turned off with `-n` is no longer found as a \
        command, so a program of the same name in `PATH` runs instead. \
        `enable NAME` turns it back on.\n\n\
        With no NAME, lists the builtins that are on (with `-n`, those \
        that are off), as `enable` commands.\n\n\
        azsh cannot load builtins from files: `-f` and `-d` report an \
        error.",
    options: &[
        ("-n", "Turn each NAME off, or list those that are off."),
        ("-a", "List all builtins, on or off."),
        ("-p", "List (the default when there is no NAME)."),
        ("-s", "List only the special builtins."),
        ("-f FILE", "Load builtins from FILE: not available."),
        ("-d", "Remove a loaded builtin: not available."),
    ],
    operands: &[("name", "A builtin.")],
    exit_status: "0, or 1 if a NAME is not a builtin. 2 for an invalid \
        option, `-f` or `-d`.",
};

const EVAL: Topic = Topic {
    name: "eval",
    synopsis: "eval [arg ...]",
    summary: "Join the arguments into a command line and run it.",
    description: "Joins its arguments with spaces and runs the result as \
        shell input, in the current shell: it is parsed and expanded \
        again. That is the way to run a command built in a variable that \
        holds quotes, redirections or several commands.",
    options: &[],
    operands: &[("arg", "The pieces of the command.")],
    exit_status: "That of the commands run; 0 if there are none. 2 for a \
        syntax error.",
};

const EXEC: Topic = Topic {
    name: "exec",
    synopsis: "exec [-cl] [-a name] [command [argument ...]] [redirection ...]",
    summary: "Replace the shell with a command, or redirect the shell's own descriptors.",
    description: "With COMMAND, runs it in place of the shell: the shell \
        process becomes COMMAND, and nothing after `exec` runs. COMMAND \
        is looked for in `PATH`; functions and builtins do not count.\n\n\
        With only redirections, applies them to the shell itself, for \
        good: `exec 3<file` opens descriptor 3, `exec >log` sends all \
        later output to `log`.\n\n\
        If COMMAND cannot be run, a non-interactive shell exits, unless \
        the `execfail` shell option is on.",
    options: &[
        ("-a NAME", "Pass NAME as the command's argument zero."),
        ("-c", "Run COMMAND with an empty environment."),
        ("-l", "Put `-` before argument zero, as login shells get."),
    ],
    operands: &[
        ("command", "The program to run."),
        ("argument", "Its arguments."),
    ],
    exit_status: "Does not return when COMMAND runs. Otherwise 127 if \
        COMMAND cannot be found, 126 if it cannot be run, 1 if a \
        redirection fails, 0 if there is no COMMAND.",
};

const EXIT: Topic = Topic {
    name: "exit",
    synopsis: "exit [n]",
    summary: "Leave the shell.",
    description: "Ends the shell with status N. The `EXIT` trap runs \
        first. In a subshell, ends only that subshell.\n\n\
        In an interactive shell with stopped jobs (or running ones, with \
        `shopt -s checkjobs`), the first `exit` only warns; a second one \
        in a row exits.",
    options: &[],
    operands: &[(
        "n",
        "The exit status, taken modulo 256; by default the \
        status of the last command.",
    )],
    exit_status: "N. When N is not a number, an error is reported, the \
        shell does not exit and the status is 2.",
};

const EXPORT: Topic = Topic {
    name: "export",
    synopsis: "export [-fn] [name[=value] ...] or export -p",
    summary: "Pass variables to the commands the shell runs.",
    description: "Marks each NAME for export: commands the shell starts \
        get it in their environment. `NAME=VALUE` also assigns it.\n\n\
        With no NAME, or with `-p`, lists the exported variables as \
        commands that recreate them.",
    options: &[
        (
            "-f",
            "Work on functions instead of variables: exported \
            functions are passed to child azsh or bash processes.",
        ),
        ("-n", "Take the export mark away."),
        (
            "-p",
            "List the exported variables (or functions with `-f`).",
        ),
    ],
    operands: &[("name[=value]", "A variable to export, and its value.")],
    exit_status: "0, or 1 if a NAME is not valid or is read-only. 2 for \
        an invalid option.",
};

const FALSE: Topic = Topic {
    name: "false",
    synopsis: "false",
    summary: "Fail, doing nothing.",
    description: "Does nothing, and fails. Arguments are ignored.",
    options: &[],
    operands: &[],
    exit_status: "Always 1.",
};

const FC: Topic = Topic {
    name: "fc",
    synopsis: "fc [-e ename] [-lnr] [first] [last] or fc -s [pat=rep] [command]",
    summary: "List, edit and rerun commands from the history.",
    description: "Takes the history entries from FIRST to LAST, opens \
        them in an editor, and runs what is saved when the editor exits. \
        The editor is ENAME, or `FCEDIT`, or `EDITOR`, or `vi`.\n\n\
        With `-l`, lists the entries instead (by default the last 16).\n\n\
        With `-s`, reruns one command at once: the latest one, or the \
        latest that starts with COMMAND, after replacing each PAT with \
        REP. `alias r='fc -s'` makes `r` rerun the last command.",
    options: &[
        (
            "-e ENAME",
            "Use ENAME as the editor; `-e -` reruns without \
            editing, like `-s`.",
        ),
        ("-l", "List instead of editing."),
        ("-n", "List without the entry numbers."),
        ("-r", "Reverse the order."),
        ("-s", "Rerun a command without editing."),
    ],
    operands: &[
        (
            "first",
            "The first entry: a number (negative counts back from \
            the latest), or the start of a command. The default is the \
            latest (with `-l`, 16 back).",
        ),
        (
            "last",
            "The last entry, written the same way; by default FIRST \
            (with `-l`, the latest).",
        ),
        ("pat=rep", "With `-s`: a replacement to make."),
    ],
    exit_status: "That of the commands rerun; 1 if an entry cannot be \
        found or the editor fails. 2 for a usage error.",
};

const FG: Topic = Topic {
    name: "fg",
    synopsis: "fg [job_spec]",
    summary: "Bring a job to the foreground.",
    description: "Makes JOB_SPEC (by default the current job) the \
        foreground job, resuming it if it was stopped, and waits for it \
        as for any foreground command. Job control must be on.",
    options: &[],
    operands: &[("job_spec", "A job, in the forms `bg` takes.")],
    exit_status: "That of the job; 1 if job control is off or the job \
        cannot be found.",
};

const GETOPTS: Topic = Topic {
    name: "getopts",
    synopsis: "getopts optstring name [arg ...]",
    summary: "Read the options of a script or function, one at a time.",
    description: "Each call looks at the next option in the positional \
        parameters (or in ARGs), puts its letter in variable NAME and \
        moves `OPTIND` on. It is meant for a loop:\n\n\
        | while getopts 'ab:' opt; do\n\
        |   case $opt in\n\
        |     a) all=1 ;;\n\
        |     b) base=$OPTARG ;;\n\
        |     ?) exit 2 ;;\n\
        |   esac\n\
        | done\n\
        | shift $((OPTIND - 1))\n\n\
        OPTSTRING lists the option letters; a letter followed by `:` \
        takes an argument, which goes to `OPTARG`. `OPTIND` starts at 1; \
        set it back to 1 to parse a new list.\n\n\
        Without the leading `:`, an unknown option or a missing argument \
        sets NAME to `?`, unsets `OPTARG` and prints an error (unless \
        `OPTERR` is 0). With the leading `:`, nothing is printed: an \
        unknown option sets NAME to `?`, a missing argument sets it to \
        `:`, and `OPTARG` holds the option letter.",
    options: &[],
    operands: &[
        (
            "optstring",
            "The option letters, each followed by `:` if it \
            takes an argument.",
        ),
        ("name", "The variable that gets each option."),
        (
            "arg",
            "The words to parse instead of the positional \
            parameters.",
        ),
    ],
    exit_status: "0 while an option was found, 1 at the end of the \
        options (the first operand, or `--`). 2 for a usage error.",
};

const HASH: Topic = Topic {
    name: "hash",
    synopsis: "hash [-lr] [-p pathname] [-dt] [name ...]",
    summary: "Remember or forget where commands are found.",
    description: "The shell remembers where it found each program in \
        `PATH`, and how many times it ran it. `hash NAME` looks NAME up \
        now and remembers it; with no operand, prints the table.\n\n\
        Assigning or unsetting `PATH` empties the table. In POSIX mode or \
        with `shopt -s checkhash`, a cached command that is no longer \
        executable triggers a new search.",
    options: &[
        ("-r", "Forget everything."),
        ("-d", "Forget each NAME."),
        (
            "-p PATH",
            "Remember PATH as the place of NAME, without \
            looking.",
        ),
        ("-t", "Print where each NAME is remembered to be."),
        ("-l", "Print the table as `hash -p` commands."),
    ],
    operands: &[("name", "A command name.")],
    exit_status: "0, or 1 if a NAME cannot be found or is not in the \
        table. 2 for an invalid option.",
};

const HELP_TOPIC: Topic = Topic {
    name: "help",
    synopsis: "help [-dms] [pattern ...]",
    summary: "Describe the builtins.",
    description: "Prints the description of each builtin whose name \
        matches PATTERN, a glob pattern (`help 'c*'`). With no PATTERN, \
        lists all builtins with a summary of each.",
    options: &[
        ("-d", "Print only a one-line summary of each."),
        ("-m", "Print the description as a manual page, in sections."),
        ("-s", "Print only the usage line of each."),
    ],
    operands: &[("pattern", "A builtin name, or a pattern.")],
    exit_status: "0, or 1 if some PATTERN matches nothing. 2 for an \
        invalid option.",
};

const HISTORY: Topic = Topic {
    name: "history",
    synopsis: "history [-c] [-d offset] [n] or history -anrw [filename] or history -ps arg [arg...]",
    summary: "Show or change the command history.",
    description: "With no option, prints the history list, each entry \
        with its number, an entry changed since it was recorded marked \
        with `*`. With N, only the last N. When `HISTTIMEFORMAT` is set, \
        each entry shows its time, formatted as `strftime` does.\n\n\
        The file options use FILENAME, or `HISTFILE` when there is none; \
        with neither, they do nothing.",
    options: &[
        ("-c", "Empty the list."),
        (
            "-d OFFSET",
            "Delete entry OFFSET; a negative OFFSET counts back \
            from the end. `START-END` deletes a range.",
        ),
        ("-a", "Append the entries of this session to the file."),
        ("-n", "Read the entries of the file that were not read yet."),
        ("-r", "Read the file and append its entries to the list."),
        ("-w", "Write the whole list to the file."),
        (
            "-p",
            "Expand each ARG as history expansion would, print the \
            result, and record nothing.",
        ),
        ("-s", "Add the ARGs to the list as one entry."),
    ],
    operands: &[
        ("n", "How many entries to print."),
        ("filename", "The history file for `-anrw`."),
        ("arg", "The words for `-p` and `-s`."),
    ],
    exit_status: "0, or 1 when an entry is out of range, a file cannot \
        be read or written, or an expansion fails. 2 for a usage error.",
};

const JOBS: Topic = Topic {
    name: "jobs",
    synopsis: "jobs [-lnprs] [jobspec ...] or jobs -x command [args]",
    summary: "List the jobs.",
    description: "Prints each job (or each JOBSPEC) with its number, its \
        state and its command. The current job is marked `+`, the \
        previous one `-`. Jobs that ended are reported once, then \
        forgotten.",
    options: &[
        ("-l", "Show the process ids too."),
        ("-p", "Show only the process id of each job's leader."),
        (
            "-n",
            "Show only the jobs whose state changed since last \
            reported.",
        ),
        ("-r", "Show only the running jobs."),
        ("-s", "Show only the stopped jobs."),
        (
            "-x",
            "Run COMMAND with ARGS, each job spec among them replaced \
            by the process group id of that job.",
        ),
    ],
    operands: &[("jobspec", "A job, in the forms `bg` takes.")],
    exit_status: "0, or 1 if a JOBSPEC cannot be found. 2 for an invalid \
        option. With `-x`, that of COMMAND.",
};

const KILL: Topic = Topic {
    name: "kill",
    synopsis: "kill [-s sigspec | -n signum | -sigspec] pid | jobspec ... or kill -l [sigspec]",
    summary: "Send a signal to processes or jobs.",
    description: "Sends a signal, `SIGTERM` by default, to each process \
        or job. A negative PID names a process group. Being a builtin, \
        `kill` works on job specs, and works even when no more processes \
        can be started.\n\n\
        A signal is named with or without `SIG`, in any case (`INT`, \
        `sigint`), or by its number.",
    options: &[
        ("-s SIG", "Send signal SIG."),
        ("-n NUM", "Send signal number NUM."),
        ("-SIG", "Send signal SIG (`-9`, `-HUP`)."),
        (
            "-l",
            "List the signal names. With operands, translate each: a \
            number to a name, a name to a number. A status above 128 \
            gives the signal that caused it.",
        ),
        ("-L", "Same as `-l`."),
    ],
    operands: &[
        ("pid", "A process id, or a negative process group id."),
        ("jobspec", "A job, in the forms `bg` takes."),
    ],
    exit_status: "0 if the signal was sent to at least one target; 1 if \
        not, or for an unknown signal. 2 for a usage error.",
};

const LET: Topic = Topic {
    name: "let",
    synopsis: "let arg [arg ...]",
    summary: "Do integer arithmetic, mostly on variables.",
    description: "Evaluates each ARG as an arithmetic expression, as \
        `$(( ))` does, for its effect: `let 'n += 1'`. Quote expressions \
        that contain spaces or characters special to the shell. \
        `(( expr ))` is the same as `let 'expr'`.\n\n\
        Numbers are integers; `0x` starts hexadecimal, a leading 0 octal, \
        and `BASE#DIGITS` any base from 2 to 64. Variables can be used \
        without `$`. The operators are those of C: arithmetic, \
        comparison, logic, bitwise, assignment, `++`, `--`, `?:` and the \
        comma, plus `**` for powers.",
    options: &[],
    operands: &[("arg", "An expression.")],
    exit_status: "0 if the last expression is not zero, 1 if it is zero \
        or an expression is invalid.",
};

const LOCAL: Topic = Topic {
    name: "local",
    synopsis: "local [option] name[=value] ...",
    summary: "Create variables local to a function.",
    description: "Makes each NAME a variable of the running function: \
        it is visible in the function and the functions it calls, and \
        the outer value comes back when the function returns. It takes \
        the options of `declare`, except `-g`.\n\n\
        `local -` saves the `set` options; they are put back when the \
        function returns.",
    options: DECLARE_OPTIONS,
    operands: &[
        ("name[=value]", "A variable, and its value."),
        ("-", "Save the shell options."),
    ],
    exit_status: "0, or 1 outside a function or when an assignment \
        fails. 2 for an invalid option.",
};

const LOGOUT: Topic = Topic {
    name: "logout",
    synopsis: "logout [n]",
    summary: "Exit, for login shells only.",
    description: "Ends the shell the way `exit` does, but only when it \
        is a login shell; anywhere else it prints an error and the shell \
        goes on.",
    options: &[],
    operands: &[("n", "The exit status.")],
    exit_status: "N when the shell exits; 1 if it is not a login shell.",
};

const MAPFILE_OPTIONS: &[(&str, &str)] = &[
    (
        "-d DELIM",
        "End lines with the first character of DELIM instead of \
        a newline; with an empty DELIM, a NUL byte.",
    ),
    ("-n COUNT", "Read at most COUNT lines; 0 means all."),
    (
        "-O ORIGIN",
        "Store from index ORIGIN, and do not empty the array \
        first.",
    ),
    ("-s COUNT", "Skip the first COUNT lines."),
    ("-t", "Remove the delimiter from the end of each line."),
    (
        "-u FD",
        "Read from descriptor FD instead of standard input.",
    ),
    (
        "-C CALLBACK",
        "Every QUANTUM lines, run CALLBACK with the index of \
        the next element and the line as arguments.",
    ),
    (
        "-c QUANTUM",
        "How often CALLBACK runs (default 5000 lines).",
    ),
];

const MAPFILE_DESCRIPTION: &str = "Reads lines from standard input into \
    the indexed array ARRAY (`MAPFILE` by default), one element per line, \
    each with its newline unless `-t` is given. The array is emptied \
    first.";

const MAPFILE_EXIT: &str = "0, or 1 if ARRAY is read-only or not an \
    indexed array, an option value is invalid or FD is not open. 2 for an \
    invalid option.";

const MAPFILE: Topic = Topic {
    name: "mapfile",
    synopsis: "mapfile [-d delim] [-n count] [-O origin] [-s count] [-t] [-u fd] [-C callback] [-c quantum] [array]",
    summary: "Read lines into an array.",
    description: MAPFILE_DESCRIPTION,
    options: MAPFILE_OPTIONS,
    operands: &[("array", "The array to fill.")],
    exit_status: MAPFILE_EXIT,
};

const POPD: Topic = Topic {
    name: "popd",
    synopsis: "popd [-n] [+N | -N]",
    summary: "Take a directory off the directory stack.",
    description: "Removes the top of the directory stack and changes to \
        the directory under it, then prints the stack as `dirs` does. \
        With `+N` or `-N`, removes that entry instead, and does not \
        change directory unless it is the top one.",
    options: &[("-n", "Remove the entry, but do not change directory.")],
    operands: &[
        ("+N", "Entry N, counting from 0 at the left of `dirs`."),
        ("-N", "Entry N, counting from 0 at the right."),
    ],
    exit_status: "0, or 1 if the stack is empty, N is out of range or \
        the directory cannot be entered. 2 for an invalid argument.",
};

const PRINTF: Topic = Topic {
    name: "printf",
    synopsis: "printf [-v var] format [arguments]",
    summary: "Print the arguments under the control of a format.",
    description: "Prints FORMAT, replacing each conversion (`%` and a \
        letter) with the next argument, formatted, and each escape \
        (`\\n`, `\\t`, `\\0NNN`, `\\xHH`...) with its character. When \
        arguments remain after the end of FORMAT, it is used again; a \
        conversion without an argument gets an empty string or zero.\n\n\
        The conversions are those of C (`%d %i %o %u %x %X %f %e %g %a \
        %c %s` and their capital forms, with flags, width and \
        precision, `*` taking them from an argument), and:\n\n\
        | %b     the argument, with its backslash escapes replaced\n\
        | %n     store the byte count for this format pass in the named variable\n\
        | %lc    a wide character (also %C)\n\
        | %ls    a wide string (also %S)\n\
        | %q     the argument quoted so the shell reads it back as it is\n\
        | %Q     the same, the precision applied before quoting\n\
        | %(F)T  the time given as seconds (-1: now, -2: shell start),\n\
        |        formatted with strftime format F\n\
        | %%     a percent sign\n\n\
        A numeric argument may be a C constant (`0x1F`, `017`), or a \
        quote followed by a character, which gives the character's code.",
    options: &[(
        "-v VAR",
        "Store the output in a variable or array element, such as `a[0]`.",
    )],
    operands: &[
        ("format", "The format."),
        ("arguments", "The values to format."),
    ],
    exit_status: "0, or 1 if an argument is not a valid number (it is \
        still printed, as far as it goes), writing fails or VAR cannot be \
        set. 2 for a usage error.",
};

const PUSHD: Topic = Topic {
    name: "pushd",
    synopsis: "pushd [-n] [+N | -N | dir]",
    summary: "Change directory, saving the current one on the directory stack.",
    description: "Pushes the current directory on the stack and changes \
        to DIR, then prints the stack as `dirs` does. With no operand, \
        swaps the top two entries. With `+N` or `-N`, turns the stack so \
        that entry N is on top, and changes to it.",
    options: &[("-n", "Change the stack, not the current directory.")],
    operands: &[
        ("dir", "The new directory."),
        ("+N", "Entry N, counting from 0 at the left of `dirs`."),
        ("-N", "Entry N, counting from 0 at the right."),
    ],
    exit_status: "0, or 1 if the directory cannot be entered, there is \
        no other directory to swap with, or N is out of range. 2 for an \
        invalid argument.",
};

const PWD: Topic = Topic {
    name: "pwd",
    synopsis: "pwd [-LP]",
    summary: "Print the current directory.",
    description: "Prints the full path of the current directory.",
    options: &[
        (
            "-L",
            "Print `PWD`, which may go through symbolic links, if it \
            still names the current directory (the default).",
        ),
        (
            "-P",
            "Print the physical path, with no symbolic links. The \
            default when `set -o physical` is on.",
        ),
    ],
    operands: &[],
    exit_status: "0, or 1 if the directory cannot be found or writing \
        fails. 2 for an invalid option.",
};

const READ: Topic = Topic {
    name: "read",
    synopsis: "read [-ers] [-a array] [-d delim] [-i text] [-n nchars] [-N nchars] [-p prompt] [-t timeout] [-u fd] [name ...]",
    summary: "Read a line and split it into variables.",
    description: "Reads one line from standard input and splits it into \
        words at the characters of `IFS`. The first word goes to the \
        first NAME, the second to the second, and the last NAME gets the \
        rest of the line. With no NAME, the whole line goes to `REPLY`.\n\n\
        A backslash quotes the next character and joins a line ending in \
        it to the next one, unless `-r` is given.",
    options: &[
        ("-r", "Keep backslashes as they are."),
        (
            "-a ARRAY",
            "Put the words in the indexed array ARRAY, from \
            index 0.",
        ),
        (
            "-d DELIM",
            "End the line at the first character of DELIM \
            instead of a newline; with an empty DELIM, at a NUL byte.",
        ),
        ("-e", "On a terminal, read the line with the line editor."),
        ("-i TEXT", "With `-e`: start the line with TEXT."),
        (
            "-n COUNT",
            "Stop after COUNT characters, or at the \
            delimiter.",
        ),
        (
            "-N COUNT",
            "Read exactly COUNT characters, ignoring the \
            delimiter; they all go to the first NAME, unsplit.",
        ),
        (
            "-p PROMPT",
            "On a terminal, print PROMPT on standard error \
            first.",
        ),
        ("-s", "On a terminal, do not echo what is typed."),
        (
            "-t SECONDS",
            "Give up after SECONDS (a fraction is allowed). \
            With 0, only tell whether input is waiting.",
        ),
        ("-u FD", "Read from descriptor FD."),
    ],
    operands: &[(
        "name",
        "A variable or array element. Quote subscripts, as in `read 'a[0]'`, to avoid pathname expansion.",
    )],
    exit_status: "0, or 1 at end of file, a status above 128 when the \
        time runs out, 1 if a variable cannot be set or an option value \
        is invalid. 2 for a usage error.",
};

const READARRAY: Topic = Topic {
    name: "readarray",
    synopsis: "readarray [-d delim] [-n count] [-O origin] [-s count] [-t] [-u fd] [-C callback] [-c quantum] [array]",
    summary: "Read lines into an array (another name of mapfile).",
    description: MAPFILE_DESCRIPTION,
    options: MAPFILE_OPTIONS,
    operands: &[("array", "The array to fill.")],
    exit_status: MAPFILE_EXIT,
};

const READONLY: Topic = Topic {
    name: "readonly",
    synopsis: "readonly [-aAf] [name[=value] ...] or readonly -p",
    summary: "Make variables or functions read-only.",
    description: "Marks each NAME read-only, after assigning VALUE if \
        given: it can no longer be assigned or unset, for the rest of \
        the shell's life. With no NAME, or with `-p`, lists the read-only \
        variables as commands.",
    options: &[
        ("-a", "Each NAME is an indexed array."),
        ("-A", "Each NAME is an associative array."),
        ("-f", "Each NAME is a function."),
        (
            "-p",
            "List the read-only variables (or functions with `-f`).",
        ),
    ],
    operands: &[("name[=value]", "A variable, and its value.")],
    exit_status: "0, or 1 if a NAME is not valid or already read-only \
        with a new value. 2 for an invalid option.",
};

const RETURN: Topic = Topic {
    name: "return",
    synopsis: "return [n]",
    summary: "Leave a function or a sourced file.",
    description: "Ends the running function, or the file run by `.` or \
        `source`, with status N. A `RETURN` trap runs before the caller \
        goes on.",
    options: &[],
    operands: &[(
        "n",
        "The status, taken modulo 256; by default that of \
        the last command.",
    )],
    exit_status: "N. 2 if N is not a number, or outside a function or \
        sourced file (where `return` does nothing else).",
};

const SET: Topic = Topic {
    name: "set",
    synopsis: "set [-abefhkmnptuvxBCEHPT] [-o option-name] [--] [-] [arg ...]",
    summary: "Set the shell options or the positional parameters.",
    description: "With no argument, prints every variable and its value, \
        in a form the shell can read back.\n\n\
        Otherwise, `-X` turns option X on and `+X` turns it off; each also \
        has a long name used with `-o NAME` and `+o NAME`. `-o` alone \
        lists the options and their state; `+o` alone lists them as `set` \
        commands. `$-` holds the letters of the options that are on.\n\n\
        The words after the options become the positional parameters \
        `$1`, `$2`... `set --` with nothing after it empties them.",
    options: &[
        ("-a", "allexport: export every variable that gets assigned."),
        (
            "-b",
            "notify: report ended background jobs at once, not at the \
            next prompt.",
        ),
        (
            "-e",
            "errexit: exit when a command fails, except where its \
            status is tested (`if`, `&&`, `||`, `!`...).",
        ),
        ("-f", "noglob: no file name expansion."),
        (
            "-h",
            "hashall: remember where commands are found (on by \
            default).",
        ),
        (
            "-k",
            "keyword: assignments anywhere in a command line go to the \
            command's environment.",
        ),
        (
            "-m",
            "monitor: job control (on by default in interactive \
            shells).",
        ),
        (
            "-n",
            "noexec: read commands without running them (ignored in \
            interactive shells).",
        ),
        (
            "-p",
            "privileged: do not read startup files from the \
            environment.",
        ),
        ("-r", "Restricted mode, for good: it cannot be turned off."),
        ("-t", "onecmd: exit after one command."),
        ("-u", "nounset: expanding an unset variable is an error."),
        (
            "-v",
            "verbose: echo each line of input to standard error when \
            the shell reads it.",
        ),
        (
            "-x",
            "xtrace: print each command, expanded, before running \
            it, after the prompt `PS4`.",
        ),
        ("-B", "braceexpand: brace expansion (on by default)."),
        ("-C", "noclobber: `>` does not overwrite files; `>|` does."),
        (
            "-E",
            "errtrace: functions, command substitutions and subshells \
            inherit the `ERR` trap.",
        ),
        (
            "-H",
            "histexpand: `!` history expansion (on by default in \
            interactive shells).",
        ),
        ("-P", "physical: `cd` and `pwd` resolve symbolic links."),
        (
            "-T",
            "functrace: functions, command substitutions and \
            subshells inherit the `DEBUG` and `RETURN` traps.",
        ),
        ("-o emacs", "Edit lines with emacs-style keys."),
        ("-o vi", "Edit lines with vi-style keys."),
        ("-o history", "Keep the command history."),
        (
            "-o ignoreeof",
            "Do not exit on end of file in an interactive \
            shell (as `IGNOREEOF=10`).",
        ),
        (
            "-o interactive-comments",
            "Allow `#` comments in interactive \
            commands (on by default).",
        ),
        (
            "-o pipefail",
            "A pipeline's status is that of the last command \
            in it that failed, rather than of its last command.",
        ),
        (
            "-o posix",
            "Follow POSIX where the default behaviour differs \
            from it.",
        ),
        (
            "--",
            "End the options; the remaining words, even none, become \
            the positional parameters.",
        ),
        ("-", "End the options, and turn off `-x` and `-v`."),
    ],
    operands: &[("arg", "The new positional parameters.")],
    exit_status: "0, or 2 for an invalid option. 1 when `+r` is tried.",
};

const SHIFT: Topic = Topic {
    name: "shift",
    synopsis: "shift [n]",
    summary: "Drop the first positional parameters.",
    description: "Removes the first N positional parameters: `$N+1` \
        becomes `$1`, and `$#` goes down by N.",
    options: &[],
    operands: &[("n", "How many to drop (default 1).")],
    exit_status: "0, or 1 if N is negative or larger than `$#` (nothing \
        is shifted then).",
};

const SHOPT: Topic = Topic {
    name: "shopt",
    synopsis: "shopt [-pqsu] [-o] [optname ...]",
    summary: "Set or show the shell's optional behaviours.",
    description: "Turns the named shell options on (`-s`) or off \
        (`-u`), or shows them. With no OPTNAME, works on all of them. \
        These are a different set from the `set -o` options, which `-o` \
        selects instead. Among them: `extglob` (extended patterns), \
        `nullglob` and `failglob` (patterns that match nothing), \
        `dotglob`, `globstar` (`**`), `nocaseglob`, `nocasematch`, \
        `expand_aliases`, `lastpipe`, `inherit_errexit`, `histappend`, \
        `checkwinsize`. `array_expand_once` and `assoc_expand_once` name \
        the same option. It suppresses repeated expansion of array \
        subscripts. `compgen -A shopt` lists all options.",
    options: &[
        ("-s", "Turn each OPTNAME on; alone, list those that are on."),
        (
            "-u",
            "Turn each OPTNAME off; alone, list those that are off.",
        ),
        ("-p", "Print the options as `shopt` commands."),
        ("-q", "Print nothing; only the exit status tells."),
        ("-o", "Work on the `set -o` options instead."),
    ],
    operands: &[("optname", "An option name.")],
    exit_status: "When showing: 0 if every OPTNAME is on, 1 if not. \
        When setting: 0, or 1 for an unknown name. 2 for an invalid \
        option.",
};

const SOURCE: Topic = Topic {
    name: "source",
    synopsis: "source [-p path] filename [arguments]",
    summary: "Run the commands of a file in the current shell (same as `.`).",
    description: DOT.description,
    options: DOT.options,
    operands: DOT.operands,
    exit_status: DOT.exit_status,
};

const SUSPEND: Topic = Topic {
    name: "suspend",
    synopsis: "suspend [-f]",
    summary: "Stop the shell until it gets SIGCONT.",
    description: "Stops the shell itself, as if it got `SIGSTOP`, until \
        something (the parent shell's `fg`) continues it. A login shell, \
        or one without job control, refuses unless `-f` is given.",
    options: &[(
        "-f",
        "Stop even a login shell or one without job \
        control.",
    )],
    operands: &[],
    exit_status: "0 once continued, 1 if the shell refuses. 2 for an \
        invalid option.",
};

const TEST: Topic = Topic {
    name: "test",
    synopsis: "test [expr]",
    summary: "Check a condition on strings, numbers or files.",
    description: TEST_DESCRIPTION,
    options: &[],
    operands: TEST_OPERANDS,
    exit_status: TEST_EXIT,
};

const TIME: Topic = Topic {
    name: "time",
    synopsis: "time [-p] pipeline",
    summary: "Run a pipeline and report how long it took.",
    description: "Runs PIPELINE, then prints on standard error the \
        elapsed real time, and the user and system CPU time the shell and \
        its children used for it. `time` is a keyword, not a builtin: it \
        times the whole pipeline, and redirections after it apply to the \
        pipeline, not to the report.\n\n\
        The layout of the report comes from `TIMEFORMAT` when it is set. \
        Alone, `time` reports the shell's own times so far.",
    options: &[(
        "-p",
        "Use the POSIX layout: `real`, `user` and `sys` \
        in seconds.",
    )],
    operands: &[("pipeline", "The commands to time.")],
    exit_status: "That of PIPELINE.",
};

const TIMES: Topic = Topic {
    name: "times",
    synopsis: "times",
    summary: "Print the CPU time the shell and its children used.",
    description: "Prints two lines: the user and system CPU time of the \
        shell, then the user and system time of the children it waited \
        for.",
    options: &[],
    operands: &[],
    exit_status: "0, or 1 if writing fails. 2 for an option.",
};

const TRAP: Topic = Topic {
    name: "trap",
    synopsis: "trap [-lp] [[action] signal_spec ...]",
    summary: "Run commands when the shell gets a signal or other events.",
    description: "Sets ACTION as what the shell runs when it gets each \
        SIGNAL_SPEC. ACTION is a string of commands, run as `eval` would. \
        An empty ACTION makes the shell (and its children) ignore the \
        signal; `-` puts the default back. When the first operand is a \
        signal number, every operand is a signal to reset.\n\n\
        Besides signals, SIGNAL_SPEC can be `EXIT` (or 0: when the shell \
        exits), `ERR` (when a command fails, as for `set -e`), `DEBUG` \
        (before each simple command) or `RETURN` (when a function or \
        sourced file returns). While the action runs, `BASH_TRAPSIG` \
        holds the signal or event number. The previous value is restored \
        on return.\n\n\
        With no operand, prints the traps that are set as `trap` \
        commands.",
    options: &[
        ("-l", "List the signal names and numbers."),
        (
            "-p",
            "Print the trap of each SIGNAL_SPEC (or all) as a `trap` \
            command.",
        ),
        ("-P", "Print only the action of each SIGNAL_SPEC."),
    ],
    operands: &[
        (
            "action",
            "The commands to run, `''` to ignore, `-` to \
            reset.",
        ),
        (
            "signal_spec",
            "A signal name (with or without `SIG`) or \
            number, or one of the names above.",
        ),
    ],
    exit_status: "0, or 1 for an unknown signal. 2 for a usage error.",
};

const TRUE: Topic = Topic {
    name: "true",
    synopsis: "true",
    summary: "Succeed, doing nothing.",
    description: "Does nothing, and succeeds. Arguments are ignored.",
    options: &[],
    operands: &[],
    exit_status: "Always 0.",
};

const TYPE: Topic = Topic {
    name: "type",
    synopsis: "type [-afptP] name [name ...]",
    summary: "Tell what each name would run as a command.",
    description: "For each NAME, tells whether it is an alias, a keyword, \
        a function, a builtin or a program (with its path), in that order \
        of precedence.",
    options: &[
        ("-a", "Show every match, not only the one that would run."),
        ("-f", "Do not look at functions."),
        (
            "-p",
            "Print the path NAME would run from, or nothing if it is \
            not a program.",
        ),
        (
            "-P",
            "Print the path of NAME in `PATH`, even if it is also an \
            alias, function or builtin.",
        ),
        (
            "-t",
            "Print one word: `alias`, `keyword`, `function`, \
            `builtin` or `file`.",
        ),
    ],
    operands: &[("name", "A command name.")],
    exit_status: "0 if every NAME was found, 1 if not. 2 for an invalid \
        option.",
};

const TYPESET: Topic = Topic {
    name: "typeset",
    synopsis: "typeset [-aAfFgiIlnrtux] name[=value] ... or typeset -p [-aAfFilnrtux] [name ...]",
    summary: "Set variables and their attributes (another name of declare).",
    description: DECLARE_DESCRIPTION,
    options: DECLARE_OPTIONS,
    operands: &[("name[=value]", "A variable to declare, and its value.")],
    exit_status: DECLARE_EXIT,
};

const ULIMIT: Topic = Topic {
    name: "ulimit",
    synopsis: "ulimit [-SHabcdefiklmnpqrstuvxPRT] [limit]",
    summary: "Show or set the resource limits of the shell and its children.",
    description: "Shows, or sets to LIMIT, the limit on the resource each \
        option names; with no resource option, the size of files (`-f`). \
        LIMIT is a number in the unit shown by `ulimit -a`, or \
        `unlimited`, `soft` or `hard` (the current soft or hard limit).\n\n\
        Without `-S` or `-H`, setting changes both limits and showing \
        shows the soft one. Only the superuser can raise a hard limit.",
    options: &[
        (
            "-S",
            "The soft limit, which the process may raise up to the \
            hard one.",
        ),
        ("-H", "The hard limit."),
        ("-a", "Show every limit."),
        ("-c", "Core file size, in 512-byte blocks."),
        ("-d", "Data segment size, in kilobytes."),
        ("-e", "Highest scheduling priority (nice)."),
        ("-f", "Size of files written, in 512-byte blocks."),
        ("-i", "Pending signals."),
        ("-l", "Locked memory, in kilobytes."),
        ("-m", "Resident memory, in kilobytes."),
        ("-n", "Open file descriptors."),
        ("-p", "Pipe size, in 512-byte blocks (show only)."),
        ("-q", "Bytes in POSIX message queues."),
        ("-r", "Highest real-time priority."),
        ("-R", "Real-time CPU time before blocking, in microseconds."),
        ("-s", "Stack size, in kilobytes."),
        ("-t", "CPU time, in seconds."),
        ("-u", "Processes of the user."),
        ("-v", "Virtual memory, in kilobytes."),
        ("-x", "File locks."),
    ],
    operands: &[("limit", "The new limit.")],
    exit_status: "0, or 1 if a limit cannot be read or set, or LIMIT is \
        not valid. 2 for an invalid option.",
};

const UMASK: Topic = Topic {
    name: "umask",
    synopsis: "umask [-p] [-S] [mode]",
    summary: "Show or set the file creation mask.",
    description: "The mask holds the permission bits that new files and \
        directories do not get. With MODE, sets it; otherwise prints it, \
        in octal.\n\n\
        MODE is an octal number (`022`) or a symbolic mode as `chmod` \
        takes (`u=rwx,g=rx,o=`), which tells the permissions to allow.",
    options: &[
        (
            "-S",
            "Print the mask as the permissions it allows \
            (`u=rwx,g=rx,o=rx`).",
        ),
        ("-p", "Print it as a `umask` command."),
    ],
    operands: &[("mode", "The new mask.")],
    exit_status: "0, or 1 if MODE is not valid. 2 for an invalid option.",
};

const UNALIAS: Topic = Topic {
    name: "unalias",
    synopsis: "unalias [-a] name [name ...]",
    summary: "Remove aliases.",
    description: "Removes each alias NAME.",
    options: &[("-a", "Remove every alias.")],
    operands: &[("name", "An alias.")],
    exit_status: "0, or 1 if a NAME is not an alias. 2 for a usage \
        error.",
};

const UNSET: Topic = Topic {
    name: "unset",
    synopsis: "unset [-f] [-v] [-n] [name ...]",
    summary: "Remove variables or functions.",
    description: "Removes each variable NAME; `NAME[KEY]` removes one \
        element of an array. Without options, when there is no variable \
        NAME, removes the function NAME instead. In a function, unsetting \
        a local variable uncovers the outer one.",
    options: &[
        ("-v", "Only variables."),
        ("-f", "Only functions."),
        (
            "-n",
            "When NAME is a name reference, remove the reference \
            itself rather than the variable it names.",
        ),
    ],
    operands: &[("name", "A variable, array element or function.")],
    exit_status: "0, or 1 if a NAME is read-only or not a valid name. 2 \
        for an invalid option.",
};

const WAIT: Topic = Topic {
    name: "wait",
    synopsis: "wait [-fn] [-p var] [id ...]",
    summary: "Wait for background jobs to end.",
    description: "Waits until each ID (a process id or a job spec) has \
        ended. After a process substitution, `wait \"$!\"` collects its \
        status even if it has already finished. With no ID, waits for all \
        background jobs. A signal that has a trap set interrupts the wait.",
    options: &[
        (
            "-n",
            "Wait for the first of the IDs (or of all jobs) to end.",
        ),
        (
            "-f",
            "With job control, wait until each ID has ended, not only \
            stopped.",
        ),
        (
            "-p VAR",
            "Put the process id or job spec of the one that \
            ended in VAR (useful with `-n`).",
        ),
    ],
    operands: &[("id", "A process id, or a job spec as `bg` takes.")],
    exit_status: "That of the last ID waited for; 127 if it is not a \
        child of the shell, or with `-n` when there is none. 0 when \
        waiting for all. Above 128 when a trapped signal interrupts.",
};

/// Every topic, in the order `help` lists them.
pub const TOPICS: &[Topic] = &[
    DOT, COLON, BRACKET, ALIAS, BG, BIND, BREAK, BUILTIN, CALLER, CD, COMMAND, COMPGEN, COMPLETE,
    COMPOPT, CONTINUE, DECLARE, DIRS, DISOWN, ECHO, ENABLE, EVAL, EXEC, EXIT, EXPORT, FALSE, FC,
    FG, GETOPTS, HASH, HELP_TOPIC, HISTORY, JOBS, KILL, LET, LOCAL, LOGOUT, MAPFILE, POPD, PRINTF,
    PUSHD, PWD, READ, READARRAY, READONLY, RETURN, SET, SHIFT, SHOPT, SOURCE, SUSPEND, TEST, TIME,
    TIMES, TRAP, TRUE, TYPE, TYPESET, ULIMIT, UMASK, UNALIAS, UNSET, WAIT,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_has_a_topic() {
        for n in crate::builtins::NAMES {
            assert!(find(n).is_some(), "no help for {n}");
        }
        for t in TOPICS {
            assert!(
                t.name == "time" || crate::builtins::NAMES.contains(&t.name),
                "{} is not a builtin",
                t.name
            );
        }
    }

    #[test]
    fn topics_in_order() {
        let names: Vec<_> = TOPICS.iter().map(|t| t.name).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
    }

    #[test]
    fn texts_are_filled_in() {
        for t in TOPICS {
            assert!(t.synopsis.starts_with(t.name), "{}", t.name);
            assert!(t.summary.ends_with('.'), "{}", t.name);
            assert!(!t.description.is_empty(), "{}", t.name);
            assert!(!t.exit_status.is_empty(), "{}", t.name);
        }
    }

    #[test]
    fn layout() {
        let t = find("pwd").unwrap();
        let p = page(t);
        assert!(p.starts_with("pwd: pwd [-LP]\n    Print the current directory.\n\n"));
        assert!(p.contains("\n    Options:\n      -L            Print `PWD`"));
        let m = manual(t);
        assert!(m.starts_with("NAME\n    pwd - Print the current directory.\n\nSYNOPSIS\n"));
        for t in TOPICS {
            for l in page(t).lines().chain(manual(t).lines()) {
                assert!(l.len() <= WIDTH || l.contains(t.synopsis), "{l}");
            }
        }
    }
}
