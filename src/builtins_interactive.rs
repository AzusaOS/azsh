//! Builtins of interactive use: `history`, `fc`, `complete`, `compgen`,
//! `compopt`.

use crate::edit::complete::{self, Action, CompOpts, CompSpec, Context};
use crate::edit::history::{self, Expanded};
use crate::edit::{self as ed};
use crate::shell::{Exec, Shell, lossy};
use crate::sys;

fn out(s: &[u8]) -> i32 {
    match sys::write_all(1, s) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

fn os(p: &[u8]) -> &std::ffi::OsStr {
    <std::ffi::OsStr as crate::shell::FromBytesCompat>::from_bytes_compat(p)
}

fn parse_i64(s: &[u8]) -> Option<i64> {
    std::str::from_utf8(s).ok()?.parse().ok()
}

/// `help` for the builtins of this module, as bash 5.3 has it: name,
/// synopsis, description, and the text after it.
pub const HELP: &[(&str, &str, &str, &str)] = &[
    (
        "bind",
        r#"bind [-lpsvPSVX] [-m keymap] [-f filename] [-q name] [-u name] [-r keyseq] [-x keyseq:shell-command] [keyseq:readline-function or readline-command]"#,
        r#"Set Readline key bindings and variables."#,
        r#"
Bind a key sequence to a Readline function or a macro, or set a
Readline variable.  The non-option argument syntax is equivalent to
that found in ~/.inputrc, but must be passed as a single argument:
e.g., bind '"\C-x\C-r": re-read-init-file'.

Options:
  -m  keymap         Use KEYMAP as the keymap for the duration of this
                     command.  Acceptable keymap names are emacs,
                     emacs-standard, emacs-meta, emacs-ctlx, vi, vi-move,
                     vi-command, and vi-insert.
  -l                 List names of functions.
  -P                 List function names and bindings.
  -p                 List functions and bindings in a form that can be
                     reused as input.
  -S                 List key sequences that invoke macros and their values
  -s                 List key sequences that invoke macros and their values
                     in a form that can be reused as input.
  -V                 List variable names and values
  -v                 List variable names and values in a form that can
                     be reused as input.
  -q  function-name  Query about which keys invoke the named function.
  -u  function-name  Unbind all keys which are bound to the named function.
  -r  keyseq         Remove the binding for KEYSEQ.
  -f  filename       Read key bindings from FILENAME.
  -x  keyseq:shell-command	Cause SHELL-COMMAND to be executed when
				KEYSEQ is entered.
  -X                 List key sequences bound with -x and associated commands
                     in a form that can be reused as input.

If arguments remain after option processing, the -p and -P options treat
them as readline command names and restrict output to those names.

Exit Status:
bind returns 0 unless an unrecognized option is given or an error occurs."#,
    ),
    (
        "history",
        r#"history [-c] [-d offset] [n] or history -anrw [filename] or history -ps arg [arg...]"#,
        r#"Display or manipulate the history list."#,
        r#"
Display the history list with line numbers, prefixing each modified
entry with a `*'.  An argument of N lists only the last N entries.

Options:
  -c	clear the history list by deleting all of the entries
  -d offset	delete the history entry at position OFFSET. Negative
		offsets count back from the end of the history list
  -d start-end	delete the history entries beginning at position START
		through position END.

  -a	append history lines from this session to the history file
  -n	read all history lines not already read from the history file
		and append them to the history list
  -r	read the history file and append the contents to the history
		list
  -w	write the current history to the history file

  -p	perform history expansion on each ARG and display the result
		without storing it in the history list
  -s	append the ARGs to the history list as a single entry

If FILENAME is given, it is used as the history file.  Otherwise,
if HISTFILE has a value, that is used. If FILENAME is not supplied
and HISTFILE is unset or null, the -a, -n, -r, and -w options have
no effect and return success.

The fc builtin also operates on the history list.

If the HISTTIMEFORMAT variable is set and not null, its value is used
as a format string for strftime(3) to print the time stamp associated
with each displayed history entry.  No time stamps are printed otherwise.

Exit Status:
Returns success unless an invalid option is given or an error occurs."#,
    ),
    (
        "fc",
        r#"fc [-e ename] [-lnr] [first] [last] or fc -s [pat=rep] [command]"#,
        r#"Display or execute commands from the history list."#,
        r#"
fc is used to list or edit and re-execute commands from the history list.
FIRST and LAST can be numbers specifying the range, or FIRST can be a
string, which means the most recent command beginning with that
string.

Options:
  -e ENAME	select which editor to use.  Default is FCEDIT, then EDITOR,
		then vi
  -l 	list lines instead of editing
  -n	omit line numbers when listing
  -r	reverse the order of the lines (newest listed first)

With the `fc -s [pat=rep ...] [command]' format, COMMAND is
re-executed after the substitution OLD=NEW is performed.

A useful alias to use with this is r='fc -s', so that typing `r cc'
runs the last command beginning with `cc' and typing `r' re-executes
the last command.

The history builtin also operates on the history list.

Exit Status:
Returns success or status of executed command; non-zero if an error occurs."#,
    ),
    (
        "complete",
        r#"complete [-abcdefgjksuv] [-pr] [-DEI] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [name ...]"#,
        r#"Specify how arguments are to be completed by Readline."#,
        r#"
For each NAME, specify how arguments are to be completed.  If no options
or NAMEs are supplied, display existing completion specifications in a way
that allows them to be reused as input.

Options:
  -p	print existing completion specifications in a reusable format
  -r	remove a completion specification for each NAME, or, if no
		NAMEs are supplied, all completion specifications
  -D	apply the completions and actions as the default for commands
		without any specific completion defined
  -E	apply the completions and actions to "empty" commands --
		completion attempted on a blank line
  -I	apply the completions and actions to the initial (usually the
		command) word

When completion is attempted, the actions are applied in the order the
uppercase-letter options are listed above. If multiple options are supplied,
the -D option takes precedence over -E, and both take precedence over -I.

Exit Status:
Returns success unless an invalid option is supplied or an error occurs."#,
    ),
    (
        "compgen",
        r#"compgen [-V varname] [-abcdefgjksuv] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [word]"#,
        r#"Display possible completions depending on the options."#,
        r#"
Intended to be used from within a shell function generating possible
completions.  If the optional WORD argument is present, generate matches
against WORD.

If the -V option is supplied, store the possible completions in the indexed
array VARNAME instead of printing them to the standard output.

Exit Status:
Returns success unless an invalid option is supplied or an error occurs."#,
    ),
    (
        "compopt",
        r#"compopt [-o|+o option] [-DEI] [name ...]"#,
        r#"Modify or display completion options."#,
        r#"
Modify the completion options for each NAME, or, if no NAMEs are supplied,
the completion currently being executed.  If no OPTIONs are given, print
the completion options for each NAME or the current completion specification.

Options:
	-o option	Set completion option OPTION for each NAME
	-D		Change options for the "default" command completion
	-E		Change options for the "empty" command completion
	-I		Change options for completion on the initial word

Using `+o' instead of `-o' turns off the specified option.

Arguments:

Each NAME refers to a command for which a completion specification must
have previously been defined using the `complete' builtin.  If no NAMEs
are supplied, compopt must be called by a function currently generating
completions, and the options for that currently-executing completion
generator are modified.

Exit Status:
Returns success unless an invalid option is supplied or NAME does not
have a completion specification defined."#,
    ),
];

const HISTORY_USAGE: &str = "history: usage: history [-c] [-d offset] [n] or history -anrw [filename] or history -ps arg [arg...]";
const FC_USAGE: &str =
    "fc: usage: fc [-e ename] [-lnr] [first] [last] or fc -s [pat=rep] [command]";

// ---- history ------------------------------------------------------------------

/// `history [n]`, `history -c`, `-d offset`, `-anrw [file]`, `-p args`,
/// `-s args`.
pub fn history(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut i = 1;
    let mut flags = Vec::new();
    let mut delete: Option<Vec<u8>> = None;
    while i < a.len() {
        let arg = &a[i];
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' {
            break;
        }
        for &c in &arg[1..] {
            match c {
                b'c' | b'a' | b'n' | b'r' | b'w' | b'p' | b's' => flags.push(c),
                b'd' => {
                    i += 1;
                    match a.get(i) {
                        Some(v) => delete = Some(v.clone()),
                        None => {
                            sh.error("history: -d: option requires an argument");
                            crate::builtins::usage(HISTORY_USAGE);
                            return Ok(2);
                        }
                    }
                }
                _ => {
                    sh.error(format!("history: -{}: invalid option", c as char));
                    crate::builtins::usage(HISTORY_USAGE);
                    return Ok(2);
                }
            }
        }
        i += 1;
    }
    let rest = &a[i.min(a.len())..];
    if flags.iter().filter(|f| b"anrw".contains(f)).count() > 1 {
        sh.error("history: cannot use more than one of -anrw");
        return Ok(1);
    }
    let h = &mut sh.edit.history;
    if flags.contains(&b'c') {
        h.clear();
        h.last_added = false;
        if !flags.contains(&b's') {
            return Ok(0);
        }
    }
    if let Some(d) = delete {
        return Ok(history_delete(sh, &d));
    }
    if flags.contains(&b's') {
        // The `history -s` line itself is replaced.
        let h = &mut sh.edit.history;
        if std::mem::take(&mut h.last_added) {
            h.pop();
        }
        let line = rest.join(&b' ');
        if !line.is_empty() {
            h.push(line, crate::tz::now());
        }
        return Ok(0);
    }
    if flags.contains(&b'p') {
        crate::edit::sync_histchars(sh);
        let mut st = sh.edit.hist_exp.clone();
        let mut status = 0;
        for arg in rest {
            match history::expand(arg, &sh.edit.history.entries, sh.edit.history.base, &mut st) {
                Ok(Expanded::Unchanged) => {
                    out(arg);
                    out(b"\n");
                }
                Ok(Expanded::Changed(l) | Expanded::Print(l)) => {
                    out(&l);
                    out(b"\n");
                }
                Err(_) => {
                    sh.error(format!("history: {}: history expansion failed", lossy(arg)));
                    status = 1;
                }
            }
        }
        sh.edit.hist_exp = st;
        return Ok(status);
    }
    if let Some(&f) = flags.iter().find(|f| b"anrw".contains(f)) {
        if let Some(file) = rest
            .first()
            .filter(|f| sh.opts.restricted && f.contains(&b'/'))
        {
            sh.error(format!("history: {}: restricted", lossy(file)));
            return Ok(1);
        }
        let file = match rest.first() {
            Some(f) => f.clone(),
            None => match ed::hist_file(sh) {
                Some(f) => f,
                None => return Ok(1),
            },
        };
        let r = match f {
            b'a' => ed::append_history(sh, &file),
            b'w' => ed::write_history(sh, &file),
            b'r' | b'n' => match std::fs::read(os(&file)) {
                Ok(data) => {
                    let mut extra = history::History::default();
                    extra.multiline_files = sh.edit.history.multiline_files;
                    let n = extra.read(&data, ed::stamps(sh));
                    sh.edit.history.multiline_files = extra.multiline_files;
                    let h = &mut sh.edit.history;
                    // `-n`: only the entries added to the file since this
                    // shell last read or wrote it.
                    let skip = if f == b'n' { h.file_lines.min(n) } else { 0 };
                    for (k, e) in extra.entries.into_iter().enumerate().skip(skip) {
                        h.push(e, extra.times.get(k).copied().unwrap_or(0));
                    }
                    if f == b'n' {
                        h.file_lines = n;
                    } else {
                        h.file_lines = h.file_lines.max(n);
                    }
                    if let Some(size) =
                        history::Filter::new(None, None, sh.vars.get(b"HISTSIZE")).size
                    {
                        sh.edit.history.trim(size);
                    }
                    Ok(())
                }
                Err(e) => Err(e),
            },
            _ => Ok(()),
        };
        // As bash: no message; a failed `-a` is not even an error.
        return Ok(match r {
            Ok(()) => 0,
            Err(_) if f == b'a' => 0,
            Err(_) => 1,
        });
    }
    if rest.len() > 1 {
        sh.error("history: too many arguments");
        return Ok(1);
    }
    let h = &sh.edit.history;
    let count = match rest.first() {
        Some(n) => match parse_i64(n) {
            Some(n) => n.unsigned_abs() as usize,
            _ => {
                sh.error(format!("history: {}: numeric argument required", lossy(n)));
                return Ok(2);
            }
        },
        None => h.entries.len(),
    };
    let start = h.entries.len().saturating_sub(count);
    let fmt = sh.vars.get(b"HISTTIMEFORMAT").map(<[u8]>::to_vec);
    let tz = sh.vars.get(b"TZ").map(<[u8]>::to_vec);
    let mut text = Vec::new();
    for (k, e) in h.entries.iter().enumerate().skip(start) {
        text.extend_from_slice(format!("{:5}  ", h.number(k)).as_bytes());
        if let Some(f) = &fmt {
            let t = h.time(k);
            if t == 0 {
                text.extend_from_slice(b"?? ");
            } else {
                let tm = crate::tz::localtime(t, tz.as_deref());
                text.extend_from_slice(&crate::tz::strftime(f, &tm));
            }
        }
        text.extend_from_slice(e);
        text.push(b'\n');
    }
    Ok(out(&text))
}

fn history_delete(sh: &mut Shell, spec: &[u8]) -> i32 {
    let h = &mut sh.edit.history;
    let len = h.entries.len() as i64;
    let base = h.base as i64;
    let erange = |sh: &Shell, s: &[u8]| {
        sh.error(format!(
            "history: {}: history position out of range",
            lossy(s)
        ));
        1
    };
    // An index from an operand, as bash: a negative one counts from the
    // end (and must stay at or above the base).
    let to_index = |s: &[u8], n: i64| -> Option<i64> {
        let i = if s.starts_with(b"-") && n < 0 {
            n + len
        } else if n > 0 {
            n - base
        } else {
            n
        };
        (0..len).contains(&i).then_some(i)
    };
    let dash = spec.iter().skip(1).position(|&c| c == b'-').map(|p| p + 1);
    if let Some(p) = dash {
        let (a, b) = (&spec[..p], &spec[p + 1..]);
        let (Some(lo), Some(hi)) = (parse_i64(a), parse_i64(b)) else {
            return erange(sh, spec);
        };
        let Some(lo) = to_index(a, lo) else {
            return erange(sh, a);
        };
        let Some(hi) = to_index(b, hi) else {
            return erange(sh, b);
        };
        if lo > hi {
            return 1;
        }
        let h = &mut sh.edit.history;
        for k in (lo..=hi).rev() {
            h.delete(k as usize);
        }
        return 0;
    }
    let Some(n) = parse_i64(spec) else {
        sh.error(format!("history: {}: invalid number", lossy(spec)));
        return 1;
    };
    let idx = if spec.starts_with(b"-") && n < 0 {
        let i = len + n;
        (i >= 0).then_some(i)
    } else {
        (n >= base && n < base + len).then_some(n - base)
    };
    match idx {
        Some(i) => {
            sh.edit.history.delete(i as usize);
            0
        }
        None => erange(sh, spec),
    }
}

// ---- fc -------------------------------------------------------------------------

/// What a `fc` operand names, as bash's `fc_gethnum`: a history
/// number, an offset from the end, or the start of a command. `last` is
/// the newest entry before the `fc` command; out of range, a number is
/// the oldest entry for the `first` operand and the newest for the
/// other. `Err(true)` when no command starts so; `Err(false)` when out
/// of range.
fn fc_find(
    h: &history::History,
    spec: &[u8],
    last: Option<usize>,
    first: bool,
    listing: bool,
) -> Result<usize, bool> {
    let Some(last) = last else {
        return Err(false);
    };
    let (neg, digits) = match spec.strip_prefix(b"-") {
        Some(r) => (true, r),
        None => (false, spec),
    };
    if digits.first().is_some_and(u8::is_ascii_digit) {
        let lead: Vec<u8> = digits
            .iter()
            .copied()
            .take_while(u8::is_ascii_digit)
            .collect();
        let n = parse_i64(&lead).unwrap_or(i64::MAX / 2);
        let n = if neg { -n } else { n };
        let last_i = last as i64;
        return if n < 0 {
            Ok((n + last_i + 1).max(0) as usize)
        } else if n == 0 {
            if !neg {
                Ok(last)
            } else if listing && last + 1 < h.entries.len() {
                Ok(last + 1)
            } else if listing {
                Ok(last)
            } else {
                Err(false)
            }
        } else {
            let n = n - h.base as i64;
            if n < 0 || n >= last_i {
                Ok(if first { 0 } else { last })
            } else {
                Ok(n as usize)
            }
        };
    }
    (0..=last)
        .rev()
        .find(|&i| h.entries[i].starts_with(spec))
        .ok_or(true)
}

/// `fc -l [-nr] [first [last]]`, `fc -s [old=new] [command]`,
/// `fc [-e editor] [-r] [first [last]]`.
pub fn fc(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let mut list = false;
    let mut numbers = true;
    let mut reverse = false;
    let mut redo = false;
    let mut editor: Option<Vec<u8>> = None;
    let mut i = 1;
    while i < a.len() {
        let arg = &a[i];
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' || parse_i64(arg).is_some() {
            break;
        }
        for &c in &arg[1..] {
            match c {
                b'l' => list = true,
                b'n' => numbers = false,
                b'r' => reverse = true,
                b's' => redo = true,
                b'e' => {
                    i += 1;
                    match a.get(i) {
                        Some(e) => editor = Some(e.clone()),
                        None => {
                            sh.error("fc: -e: option requires an argument");
                            crate::builtins::usage(FC_USAGE);
                            return Ok(2);
                        }
                    }
                }
                _ => {
                    sh.error(format!("fc: -{}: invalid option", c as char));
                    crate::builtins::usage(FC_USAGE);
                    return Ok(2);
                }
            }
        }
        i += 1;
    }
    let rest: Vec<Vec<u8>> = a[i.min(a.len())..].to_vec();
    // The `fc` command itself is the newest entry (when it was added):
    // it is not offered, and is replaced by what runs.
    let skip_self = sh.edit.history.last_added;
    let h = &sh.edit.history;
    let newest = h.entries.len().checked_sub(1 + usize::from(skip_self));
    if redo || editor.as_deref() == Some(b"-") {
        let mut subs = Vec::new();
        let mut cmd = None;
        for r in &rest {
            match r.iter().position(|&c| c == b'=') {
                Some(p) if cmd.is_none() => subs.push((r[..p].to_vec(), r[p + 1..].to_vec())),
                _ => cmd = Some(r.clone()),
            }
        }
        let idx = match &cmd {
            Some(c) => fc_find(h, c, newest, false, false),
            None => newest.ok_or(true),
        };
        let Ok(idx) = idx else {
            sh.error("fc: no command found");
            return Ok(1);
        };
        let mut line = h.entries[idx].clone();
        for (old, new) in subs {
            if old.is_empty() {
                continue;
            }
            let mut o = Vec::new();
            let mut k = 0;
            while k < line.len() {
                if line[k..].starts_with(&old) {
                    o.extend_from_slice(&new);
                    k += old.len();
                } else {
                    o.push(line[k]);
                    k += 1;
                }
            }
            line = o;
        }
        return Ok(fc_run(sh, &line, skip_self, true));
    }
    let Some(newest) = newest else {
        if list {
            return Ok(0);
        }
        sh.error("fc: history specification out of range");
        return Ok(1);
    };
    let found = |spec: &[u8], first: bool| fc_find(h, spec, Some(newest), first, list);
    let first = match rest.first() {
        Some(f) => found(f, true),
        None if list => Ok(newest.saturating_sub(15)),
        None => Ok(newest),
    };
    let last = match rest.get(1) {
        Some(l) => found(l, false),
        // `-0`: the `fc` command itself, alone.
        None if list => Ok(match first {
            Ok(f) if f > newest => f,
            _ => newest,
        }),
        None => first,
    };
    let (mut first, mut last) = match (first, last) {
        (Ok(f), Ok(l)) => (f, l),
        (Err(true), _) | (_, Err(true)) => {
            sh.error("fc: no command found");
            return Ok(1);
        }
        _ => {
            sh.error("fc: history specification out of range");
            return Ok(1);
        }
    };
    if first > last {
        std::mem::swap(&mut first, &mut last);
        reverse = !reverse;
    }
    let mut idxs: Vec<usize> = (first..=last).collect();
    if reverse {
        idxs.reverse();
    }
    if list {
        let mut text = Vec::new();
        for k in idxs {
            if numbers {
                text.extend_from_slice(format!("{}\t ", h.number(k)).as_bytes());
            } else {
                text.extend_from_slice(b"\t ");
            }
            text.extend_from_slice(&h.entries[k]);
            text.push(b'\n');
        }
        return Ok(out(&text));
    }
    let mut body = Vec::new();
    for k in idxs {
        body.extend_from_slice(&h.entries[k]);
        body.push(b'\n');
    }
    let Some(edited) = ed::edit_in_editor(sh, &body, editor.as_deref()) else {
        return Ok(1);
    };
    Ok(fc_run(sh, &edited, skip_self, false))
}

/// Shows and runs `text`, which takes the place of the `fc` command in
/// the history. `redo` (`fc -s`): shown with a newline, even after one
/// it ends in (a here-document's), as bash.
fn fc_run(sh: &mut Shell, text: &[u8], skip_self: bool, redo: bool) -> i32 {
    let _ = sys::write_all(2, text);
    if redo || !text.ends_with(b"\n") {
        let _ = sys::write_all(2, b"\n");
    }
    if skip_self {
        sh.edit.history.pop();
        ed::record(sh, text);
    }
    match sh.run_source(text) {
        Ok(n) => n,
        Err(crate::shell::Flow::Exit(n)) => {
            sh.status = n;
            n
        }
        Err(_) => sh.status,
    }
}

// ---- complete, compgen, compopt ---------------------------------------------------

const COMPLETE_USAGE: &str = "complete: usage: complete [-abcdefgjksuv] [-pr] [-DEI] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [name ...]";
const COMPGEN_USAGE: &str = "compgen: usage: compgen [-V varname] [-abcdefgjksuv] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [word]";
const COMPOPT_USAGE: &str = "compopt: usage: compopt [-o|+o option] [-DEI] [name ...]";

#[derive(Default)]
struct SpecArgs {
    spec: CompSpec,
    print: bool,
    remove: bool,
    default: bool,
    empty: bool,
    initial: bool,
    /// `compgen -V name`
    var: Option<Vec<u8>>,
    /// `compopt`: the options named, turned on (`-o`) or off (`+o`).
    changes: Vec<(Vec<u8>, bool)>,
    names: Vec<Vec<u8>>,
}

/// Parses `complete`/`compgen`/`compopt` options. `Err(status)` after
/// an error.
fn parse_spec(sh: &Shell, name: &str, a: &[Vec<u8>]) -> Result<SpecArgs, i32> {
    let mut r = SpecArgs::default();
    let mut i = 1;
    let usage_line = match name {
        "complete" => COMPLETE_USAGE,
        "compgen" => COMPGEN_USAGE,
        _ => COMPOPT_USAGE,
    };
    let usage = |sh: &Shell, msg: String| {
        sh.error(format!("{name}: {msg}"));
        crate::builtins::usage(usage_line);
        2
    };
    // The options each builtin takes.
    let (takes_arg, flags): (&[u8], &[u8]) = match name {
        "complete" => (b"oAGWFCXPS", b"abcdefgjksuvprDEI"),
        "compgen" => (b"oAGWFCXPSV", b"abcdefgjksuv"),
        _ => (b"o", b"DEI"),
    };
    while i < a.len() {
        let arg = &a[i];
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || (arg[0] != b'-' && arg[0] != b'+') {
            break;
        }
        let plus = arg[0] == b'+';
        let mut k = 1;
        while k < arg.len() {
            let c = arg[k];
            k += 1;
            if plus && c != b'o' {
                return Err(usage(sh, format!("+{}: invalid option", c as char)));
            }
            let val = if takes_arg.contains(&c) {
                let v = if k < arg.len() {
                    arg[k..].to_vec()
                } else {
                    i += 1;
                    match a.get(i) {
                        Some(v) => v.clone(),
                        None => {
                            return Err(usage(
                                sh,
                                format!("-{}: option requires an argument", c as char),
                            ));
                        }
                    }
                };
                k = arg.len();
                Some(v)
            } else if flags.contains(&c) {
                None
            } else {
                return Err(usage(sh, format!("-{}: invalid option", c as char)));
            };
            match c {
                b'p' => r.print = true,
                b'r' => r.remove = true,
                b'D' => r.default = true,
                b'E' => r.empty = true,
                b'I' => r.initial = true,
                b'o' => {
                    let v = val.unwrap_or_default();
                    if !r.spec.opts.set(&v, !plus) {
                        sh.error(format!("{name}: {}: invalid option name", lossy(&v)));
                        return Err(2);
                    }
                    r.changes.push((v, !plus));
                }
                b'A' => {
                    let v = val.unwrap_or_default();
                    match Action::from_name(&v) {
                        Some(act) => {
                            if !r.spec.actions.contains(&act) {
                                r.spec.actions.push(act);
                            }
                        }
                        None => {
                            sh.error(format!("{name}: {}: invalid action name", lossy(&v)));
                            return Err(2);
                        }
                    }
                }
                b'G' => r.spec.glob = val,
                b'W' => r.spec.wordlist = val,
                b'F' => r.spec.function = val,
                b'C' => r.spec.command = val,
                b'X' => r.spec.filter = val,
                b'P' => r.spec.prefix = val,
                b'S' => r.spec.suffix = val,
                b'V' => r.var = val,
                _ => {
                    if let Some(act) = Action::from_flag(c)
                        && !r.spec.actions.contains(&act)
                    {
                        r.spec.actions.push(act);
                    }
                }
            }
        }
        i += 1;
    }
    r.names = a[i.min(a.len())..].to_vec();
    Ok(r)
}

/// The key a `-D`, `-E` or `-I` spec is filed under (the first of them
/// given), if any.
fn special_key(r: &SpecArgs) -> Option<&'static [u8]> {
    if r.default {
        Some(complete::DEFAULT_KEY)
    } else if r.empty {
        Some(complete::EMPTY_KEY)
    } else if r.initial {
        Some(complete::INITIAL_KEY)
    } else {
        None
    }
}

/// The spec filed under `key` (a command name or a special key).
fn spec_mut<'a>(comp: &'a mut complete::CompState, key: &[u8]) -> Option<&'a mut CompSpec> {
    match key {
        complete::DEFAULT_KEY => comp.default.as_mut(),
        complete::EMPTY_KEY => comp.empty.as_mut(),
        complete::INITIAL_KEY => comp.initial.as_mut(),
        _ => comp.specs.get_mut(key),
    }
}

/// The `complete -p` line of the spec under `key`.
fn print_key(comp: &mut complete::CompState, key: &[u8]) -> Option<String> {
    let target = match key {
        complete::DEFAULT_KEY => "-D".to_string(),
        complete::EMPTY_KEY => "-E".to_string(),
        complete::INITIAL_KEY => "-I".to_string(),
        _ => shell_word(key),
    };
    spec_mut(comp, key).map(|s| s.print(&target))
}

/// `complete`: sets, prints (`-p`) or removes (`-r`) completion specs.
pub fn complete(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let r = match parse_spec(sh, "complete", a) {
        Ok(r) => r,
        Err(n) => return Ok(n),
    };
    let special = special_key(&r);
    let keys: Vec<Vec<u8>> = match special {
        Some(k) => vec![k.to_vec()],
        None => r.names.clone(),
    };
    let has_spec = r.spec != CompSpec::default();
    let mut status = 0;
    if r.remove {
        let comp = &mut sh.edit.comp;
        if keys.is_empty() {
            comp.specs.clear();
            comp.default = None;
            comp.empty = None;
            comp.initial = None;
            comp.order.clear();
            return Ok(0);
        }
        for k in &keys {
            let comp = &mut sh.edit.comp;
            let had = match k.as_slice() {
                complete::DEFAULT_KEY => comp.default.take().is_some(),
                complete::EMPTY_KEY => comp.empty.take().is_some(),
                complete::INITIAL_KEY => comp.initial.take().is_some(),
                _ => comp.specs.remove(k).is_some(),
            };
            comp.order.remove(k);
            if !had && comp.order.created() {
                sh.error(format!(
                    "complete: {}: no completion specification",
                    lossy(k)
                ));
                status = 1;
            }
        }
        return Ok(status);
    }
    if r.print || (!has_spec && r.names.is_empty() && special.is_none()) {
        let keys = if keys.is_empty() {
            sh.edit.comp.order.names()
        } else {
            keys
        };
        let mut text = String::new();
        for k in &keys {
            match print_key(&mut sh.edit.comp, k) {
                Some(line) => {
                    text.push_str(&line);
                    text.push('\n');
                }
                None if special.is_some() => {}
                None => {
                    out(text.as_bytes());
                    text.clear();
                    sh.error(format!(
                        "complete: {}: no completion specification",
                        lossy(k)
                    ));
                    status = 1;
                }
            }
        }
        out(text.as_bytes());
        return Ok(status);
    }
    if keys.is_empty() {
        crate::builtins::usage(COMPLETE_USAGE);
        return Ok(2);
    }
    let comp = &mut sh.edit.comp;
    for k in keys {
        comp.order.insert(&k);
        match k.as_slice() {
            complete::DEFAULT_KEY => comp.default = Some(r.spec.clone()),
            complete::EMPTY_KEY => comp.empty = Some(r.spec.clone()),
            complete::INITIAL_KEY => comp.initial = Some(r.spec.clone()),
            _ => {
                comp.specs.insert(k, r.spec.clone());
            }
        }
    }
    Ok(0)
}

fn shell_word(n: &[u8]) -> String {
    let s = lossy(n);
    if s.bytes()
        .all(|c| c.is_ascii_alphanumeric() || b"-_./+@%:,".contains(&c))
        && !s.is_empty()
    {
        s.into_owned()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// `compgen [options] [word]`: prints the completions of `word` (or
/// puts them in array `-V name`).
pub fn compgen(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let r = match parse_spec(sh, "compgen", a) {
        Ok(r) => r,
        Err(n) => return Ok(n),
    };
    if let Some(v) = &r.var
        && !crate::parser::is_name(v)
    {
        sh.error(format!("compgen: `{}': not a valid identifier", lossy(v)));
        return Ok(2);
    }
    let word = r.names.first().cloned().unwrap_or_default();
    let cx = Context {
        line: sh.vars.get(b"COMP_LINE").unwrap_or_default().to_vec(),
        word: word.clone(),
        kind: b'\t',
        ..Context::default()
    };
    let saved = sh.edit.comp.current.replace(r.spec.opts);
    let (mut matches, _) = complete::generate(sh, &r.spec, &cx);
    sh.edit.comp.current = saved;
    if matches.is_empty() {
        let o = r.spec.opts;
        if o.dirnames || o.default || o.bashdefault {
            let mut spec = CompSpec::default();
            spec.actions.push(if o.dirnames && !o.default {
                Action::Directory
            } else {
                Action::File
            });
            matches = complete::generate(sh, &spec, &cx).0;
        }
    }
    if let Some(v) = &r.var {
        let found = !matches.is_empty();
        if sh.vars.set_array(v, matches).is_err() {
            sh.error(format!("compgen: {}: readonly variable", lossy(v)));
            return Ok(1);
        }
        return Ok(if found { 0 } else { 1 });
    }
    if matches.is_empty() {
        return Ok(1);
    }
    let mut text = Vec::new();
    for m in matches {
        text.extend_from_slice(&m);
        text.push(b'\n');
    }
    Ok(out(&text))
}

/// `compopt [-o option] [+o option] [-DEI] [name ...]`.
pub fn compopt(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    let r = match parse_spec(sh, "compopt", a) {
        Ok(r) => r,
        Err(n) => return Ok(n),
    };
    let changes = r.changes.clone();
    let apply = |o: &mut CompOpts| {
        for (n, on) in &changes {
            o.set(n, *on);
        }
    };
    let show = |o: &CompOpts, name: &str| {
        let mut s = String::from("compopt");
        for n in CompOpts::all() {
            s.push_str(if o.get(n.as_bytes()) { " -o " } else { " +o " });
            s.push_str(n);
        }
        s.push(' ');
        s.push_str(name);
        s.push('\n');
        s
    };
    let special = special_key(&r);
    if r.names.is_empty() && special.is_none() {
        let Some(cur) = sh.edit.comp.current.as_mut() else {
            sh.error("compopt: not currently executing completion function");
            return Ok(1);
        };
        if changes.is_empty() {
            let s = show(cur, "");
            out(s.trim_end().as_bytes());
            out(b"\n");
        } else {
            apply(cur);
        }
        return Ok(0);
    }
    let keys: Vec<Vec<u8>> = match special {
        Some(k) => vec![k.to_vec()],
        None => r.names.clone(),
    };
    let mut status = 0;
    for k in &keys {
        let target = match k.as_slice() {
            complete::DEFAULT_KEY => "-D".to_string(),
            complete::EMPTY_KEY => "-E".to_string(),
            complete::INITIAL_KEY => "-I".to_string(),
            _ => shell_word(k),
        };
        match spec_mut(&mut sh.edit.comp, k) {
            Some(s) => {
                if changes.is_empty() {
                    out(show(&s.opts, &target).as_bytes());
                } else {
                    apply(&mut s.opts);
                }
            }
            None => {
                sh.error(format!(
                    "compopt: {}: no completion specification",
                    lossy(k)
                ));
                status = 1;
            }
        }
    }
    Ok(status)
}

// ---- bind -----------------------------------------------------------------------------

use crate::edit::inputrc::{self, Target};
use crate::edit::keymap::{self as km, Binding, Map};

/// The name `bind -v` shows for keymap `m`.
fn keymap_name(m: Map) -> &'static str {
    match m {
        Map::Emacs => "emacs",
        Map::ViInsert => "vi-insert",
        Map::ViCommand => "vi-command",
    }
}

