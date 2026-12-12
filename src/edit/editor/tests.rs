use super::*;
use crate::edit::keymap::parse_keyseq;

fn hist_of(hist: &[&str]) -> Vec<Vec<u8>> {
    hist.iter().map(|s| s.as_bytes().to_vec()).collect()
}

/// Feeds `keys` as typed quickly, then lets an ambiguous sequence time
/// out. Returns the last outcome.
fn drive(e: &mut Editor, keys: &[u8], hist: &[Vec<u8>]) -> Outcome {
    let mut last = Outcome::Nothing;
    let step = |e: &mut Editor, o: Outcome, last: &mut Outcome| {
        *last = o;
        while let Some(q) = e.queued() {
            *last = e.feed(q, hist);
        }
    };
    for &b in keys {
        let o = e.feed(b, hist);
        step(e, o, &mut last);
    }
    if e.is_pending() {
        let o = e.timeout(hist);
        step(e, o, &mut last);
    }
    last
}

fn run(keys: &[u8], hist: &[&str]) -> (Editor, Outcome) {
    let hist = hist_of(hist);
    let mut e = Editor::default();
    e.reset(&hist);
    let o = drive(&mut e, keys, &hist);
    (e, o)
}

fn line(keys: &[u8]) -> String {
    let (e, _) = run(keys, &[]);
    String::from_utf8(e.buf).unwrap()
}

fn vi(keys: &[u8], hist: &[&str]) -> (Editor, Outcome) {
    let hist = hist_of(hist);
    let mut e = Editor {
        vi_mode: true,
        ..Editor::default()
    };
    e.reset(&hist);
    let o = drive(&mut e, keys, &hist);
    (e, o)
}

/// The line and cursor after vi keys: the cursor shown as `|` before
/// its character.
fn vl(keys: &str) -> String {
    let (e, _) = vi(keys.as_bytes(), &[]);
    let mut s = String::from_utf8(e.buf.clone()).unwrap();
    s.insert(e.pos, '|');
    s
}

#[test]
fn insert_and_move() {
    assert_eq!(line(b"helo\x02l"), "hello");
    assert_eq!(line(b"world\x01hello \x05!"), "hello world!");
    assert_eq!(line(b"abc\x1b[D\x1b[DX\x1b[CY"), "aXbYc");
    assert_eq!(line(b"abc\x1b[H1\x1b[F2"), "1abc2");
    assert_eq!(line(b"abc\x01\x1b[3~"), "bc");
    assert_eq!(line(b"abc\x01\x04"), "bc");
}

#[test]
fn utf8_motion() {
    assert_eq!(line("日本\x02x".as_bytes()), "日x本");
    assert_eq!(line("éa\x7f\x7f".as_bytes()), "");
    assert_eq!(line("aé\x02\x02\x06\x7fb".as_bytes()), "bé");
    assert_eq!(line("aé\x02\x7fb".as_bytes()), "bé");
}

#[test]
fn deletion_and_kill() {
    assert_eq!(line(b"abc\x7f"), "ab");
    assert_eq!(line(b"abc\x08"), "ab");
    assert_eq!(line(b"hello world\x02\x02\x0b"), "hello wor");
    assert_eq!(line(b"hello world\x02\x02\x15"), "ld");
    assert_eq!(line(b"ls -l /tmp\x17"), "ls -l ");
    assert_eq!(line(b"ls -l /tmp\x17\x17\x19"), "ls -l /tmp");
    assert_eq!(line(b"foo bar\x1bb\x1bd"), "foo ");
    assert_eq!(line(b"foo-bar\x1b\x7f"), "foo-");
    assert_eq!(line(b"one two\x17\x01\x19 "), "two one ");
    assert_eq!(line(b"a   b\x02\x02\x1b\\"), "ab");
    assert_eq!(line(b"abc\x18\x7f"), "");
}

#[test]
fn yank_pop() {
    // Kill "a", then "b" (separate kills), yank gives b, M-y gives a.
    assert_eq!(line(b"a\x15b\x15\x19\x1by"), "a");
}

