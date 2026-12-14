//! Invocation diagnostics and the effect of a Bash-compatible executable name.

use std::os::unix::process::CommandExt;
use std::process::Command;

fn shell(name: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_azsh"));
    cmd.arg0(name).env_clear().env("PATH", "/usr/bin:/bin");
    cmd
}

#[test]
fn invalid_shell_options_show_the_invoked_name() {
    for (arg, invalid) in [("--unknown", "--unknown"), ("-eq", "-q"), ("+q", "+q")] {
        let out = shell("/tmp/my-shell").arg(arg).output().unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(
            err.starts_with(&format!(
                "/tmp/my-shell: {invalid}: invalid option\n\
             Usage:\t/tmp/my-shell [GNU long option] [option] ...\n\
             \t/tmp/my-shell [GNU long option] [option] script-file ...\n"
            )),
            "{err}"
        );
        assert!(err.contains("\t--init-file\n") && err.contains("\t--rcfile\n"));
        assert!(err.ends_with("\t-abefhkmnptuvxBCEHPT or -o option\n"));
    }
    for option in ["init-file", "rcfile"] {
        let out = shell("azsh").arg(format!("--{option}")).output().unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert_eq!(
            out.stderr,
            format!("azsh: {option}: option requires an argument\n").as_bytes()
        );
    }
}

#[test]
fn help_and_version_identify_azsh_even_under_an_alias() {
    let version = shell("bash").arg("--version").output().unwrap();
    assert_eq!(
        version.stdout,
        format!("azsh {}\n", env!("CARGO_PKG_VERSION")).as_bytes()
    );
    let help = shell("bash").arg("--help").output().unwrap();
    let text = String::from_utf8(help.stdout).unwrap();
    assert!(text.starts_with("usage: azsh "));
    assert!(text.contains("--applet NAME") && text.contains("--system-path"));
}

#[test]
fn login_logout_file_depends_on_invocation_and_not_dollar_zero() {
    let dir = std::env::temp_dir().join(format!("azsh-invocation-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join(".azsh_logout"), "echo native\n").unwrap();
    std::fs::write(dir.join(".bash_logout"), "echo compatible\n").unwrap();
    for (name, zero, expected) in [
        ("azsh", "bash", "native\n"),
        ("/bin/bash", "azsh", "compatible\n"),
        ("-bash", "azsh", "compatible\n"),
    ] {
        let out = shell(name)
            .args(["--login", "--noprofile", "-c", "logout 7", zero])
            .env("HOME", &dir)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(7), "{name} {out:?}");
        assert_eq!(out.stdout, expected.as_bytes(), "{name} {out:?}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}