/// Bindings of `target` to `f`, without the target's prefix.
fn keys_of(sh: &Shell, t: &Target, f: &str) -> Vec<Vec<u8>> {
    sh.edit
        .editor
        .keys
        .get(t.map)
        .keys_of(f)
        .into_iter()
        .filter_map(|k| k.strip_prefix(t.prefix.as_slice()).map(<[u8]>::to_vec))
        .filter(|k| !k.is_empty())
        .collect()
}

/// `bind -p` (`inputrc`) or `bind -P`.
fn dump_functions(sh: &Shell, t: &Target, inputrc: bool) -> String {
    let mut s = String::from("\n");
    for f in km::FUNCTIONS {
        let keys = keys_of(sh, t, f);
        if inputrc {
            if keys.is_empty() {
                s.push_str(&format!("# {f} (not bound)\n"));
            }
            for k in &keys {
                s.push_str(&format!("\"{}\": {f}\n", km::keyseq_text(k)));
            }
        } else if keys.is_empty() {
            s.push_str(&format!("{f} is not bound to any keys\n"));
        } else {
            s.push_str(&format!("{f} can be found on {}\n", key_list(&keys)));
        }
    }
    s
}

/// Up to five keys, quoted: `"\C-a", "\eOH".` (`...` after five).
fn key_list(keys: &[Vec<u8>]) -> String {
    let mut s = String::new();
    for (j, k) in keys.iter().take(5).enumerate() {
        s.push('"');
        s.push_str(&km::keyseq_text(k));
        s.push('"');
        s.push_str(if j + 1 < keys.len() { ", " } else { "." });
    }
    if keys.len() > 5 {
        s.push_str("...");
    }
    s
}