#[test]
fn words_and_case() {
    assert_eq!(line(b"foo bar\x1bbX"), "foo Xbar");
    assert_eq!(line(b"foo bar\x01\x1bfX"), "fooX bar");
    assert_eq!(line(b"foo bar\x01\x1bu"), "FOO bar");
    assert_eq!(line(b"foo bar\x01\x1bf\x1bc"), "foo Bar");
    assert_eq!(line(b"a b\x1b[1;5DX"), "a Xb");
    // M-F is M-f (do-lowercase-version).
    assert_eq!(line(b"foo bar\x01\x1bFX"), "fooX bar");
    assert_eq!(line(b"one two\x1bt"), "two one");
}

#[test]
fn numeric_arguments() {
    assert_eq!(line(b"\x1b3x"), "xxx");
    assert_eq!(line(b"abcdef\x1b3\x02X"), "abcXdef");
    assert_eq!(line(b"a b c d\x1b2\x1b\x7f"), "a b ");
    assert_eq!(line(b"\x15x"), "x");
    assert_eq!(line(b"abc\x01\x1b-\x06X"), "Xabc");
}

#[test]
fn transpose_and_undo() {
    assert_eq!(line(b"ab\x14"), "ba");
    assert_eq!(line(b"abc\x02\x14"), "acb");
    assert_eq!(line(b"abc\x15\x1f"), "abc");
    assert_eq!(line(b"abc def\x1f"), "");
    assert_eq!(line(b"abc def\x1br"), "");
}

#[test]
fn outcomes() {
    assert_eq!(run(b"\x04", &[]).1, Outcome::Eof);
    assert_eq!(run(b"x\x04", &[]).1, Outcome::Bell);
    assert_eq!(run(b"x\r", &[]).1, Outcome::Accept);
    assert_eq!(run(b"x\x03", &[]).1, Outcome::Interrupt);
    assert_eq!(run(b"x\t", &[]).1, Outcome::Complete);
    assert_eq!(run(b"x\t\t", &[]).1, Outcome::List);
    assert_eq!(run(b"\x0c", &[]).1, Outcome::ClearScreen);
    assert_eq!(run(b"\x18\x05", &[]).1, Outcome::EditExternal);
    assert_eq!(run(b"\x1b^", &[]).1, Outcome::HistoryExpand(false));
    let (e, o) = run(b"x\x1b/", &[]);
    assert_eq!((o, e.comp_kind), (Outcome::Complete, b'f'));
    let (e, o) = run(b"echo\x1b#", &[]);
    assert_eq!((e.buf.as_slice(), o), (&b"#echo"[..], Outcome::Accept));
    assert_eq!(line(b"\x16\x01"), "\x01");
    // An unknown function key is skipped whole.
    assert_eq!(line(b"a\x1b[15~b"), "ab");
    // C-x followed by an unbound key: the bell, and the key is read.
    assert_eq!(line(b"\x18q"), "q");
}

#[test]
fn history_navigation() {
    let h = ["one", "two"];
    assert_eq!(run(b"\x1b[A", &h).0.buf, b"two");
    assert_eq!(run(b"\x10\x10", &h).0.buf, b"one");
    assert_eq!(run(b"\x10\x10\x10", &h).1, Outcome::Bell);
    // The line being typed comes back.
    assert_eq!(run(b"new\x10\x0e", &h).0.buf, b"new");
    assert_eq!(run(b"\x10\x10\x1b>", &h).0.buf, b"");
    assert_eq!(run(b"\x1b<", &h).0.buf, b"one");
    // M-. inserts the last word of the previous command.
    let h = ["ls /tmp", "cat foo.txt"];
    assert_eq!(run(b"vi \x1b.", &h).0.buf, b"vi foo.txt");
    assert_eq!(run(b"vi \x1b.\x1b.", &h).0.buf, b"vi /tmp");
    assert_eq!(run(b"vi \x1b\x19", &h).0.buf, b"vi foo.txt");
    let h = ["make test", "ls", "make install"];
    let (e, _) = run(b"ma\x1b[5~", &h);
    assert_eq!((e.buf.as_slice(), e.pos), (&b"make install"[..], 2));
    let (e, _) = run(b"ma\x1b[5~\x1b[5~", &h);
    assert_eq!(e.buf, b"make test");
}

