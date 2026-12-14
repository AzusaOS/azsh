## Embedding azsh

Use `azsh::main` when you want the command-line startup rules, including
profiles, option parsing and interactive mode. Pass the program name as
the first argument. To evaluate several inputs in one environment, keep
an `azsh::Shell` and call `run_text` for each input.

```rust
use azsh::{Flow, Shell, shell::TextKind};

// true keeps the host PATH. false enables automatic detection of /pkg/main.
let mut shell = Shell::new(b"example".to_vec(), true);
shell.positional = vec![b"6".to_vec()];

let mut status = 0;
for input in [b"answer=$(( $1 * 7 ))".as_slice(), b"exit 3"] {
    match shell.run_text(input, TextKind::Script, 1) {
        Ok(code) => status = code,
        Err(Flow::Exit(code) | Flow::Error(code) | Flow::Return(code)) => {
            status = code;
            break;
        }
        Err(Flow::Discard(_) | Flow::Break(_) | Flow::Continue(_)) => {
            status = 1;
            break;
        }
    }
}
assert_eq!(shell.vars.get(b"answer"), Some(b"42".as_slice()));
assert_eq!(shell.finish(status), 3);
```

Inputs and variable values are bytes. The last argument to `run_text` is
the starting line number for diagnostics. `TextKind::Script` uses script
error handling, `CommandString` follows `-c`, and `Nested` is for text such
as the argument of `eval`. A nonzero command status can be an ordinary
`Ok` result. The example ends the session on any escaping `Flow` and
calls `finish` once, which runs the shell's exit trap. A host implementing
a prompt can resume after a discarded line. Use `sync_signals` to install
shell signal handling and `import_functions` to load exported functions
if the host wants those parts of normal startup.

### Function locations in the syntax tree

`ast::Command::FuncDef(name, body, declaration_line, opening_line, end_line)`
now includes the opening line of the body before the final line. Update
four-field patterns to include that line, or match `FuncDef(name, body, ..)`
if locations are unneeded. Lines start at 1, with 0 for unknown locations.
`declare -F` reports the declaration line under `extdebug`. Function entry
and return traps use the opening line, which can be several lines later.

### Process effects

Run the shell in a single-threaded process. Pipelines and substitutions
can fork and execute Rust code in the child. In a multithreaded host,
start a dedicated shell process before using these features. Shell
variables and options belong to the instance, but `cd`, file descriptors,
the umask, process groups and signal dispositions affect the process.
An explicit `exec` can replace the host program. Use a separate process
when those effects must be isolated or the host must always regain
control.