/// `bind -v` (`inputrc`) or `bind -V`.
fn dump_variables(sh: &Shell, t: &Target, inputrc: bool) -> String {
    let ed = &sh.edit.editor;
    let mut s = String::new();
    let mut line = |name: &str, value: &str| {
        if inputrc {
            s.push_str(&format!("set {name} {value}\n"));
        } else {
            s.push_str(&format!("{name} is set to `{value}'\n"));
        }
    };
    for (k, v) in &ed.vars.bools {
        line(k, if *v { "on" } else { "off" });
    }
    for (k, v) in &ed.vars.strings {
        if *k == "isearch-terminators" && v.is_empty() {
            continue;
        }
        let v = match *k {
            "editing-mode" => {
                if ed.vi_mode {
                    "vi"
                } else {
                    "emacs"
                }
            }
            "keymap" => keymap_name(t.map),
            _ => v.as_str(),
        };
        line(k, v);
    }
    s
}

/// `bind -s` (`inputrc`) or `bind -S`.
fn dump_macros(sh: &Shell, t: &Target, inputrc: bool) -> String {
    let mut s = String::new();
    for (k, b) in &sh.edit.editor.keys.get(t.map).map {
        let Binding::Macro(m) = b else { continue };
        let Some(k) = k.strip_prefix(t.prefix.as_slice()) else {
            continue;
        };
        if inputrc {
            s.push_str(&format!(
                "\"{}\": \"{}\"\n",
                km::keyseq_text(k),
                km::macro_text(m)
            ));
        } else {
            s.push_str(&format!(
                "{} outputs {}\n",
                km::keyseq_text(k),
                String::from_utf8_lossy(m)
            ));
        }
    }
    s
}