#[test]
fn reverse_search() {
    let h = ["make test", "ls", "make install", "cd /"];
    let (e, _) = run(b"\x12mak", &h);
    assert_eq!(e.buf, b"make install");
    assert!(e.searching());
    assert_eq!(e.view(b"$ ").0.as_ref(), b"(reverse-i-search)`mak': ");
    let (e, _) = run(b"\x12mak\x12", &h);
    assert_eq!(e.buf, b"make test");
    let (e, _) = run(b"\x12mak\x12\x12", &h);
    assert!(e.view(b"").0.starts_with(b"(failed "));
    let (e, o) = run(b"\x12inst\r", &h);
    assert_eq!(
        (e.buf.as_slice(), o),
        (&b"make install"[..], Outcome::Accept)
    );
    // Another key ends the search and acts.
    let (e, _) = run(b"\x12ls\x05X", &h);
    assert_eq!(e.buf, b"lsX");
    assert!(!e.searching());
    // ESC ends it, an arrow key ends it and acts.
    let (e, _) = run(b"\x12ls\x1b", &h);
    assert_eq!((e.buf.as_slice(), e.searching()), (&b"ls"[..], false));
    let (e, _) = run(b"\x12ls\x1b[A", &h);
    assert_eq!(e.buf, b"make test");
    // C-g gives back the line.
    let (e, _) = run(b"abc\x12mak\x07", &h);
    assert_eq!(e.buf, b"abc");
    // Backspace shortens the query.
    let (e, _) = run(b"\x12cdx\x7f", &h);
    assert_eq!(e.buf, b"cd /");
    // M-p: a non-incremental search.
    let (e, _) = run(b"\x1bpls\r", &h);
    assert_eq!(e.buf, b"ls");
}

#[test]
fn bindings_and_macros() {
    let hist = Vec::new();
    let mut e = Editor::default();
    e.keys.emacs.bind(
        &parse_keyseq(b"\\C-xm"),
        Binding::Macro(b"echo hi".to_vec()),
    );
    e.keys
        .emacs
        .bind(b"\x14", Binding::Func("beginning-of-line"));
    e.keys
        .emacs
        .bind(&parse_keyseq(b"\\C-xx"), Binding::Shell(b"date".to_vec()));
    e.reset(&hist);
    drive(&mut e, b"X\x18m\x14>", &hist);
    assert_eq!(e.buf, b">Xecho hi");
    assert_eq!(drive(&mut e, b"\x18x", &hist), Outcome::Shell);
    assert_eq!(e.shell_command, b"date");
    // A keyboard macro.
    e.reset(&hist);
    drive(&mut e, b"\x18(ab\x18)\x18e\x18e", &hist);
    assert_eq!(e.buf, b"ababab");
    // An ambiguous binding waits; a longer one wins when it comes.
    e.keys
        .emacs
        .bind(b"\x1b", Binding::Func("beginning-of-line"));
    e.reset(&hist);
    assert_eq!(e.feed(b'a', &hist), Outcome::Redraw);
    assert_eq!(e.feed(0x1b, &hist), Outcome::Pending);
    assert_eq!(e.timeout(&hist), Outcome::Redraw);
    assert_eq!(e.pos, 0);
    drive(&mut e, b"\x05\x1bbX", &hist);
    assert_eq!(e.buf, b"Xa");
}

#[test]
fn overwrite_and_paste() {
    assert_eq!(line(b"abcd\x01\x1b[2~XY"), "XYcd");
    assert_eq!(line(b"a\x1b[200~x\ny\x1b[201~b"), "ax\nyb");
}

// ---- vi ---------------------------------------------------------------------------

#[test]
fn vi_insert_and_escape() {
    assert_eq!(vl("hello"), "hello|");
    assert_eq!(vl("hello\x1b"), "hell|o");
    assert_eq!(vl("hello\x1bix"), "hellx|o");
    assert_eq!(vl("hello\x1bax"), "hellox|");
    assert_eq!(vl("hello\x1b0iX"), "X|hello");
    assert_eq!(vl("hello\x1bIX"), "X|hello");
    assert_eq!(vl("hello\x1b0AX"), "helloX|");
    let (e, o) = vi(b"ls\x1b\r", &[]);
    assert_eq!((e.buf.as_slice(), o), (&b"ls"[..], Outcome::Accept));
    assert_eq!(e.mode, Map::ViCommand);
}

