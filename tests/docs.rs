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

#[test]
fn applet_reference_covers_registry() {
    let page =
        std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("docs/applets.md"))
            .unwrap();
    let documented: Vec<_> = page
        .lines()
        .filter_map(|line| {
            line.strip_prefix("| `")?
                .split_once("` | ")
                .map(|(name, _)| name)
        })
        .collect();
    assert_eq!(documented, azsh::applets::names().collect::<Vec<_>>());
}

#[test]
fn readme_lists_current_applets() {
    const START: &str = "<!-- applets:start -->\n";
    const END: &str = "<!-- applets:end -->";
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("README.md");
    let page = std::fs::read_to_string(&path).unwrap();
    let (before, rest) = page.split_once(START).unwrap();
    let (got, after) = rest.split_once(END).unwrap();
    let names = azsh::applets::names()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>();
    let mut want = String::new();
    for chunk in names.chunks(8) {
        if !want.is_empty() {
            want.push_str(",\n");
        }
        want.push_str(&chunk.join(", "));
    }
    want.push_str(".\n");
    if std::env::var_os("AZSH_REGEN_DOCS").is_some() {
        std::fs::write(path, format!("{before}{START}{want}{END}{after}")).unwrap();
    } else {
        assert_eq!(
            got, want,
            "refresh with AZSH_REGEN_DOCS=1 cargo test --test docs"
        );
    }
}