/// What the line editor's `dump-functions` (`f`), `dump-variables`
/// (`v`), `dump-macros` (`m`) and `print-last-kbd-macro` (`k`) show.
pub fn dump(sh: &Shell, kind: u8, inputrc: bool) -> String {
    let t = Target {
        map: sh.edit.editor.mode,
        prefix: Vec::new(),
    };
    match kind {
        b'f' => dump_functions(sh, &t, inputrc),
        b'v' => dump_variables(sh, &t, inputrc),
        b'm' => dump_macros(sh, &t, inputrc),
        _ => format!("{}\n", km::macro_text(sh.edit.editor.kbd_macro())),
    }
}

/// A message from the inputrc reader, as readline words it.
fn rl_err(m: String) {
    let _ = sys::write_all(2, format!("readline: {m}\n").as_bytes());
}

/// `bind [-lpsvPSVX] [-m keymap] [-f file] [-q name] [-u name] [-r
/// keyseq] [-x keyseq:command] [keyseq:function ...]`
pub fn bind(sh: &mut Shell, a: &[Vec<u8>]) -> Exec {
    const USAGE: &str = "bind: usage: bind [-lpsvPSVX] [-m keymap] [-f filename] [-q name] [-u name] [-r keyseq] [-x keyseq:shell-command] [keyseq:readline-function or readline-command]";
    if !sh.edit.editing {
        sh.error("bind: warning: line editing not enabled");
    }
    ed::load_inputrc(sh, false);
    let mut flags: Vec<u8> = Vec::new();
    let mut keymap: Option<Vec<u8>> = None;
    let mut files = Vec::new();
    let mut query = Vec::new();
    let mut unbind = Vec::new();
    let mut remove = Vec::new();
    let mut execs = Vec::new();
    let mut i = 1;
    while i < a.len() {
        let arg = &a[i];
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' {
            break;
        }
        let mut k = 1;
        while k < arg.len() {
            let c = arg[k];
            k += 1;
            match c {
                b'l' | b'p' | b's' | b'v' | b'P' | b'S' | b'V' | b'X' => flags.push(c),
                b'm' | b'f' | b'q' | b'u' | b'r' | b'x' => {
                    let v = if k < arg.len() {
                        let v = arg[k..].to_vec();
                        k = arg.len();
                        v
                    } else {
                        i += 1;
                        match a.get(i) {
                            Some(v) => v.clone(),
                            None => {
                                sh.error(format!(
                                    "bind: -{}: option requires an argument",
                                    c as char
                                ));
                                crate::builtins::usage(USAGE);
                                return Ok(2);
                            }
                        }
                    };
                    match c {
                        b'm' => keymap = Some(v),
                        b'f' => files.push(v),
                        b'q' => query.push(v),
                        b'u' => unbind.push(v),
                        b'r' => remove.push(v),
                        _ => execs.push(v),
                    }
                }
                _ => {
                    sh.error(format!("bind: -{}: invalid option", c as char));
                    crate::builtins::usage(USAGE);
                    return Ok(2);
                }
            }
        }
        i += 1;
    }
    let mut target = Target::current(&sh.edit.editor);
    if sh.edit.editor.mode != Map::Emacs && sh.edit.editor.vi_mode {
        target.map = sh.edit.editor.mode;
    }
    if let Some(m) = &keymap {
        match km::keymap_by_name(m) {
            Some((map, prefix)) => {
                target = Target {
                    map,
                    prefix: prefix.to_vec(),
                }
            }
            None => {
                sh.error(format!("bind: `{}': invalid keymap name", lossy(m)));
                return Ok(1);
            }
        }
    }
    let mut status = 0;
    let mut text = String::new();
    if flags.contains(&b'l') {
        for f in km::FUNCTIONS {
            text.push_str(f);
            text.push('\n');
        }
    }
    if flags.contains(&b'v') {
        text.push_str(&dump_variables(sh, &target, true));
    }
    if flags.contains(&b'p') {
        text.push_str(&dump_functions(sh, &target, true));
    }
    if flags.contains(&b's') {
        text.push_str(&dump_macros(sh, &target, true));
    }
    if flags.contains(&b'V') {
        text.push_str(&dump_variables(sh, &target, false));
    }
    if flags.contains(&b'P') {
        text.push_str(&dump_functions(sh, &target, false));
    }
    if flags.contains(&b'S') {
        text.push_str(&dump_macros(sh, &target, false));
    }
    if flags.contains(&b'X') {
        for (k, b) in &sh.edit.editor.keys.get(target.map).map {
            if let Binding::Shell(c) = b {
                text.push_str(&format!(
                    "\"{}\" \"{}\"\n",
                    km::keyseq_text(k),
                    km::macro_text(c)
                ));
            }
        }
    }
    if !text.is_empty() && out(text.as_bytes()) != 0 {
        status = 1;
    }
    for f in &files {
        let path = crate::edit::complete::expand_path(sh, f);
        match std::fs::read(os(&path)) {
            Ok(data) => {
                let term = sh.vars.get(b"TERM").unwrap_or_default().to_vec();
                let ed = &mut sh.edit.editor;
                inputrc::parse(ed, &data, &term, &path, 0, rl_err);
                sh.opts.vi = sh.edit.editor.vi_mode;
            }
            Err(e) => {
                sh.error(format!(
                    "bind: {}: cannot read: {}",
                    lossy(f),
                    e.raw_os_error().map_or_else(
                        || e.to_string(),
                        |n| sys::strerror(sys::Error::from_raw_os_error(n))
                    )
                ));
                status = 1;
            }
        }
    }
    for q in &query {
        let Some(f) = km::function(q) else {
            sh.error(format!("bind: `{}': unknown function name", lossy(q)));
            return Ok(1);
        };
        let keys = keys_of(sh, &target, f);
        if keys.is_empty() {
            out(format!("{f} is not bound to any keys.\n").as_bytes());
            status = 1;
        } else {
            out(format!("{f} can be invoked via {}\n", key_list(&keys)).as_bytes());
        }
    }
    for u in &unbind {
        let Some(f) = km::function(u) else {
            sh.error(format!("bind: `{}': unknown function name", lossy(u)));
            return Ok(1);
        };
        let prefix = target.prefix.clone();
        sh.edit
            .editor
            .keys
            .get_mut(target.map)
            .map
            .retain(|k, b| !(k.starts_with(&prefix) && *b == Binding::Func(f)));
    }
    for r in &remove {
        let mut seq = target.prefix.clone();
        seq.extend_from_slice(&km::parse_keyseq_with(r, sh.edit.editor.vars.meta_prefix()));
        sh.edit.editor.keys.get_mut(target.map).unbind(&seq);
    }
    for x in &execs {
        // `"keyseq": command` (the command may be quoted).
        let x = x.trim_ascii();
        if x.first() != Some(&b'"') {
            sh.error(format!(
                "bind: {}: first non-whitespace character is not `\"'",
                lossy(x)
            ));
            status = 1;
            continue;
        }
        let mut k = 1;
        while k < x.len() && x[k] != b'"' {
            if x[k] == b'\\' {
                k += 1;
            }
            k += 1;
        }
        if k >= x.len() {
            sh.error(format!(
                "bind: {}: no closing `\"' in key binding",
                lossy(x)
            ));
            status = 1;
            continue;
        }
        let seq = km::parse_keyseq_with(&x[1..k], sh.edit.editor.vars.meta_prefix());
        let rest = x[k + 1..].trim_ascii_start();
        let Some(rest) = rest.strip_prefix(b":") else {
            sh.error(format!("bind: {}: missing colon separator", lossy(x)));
            status = 1;
            continue;
        };
        let mut cmd = rest.trim_ascii().to_vec();
        if cmd.len() >= 2 && (cmd[0] == b'"' || cmd[0] == b'\'') && cmd.last() == Some(&cmd[0]) {
            cmd = cmd[1..cmd.len() - 1].to_vec();
        }
        let mut full = target.prefix.clone();
        full.extend_from_slice(&seq);
        sh.edit
            .editor
            .keys
            .get_mut(target.map)
            .bind(&full, Binding::Shell(cmd));
    }
    for line in &a[i.min(a.len())..] {
        let ed = &mut sh.edit.editor;
        if let Err(e) = inputrc::apply_line(ed, &mut target, line) {
            rl_err(e);
        }
        sh.opts.vi = sh.edit.editor.vi_mode;
    }
    Ok(status)
}