#[test]
fn vi_motions() {
    assert_eq!(vl("one two three\x1b0w"), "one |two three");
    assert_eq!(vl("one two three\x1b02w"), "one two |three");
    assert_eq!(vl("one two three\x1bb"), "one two |three");
    assert_eq!(vl("one two three\x1b0e"), "on|e two three");
    assert_eq!(vl("a.b c\x1b0w"), "a|.b c");
    assert_eq!(vl("a.b c\x1b0W"), "a.b |c");
    assert_eq!(vl("a.b c\x1bB"), "|a.b c");
    assert_eq!(vl("a.b c\x1b0E"), "a.|b c");
    assert_eq!(vl("  abc\x1b0^"), "  |abc");
    assert_eq!(vl("abc\x1b0$"), "ab|c");
    assert_eq!(vl("abcdef\x1b0fd"), "abc|def");
    assert_eq!(vl("abcdef\x1b0td"), "ab|cdef");
    assert_eq!(vl("abcdef\x1bFb"), "a|bcdef");
    assert_eq!(vl("abcdef\x1bTb"), "ab|cdef");
    assert_eq!(vl("a-b-c-d\x1b0f-;"), "a-b|-c-d");
    assert_eq!(vl("a-b-c-d\x1b0f-;,"), "a|-b-c-d");
    assert_eq!(vl("x(a(b)c)y\x1b0%"), "x(a(b)c|)y");
    assert_eq!(vl("x(a(b)c)y\x1bh%"), "x|(a(b)c)y");
    assert_eq!(vl("x(a(b)c)y\x1b%"), "x(a(b)c)|y");
    assert_eq!(vl("abcdef\x1b3|"), "ab|cdef");
    assert_eq!(vl("abcdef\x1b0llh"), "a|bcdef");
    assert_eq!(vl("abcdef\x1b03l"), "abc|def");
}

#[test]
fn vi_operators() {
    assert_eq!(vl("one two three\x1b0dw"), "|two three");
    assert_eq!(vl("one two three\x1b0d2w"), "|three");
    assert_eq!(vl("one two three\x1b02dw"), "|three");
    assert_eq!(vl("one two three\x1bdb"), "one two |e");
    assert_eq!(vl("one two three\x1b0de"), "| two three");
    assert_eq!(vl("one two three\x1b0wd$"), "one| ");
    assert_eq!(vl("one two three\x1b0wD"), "one| ");
    assert_eq!(vl("one two three\x1b0wd0"), "|two three");
    assert_eq!(vl("abcdef\x1b0dfd"), "|ef");
    assert_eq!(vl("abcdef\x1b0dtd"), "|def");
    assert_eq!(vl("abcdef\x1bdFb"), "a|f");
    assert_eq!(vl("one two\x1bdd"), "|");
    assert_eq!(vl("one two three\x1b0cwX"), "X| two three");
    assert_eq!(vl("one two three\x1b0c2wX"), "X| three");
    assert_eq!(vl("one two three\x1b0wCX"), "one X|");
    assert_eq!(vl("one two\x1bccX"), "X|");
    assert_eq!(vl("one two\x1b0ywP"), "one| one two");
    assert_eq!(vl("one two\x1b0yyp"), "oone tw|one two");
    assert_eq!(vl("one two\x1b0y$$p"), "one twoone tw|o");
    assert_eq!(vl("abc\x1b0xp"), "b|ac");
    assert_eq!(vl("abc\x1b0x"), "|bc");
    assert_eq!(vl("abc\x1b02x"), "|c");
    assert_eq!(vl("abc\x1bX"), "a|c");
    assert_eq!(vl("abc\x1b0sX"), "X|bc");
    assert_eq!(vl("abc\x1b0SX"), "X|");
    assert_eq!(vl("abc\x1b0rX"), "|Xbc");
    assert_eq!(vl("abc\x1b02rX"), "X|Xc");
    assert_eq!(vl("abc\x1b0~"), "A|bc");
    assert_eq!(vl("abc\x1b03~"), "AB|C");
    assert_eq!(vl("abcd\x1b0lRXY"), "aXY|d");
    assert_eq!(vl("abcd\x1b0lRXYZW\x7f\x7f"), "aXY|d");
    assert_eq!(vl("abc\x1b0d\x1bx"), "|bc");
}

