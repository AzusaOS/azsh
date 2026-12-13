//! `docs/builtins.md` is generated from the help texts of `src/help.rs`:
//! this fails when the two disagree. To rewrite the page:
//!
//! ```console
//! $ AZSH_REGEN_DOCS=1 cargo test --test docs
//! ```

use std::path::PathBuf;

#[test]
fn builtins_page_matches_help() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("docs/builtins.md");
    let want = azsh::help::markdown();
    if std::env::var_os("AZSH_REGEN_DOCS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &want).unwrap();
        return;
    }
    let got = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        got == want,
        "docs/builtins.md is out of date: run `AZSH_REGEN_DOCS=1 cargo test --test docs`"
    );
}