#[test]
fn vi_undo_and_redo() {
    assert_eq!(vl("abc\x1b0xu"), "|abc");
    // What came before command mode was first entered stays.
    assert_eq!(vl("abc\x1bu"), "ab|c");
    assert_eq!(vl("abc\x1b0x.."), "|");
    assert_eq!(vl("abcdef\x1b02x."), "|ef");
    assert_eq!(vl("abcdef\x1b02x3."), "|f");
    assert_eq!(vl("a b c\x1b0cwX\x1bw."), "X |X c");
    assert_eq!(vl("a b c\x1b0iX\x1bw."), "Xa |Xb c");
    assert_eq!(vl("one two\x1b0dwu"), "|one two");
    assert_eq!(vl("abc\x1b0xxU"), "|abc");
}

#[test]
fn vi_history_and_search() {
    let h = ["make test", "ls -l", "make install"];
    let (e, _) = vi(b"\x1bk", &h);
    assert_eq!((e.buf.as_slice(), e.pos), (&b"make install"[..], 0));
    let (e, _) = vi(b"\x1bkkj", &h);
    assert_eq!(e.buf, b"make install");
    let (e, _) = vi(b"\x1b2k", &h);
    assert_eq!(e.buf, b"ls -l");
    let (e, _) = vi(b"\x1b/make\r", &h);
    assert_eq!(e.buf, b"make install");
    let (e, _) = vi(b"\x1b/make\rn", &h);
    assert_eq!(e.buf, b"make test");
    let (e, _) = vi(b"\x1b/make\rnN", &h);
    assert_eq!(e.buf, b"make install");
    let (e, o) = vi(b"\x1b/nope\r", &h);
    assert_eq!((e.buf.as_slice(), o), (&b""[..], Outcome::Bell));
    let (e, _) = vi(b"\x1b/^ls\r", &h);
    assert_eq!(e.buf, b"ls -l");
    let (e, _) = vi(b"\x1bG", &h);
    assert_eq!(e.buf, b"make test");
    // The search string shows in place of the line while typed.
    let (e, _) = vi(b"\x1b/ma", &h);
    assert_eq!(e.view(b"$ ").1.as_ref(), b"/ma");
    // `_` inserts the last word of the previous command.
    let (e, _) = vi(b"vi\x1b_", &h);
    assert_eq!(e.buf, b"vi install");
    assert_eq!(e.mode, Map::ViInsert);
}

#[test]
fn vi_marks_and_misc() {
    assert_eq!(vl("abcdef\x1b0llmax$`a"), "ab|def");
    assert_eq!(vl("abcdef\x1b0llma$d`a"), "ab|f");
    let (e, o) = vi(b"\x04", &[]);
    assert_eq!((e.buf.len(), o), (0, Outcome::Eof));
    assert_eq!(vi(b"ls\x04", &[]).1, Outcome::Accept);
    assert_eq!(vi(b"ls\x1bv", &[]).1, Outcome::EditExternal);
    assert_eq!(vi(b"ls\x1b=", &[]).1, Outcome::List);
    let (e, o) = vi(b"ls\x1b#", &[]);
    assert_eq!((e.buf.as_slice(), o), (&b"#ls"[..], Outcome::Accept));
    // Insert-mode keys.
    assert_eq!(vl("one two\x17"), "one |");
    assert_eq!(vl("one two\x15"), "|");
    assert_eq!(vl("abc\x08"), "ab|");
}

#[test]
fn vi_keymap_switch() {
    let hist = Vec::new();
    let mut e = Editor {
        vi_mode: true,
        ..Editor::default()
    };
    e.keys
        .vi_command
        .bind(b"Q", Binding::Func("emacs-editing-mode"));
    e.reset(&hist);
    drive(&mut e, b"ab\x1bQ", &hist);
    assert_eq!(e.mode, Map::Emacs);
    assert!(!e.vi_mode);
    drive(&mut e, b"\x01X", &hist);
    assert_eq!(e.buf, b"Xab");
    assert!(!vi::waiting(&e));
}

#[test]
fn case_words_and_shell_words() {
    assert_eq!(line(b"echo FOO bar\x01\x1bf\x1bl"), "echo foo bar");
    assert_eq!(line(b"echo foo bar\x01\x1bc\x1bl"), "Echo foo bar");
    assert_eq!(line(b"echo \"a b\" c\x1b\x02\x1b\x02X"), "echo X\"a b\" c");
    assert_eq!(
        line(b"echo \"a b\" c\x01\x1b\x06\x1b\x06X"),
        "echo \"a b\"X c"
    );
    assert_eq!(line(b"echo a\\ b c\x1b\x02\x1b\x02X"), "echo Xa\\ b c");
}
