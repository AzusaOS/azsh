//! File applet regressions. Check the bytes and links left on disk as well as
//! the exit status, including on failed edits and cross-filesystem moves.
use std::fs;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Scratch(PathBuf);

impl Scratch {
    fn create(parent: &Path) -> std::io::Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = parent.join(format!(
            ".azsh-files-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir)?;
        Ok(Self(dir))
    }

    fn new() -> Self {
        Self::create(&std::env::temp_dir()).unwrap()
    }

    fn other_device(&self) -> Option<Self> {
        let dev = self.0.metadata().unwrap().dev();
        [std::env::current_dir().ok()?, PathBuf::from("/dev/shm")]
            .into_iter()
            .filter(|p| p.metadata().is_ok_and(|m| m.dev() != dev))
            .find_map(|p| Self::create(&p).ok())
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_azsh"));
        cmd.current_dir(&self.0)
            .env_clear()
            .env("LC_ALL", "C")
            .arg("--applet")
            .args(args);
        cmd
    }

    fn run(&self, args: &[&str], status: i32) -> Output {
        let out = self.command(args).output().unwrap();
        assert_eq!(out.status.code(), Some(status), "{args:?}: {out:?}");
        if status != 0 {
            assert!(!out.stderr.is_empty(), "{args:?}: no diagnostic");
        }
        out
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn same_file_rejection_keeps_the_source() {
    let d = Scratch::new();
    fs::write(d.path("f"), b"original").unwrap();
    symlink(".", d.path("alias")).unwrap();
    symlink("f", d.path("link")).unwrap();
    let inode = d.path("f").metadata().unwrap().ino();
    for args in [
        &["install", "f", "."][..],
        &["install", "link", "f"],
        &["install", "-b", "f", "alias/f"],
        &["cp", "-s", "f", "f"],
        &["cp", "-sf", "alias/f", "./f"],
        &["ln", "-sf", "f", "f"],
        &["ln", "-sf", "alias/f", "./f"],
    ] {
        let out = d.run(args, 1);
        assert!(String::from_utf8_lossy(&out.stderr).contains("are the same file"));
        assert_eq!(d.path("f").symlink_metadata().unwrap().ino(), inode);
        assert_eq!(fs::read(d.path("f")).unwrap(), b"original");
        assert!(!d.path("f~").exists());
    }
    fs::hard_link(d.path("f"), d.path("second")).unwrap();
    d.run(&["ln", "-sf", "f", "second"], 0);
    assert!(d.path("second").is_symlink());
    assert_eq!(fs::read(d.path("second")).unwrap(), b"original");
}

#[test]
fn cross_device_move_refuses_nonempty_directory_and_detaches_old_links() {
    let src = Scratch::new();
    let Some(dst) = src.other_device() else {
        return; // No second writable filesystem.
    };
    fs::create_dir(src.path("build")).unwrap();
    fs::write(src.path("build/new"), b"new").unwrap();
    fs::create_dir(dst.path("build")).unwrap();
    fs::write(dst.path("build/old"), b"old").unwrap();
    let target = dst.0.to_str().unwrap();
    src.run(&["mv", "build", target], 1);
    assert_eq!(fs::read(src.path("build/new")).unwrap(), b"new");
    assert_eq!(fs::read(dst.path("build/old")).unwrap(), b"old");
    assert!(!dst.path("build/new").exists());

    fs::remove_file(dst.path("build/old")).unwrap();
    src.run(&["mv", "build", target], 0);
    assert!(!src.path("build").exists());
    assert_eq!(fs::read(dst.path("build/new")).unwrap(), b"new");

    fs::write(src.path("f"), b"new").unwrap();
    fs::write(dst.path("f"), b"old").unwrap();
    fs::hard_link(dst.path("f"), dst.path("sibling")).unwrap();
    src.run(&["mv", "f", target], 0);
    assert!(!src.path("f").exists());
    assert_eq!(fs::read(dst.path("f")).unwrap(), b"new");
    assert_eq!(fs::read(dst.path("sibling")).unwrap(), b"old");
}

/// Force a partial write followed by EFBIG, without changing the limits or
/// signal disposition of the test runner.
fn limited_output(d: &Scratch, args: &[&str]) -> Output {
    Command::new("/bin/sh")
        .args(["-c", r#"trap '' XFSZ && ulimit -f 1 && exec "$@""#, "sh"])
        .args([env!("CARGO_BIN_EXE_azsh"), "--applet"])
        .args(args)
        .current_dir(&d.0)
        .env_clear()
        .env("LC_ALL", "C")
        .output()
        .unwrap()
}

#[test]
fn sed_failed_edits_keep_input_backup_and_directory_intact() {
    let d = Scratch::new();
    let original = "abc\n".repeat(100);
    fs::write(d.path("f"), &original).unwrap();
    fs::write(d.path("f.bak"), b"prior").unwrap();
    let inode = d.path("f").metadata().unwrap().ino();
    let check_files = || {
        assert_eq!(d.path("f").metadata().unwrap().ino(), inode);
        assert_eq!(fs::read(d.path("f")).unwrap(), original.as_bytes());
        assert_eq!(fs::read(d.path("f.bak")).unwrap(), b"prior");
        assert_eq!(fs::read_dir(&d.0).unwrap().count(), 2);
    };
    d.run(&["sed", "-i.bak", "2s//x/", "f"], 1);
    check_files();
    let out = limited_output(&d, &["sed", "-i.bak", "s/abc/much longer text/", "f"]);
    assert_eq!(out.status.code(), Some(4), "{out:?}");
    assert!(!out.stderr.is_empty());
    check_files();
    d.run(&["sed", "-imissing/*.orig", "s/a/A/", "f"], 4);
    check_files();
    if Path::new("/dev/full").exists() {
        d.run(&["sed", "-i.bak", "w /dev/full", "f"], 4);
        check_files();
    }
    let out = d.command(&["sed", "-i.bak", "1q42", "f"]).output().unwrap();
    assert_eq!(out.status.code(), Some(42));
    assert_eq!(fs::read(d.path("f")).unwrap(), b"abc\n");
    assert_eq!(fs::read(d.path("f.bak")).unwrap(), original.as_bytes());
}

#[test]
fn sed_follows_relative_links_only_when_requested() {
    let d = Scratch::new();
    fs::create_dir(d.path("dir")).unwrap();
    fs::write(d.path("dir/f"), b"abc\n").unwrap();
    symlink("f", d.path("dir/link")).unwrap();
    symlink("dir/link", d.path("top")).unwrap();
    d.run(
        &["sed", "--follow-symlinks", "-i.bak", "s/abc/new/", "top"],
        0,
    );
    assert!(d.path("top").is_symlink() && d.path("dir/link").is_symlink());
    assert_eq!(fs::read(d.path("dir/f.bak")).unwrap(), b"abc\n");
    assert_eq!(fs::read(d.path("dir/f")).unwrap(), b"new\n");
    d.run(&["sed", "-i", "s/new/other/", "top"], 0);
    assert!(!d.path("top").is_symlink());
    assert_eq!(fs::read(d.path("top")).unwrap(), b"other\n");
    assert_eq!(fs::read(d.path("dir/f")).unwrap(), b"new\n");
}

#[test]
fn cp_remove_destination_detaches_links_and_respects_no_clobber() {
    let d = Scratch::new();
    fs::write(d.path("src"), b"new").unwrap();
    fs::write(d.path("out"), b"old").unwrap();
    fs::hard_link(d.path("out"), d.path("sibling")).unwrap();
    d.run(&["cp", "-n", "--remove-destination", "src", "out"], 0);
    assert_eq!(fs::read(d.path("out")).unwrap(), b"old");
    d.run(&["cp", "--remove-destination", "src", "out"], 0);
    assert_eq!(fs::read(d.path("out")).unwrap(), b"new");
    assert_eq!(fs::read(d.path("sibling")).unwrap(), b"old");
    symlink("sibling", d.path("link")).unwrap();
    d.run(&["cp", "--remove-destination", "src", "link"], 0);
    assert!(!d.path("link").is_symlink());
    assert_eq!(fs::read(d.path("sibling")).unwrap(), b"old");
    d.run(&["cp", "--remove-destination", "src", "./src"], 1);
    assert_eq!(fs::read(d.path("src")).unwrap(), b"new");
    symlink("missing", d.path("dangling")).unwrap();
    d.run(&["cp", "-f", "src", "dangling"], 1);
    assert!(!d.path("missing").exists());
}

#[test]
fn cp_preserves_requested_hard_links_across_directories_and_operands() {
    let d = Scratch::new();
    fs::create_dir_all(d.path("src/sub")).unwrap();
    fs::write(d.path("src/a"), b"contents").unwrap();
    fs::hard_link(d.path("src/a"), d.path("src/sub/b")).unwrap();
    let ino = |name| d.path(name).metadata().unwrap().ino();
    d.run(&["cp", "-a", "src", "archive"], 0);
    assert_eq!(ino("archive/a"), ino("archive/sub/b"));
    assert_ne!(ino("src/a"), ino("archive/a"));
    d.run(&["cp", "-a", "--no-preserve=links", "src", "copies"], 0);
    assert_ne!(ino("copies/a"), ino("copies/sub/b"));
    fs::create_dir(d.path("flat")).unwrap();
    d.run(&["cp", "--preserve=links", "src/a", "src/sub/b", "flat"], 0);
    assert_eq!(ino("flat/a"), ino("flat/b"));
}

#[test]
fn cp_one_file_system_retains_mount_point_without_its_children() {
    let d = Scratch::new();
    let Some(other) = d.other_device() else {
        return;
    };
    fs::write(other.path("outside"), b"other device").unwrap();
    fs::create_dir(d.path("src")).unwrap();
    fs::write(d.path("src/inside"), b"same device").unwrap();
    symlink(&other.0, d.path("src/mount")).unwrap();
    d.run(&["cp", "-RLx", "src", "local"], 0);
    assert!(d.path("local/mount").is_dir());
    assert!(!d.path("local/mount/outside").exists());
    assert_eq!(fs::read(d.path("local/inside")).unwrap(), b"same device");
    d.run(&["cp", "-RL", "src", "all"], 0);
    assert_eq!(
        fs::read(d.path("all/mount/outside")).unwrap(),
        b"other device"
    );
}

#[test]
fn output_failures_set_status_and_report_an_error() {
    if !Path::new("/dev/full").exists() {
        return;
    }
    let d = Scratch::new();
    fs::write(d.path("f"), b"data\n").unwrap();
    for args in [
        &["readlink", "-f", "."][..],
        &["realpath", "."],
        &["stat", "-c", "%n", "."],
        &["mktemp", "-u"],
        &["du", "-s", "."],
        &["df", "."],
        &["find", ".", "-maxdepth", "0"],
        &["wc", "f"],
        &["cat", "f"],
        &["sed", "s/a/x/", "f"],
        &["mktemp", "file.XXX"],
        &["mktemp", "-d", "dir.XXX"],
        &["mkdir", "-v", "dir"],
        &["cp", "-v", "f", "copy"],
        &["mv", "-v", "copy", "dir"],
        &["install", "-v", "f", "installed"],
        &["ln", "-v", "installed", "another"],
        &["chmod", "-v", "600", "another"],
        &["rm", "-rv", "dir"],
    ] {
        let out = d
            .command(args)
            .stdout(
                fs::OpenOptions::new()
                    .write(true)
                    .open("/dev/full")
                    .unwrap(),
            )
            .output()
            .unwrap();
        let code = if args[0] == "sed" { 4 } else { 1 };
        assert_eq!(out.status.code(), Some(code), "{args:?}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("No space left on device"),
            "{args:?}: {out:?}"
        );
    }
    assert!(!d.path("dir").exists());
    assert_eq!(fs::read(d.path("another")).unwrap(), b"data\n");
    assert_eq!(fs::read_dir(&d.0).unwrap().count(), 3);
    d.run(&["find", ".", "-fprint", "/dev/full"], 1);
}

#[test]
fn install_uses_simple_and_numbered_backups() {
    let d = Scratch::new();
    fs::write(d.path("src"), b"new").unwrap();
    fs::write(d.path("out"), b"old").unwrap();
    let out = d.run(&["install", "-vb", "src", "out"], 0);
    assert_eq!(out.stdout, b"'src' -> 'out' (backup: 'out~')\n");
    assert_eq!(fs::read(d.path("out~")).unwrap(), b"old");
    assert_eq!(fs::read(d.path("out")).unwrap(), b"new");
    d.run(&["install", "-C", "-b", "src", "out"], 0);
    assert_eq!(fs::read(d.path("out~")).unwrap(), b"old");
    d.run(&["install", "-S", ".saved", "src", "out"], 0);
    assert_eq!(fs::read(d.path("out.saved")).unwrap(), b"new");
    d.run(&["install", "--backup=numbered", "src", "out"], 0);
    assert_eq!(fs::read(d.path("out.~1~")).unwrap(), b"new");
    fs::write(d.path("out.~7~"), b"previous").unwrap();
    fs::write(d.path("out"), b"changed").unwrap();
    d.run(&["install", "-b", "src", "out"], 0);
    assert_eq!(fs::read(d.path("out.~7~")).unwrap(), b"previous");
    assert_eq!(fs::read(d.path("out.~8~")).unwrap(), b"changed");
    d.run(&["install", "--backup=none", "src", "out"], 0);
    assert!(!d.path("out.~9~").exists());
}

#[test]
fn failed_install_preserves_original_destination_and_backup() {
    let d = Scratch::new();
    fs::write(d.path("src"), vec![b'x'; 4096]).unwrap();
    fs::write(d.path("out"), b"old").unwrap();
    fs::write(d.path("out~"), b"prior").unwrap();
    let out = limited_output(&d, &["install", "-b", "src", "out"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("File too large"));
    d.run(&["install", "-b", "out~", "out"], 1);
    d.run(&["install", "--backup=invalid", "src", "out"], 1);
    assert_eq!(fs::read(d.path("out")).unwrap(), b"old");
    assert_eq!(fs::read(d.path("out~")).unwrap(), b"prior");
    assert_eq!(fs::read_dir(&d.0).unwrap().count(), 3);
}

#[test]
fn ls_color_policy_and_suffixes_preserve_visible_column_widths() {
    let d = Scratch::new();
    fs::create_dir(d.path("dir")).unwrap();
    fs::write(d.path("a.TXT"), b"data").unwrap();
    symlink("dir", d.path("link")).unwrap();
    symlink("missing", d.path("bad")).unwrap();
    let listing = |option| {
        let out = d
            .command(&["ls", "-CF", "-w26", option])
            .env("LS_COLORS", "di=34:ln=target:or=31:*.txt=33")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        out.stdout
    };
    assert_eq!(listing("--color=auto"), listing("--color=never"));
    assert_eq!(listing("--color=never"), b"a.TXT  bad@  dir/  link@\n");
    assert_eq!(
        listing("--color=always"),
        b"\x1b[0m\x1b[33ma.TXT\x1b[0m  \x1b[31mbad\x1b[0m@  \x1b[34mdir\x1b[0m/  \x1b[34mlink\x1b[0m@\n"
    );
    let default = d
        .command(&["ls", "-1d", "--color", "dir"])
        .env("TERM", "xterm-256color")
        .output()
        .unwrap();
    assert!(default.status.success());
    assert_eq!(default.stdout, b"\x1b[0m\x1b[01;34mdir\x1b[0m\n");
}

#[test]
fn find_limits_traversal_per_operand_and_still_matches_mount_points() {
    let d = Scratch::new();
    let Some(other) = d.other_device() else {
        return;
    };
    fs::write(other.path("outside"), b"other device").unwrap();
    fs::create_dir(d.path("src")).unwrap();
    symlink(&other.0, d.path("src/mount")).unwrap();
    for flag in ["-xdev", "-mount"] {
        let out = d.run(&["find", "-L", "src", "src/mount", flag, "-print"], 0);
        assert_eq!(
            out.stdout,
            b"src\nsrc/mount\nsrc/mount\nsrc/mount/outside\n"
        );
    }
    let out = d.run(&["find", "-L", "src", "-depth", "-xdev"], 0);
    assert_eq!(out.stdout, b"src/mount\nsrc\n");
    let out = d.run(&["find", "-L", "src"], 0);
    assert_eq!(out.stdout, b"src\nsrc/mount\nsrc/mount/outside\n");
}

#[test]
fn traversal_options_operate_on_normal_subtrees_and_reject_invalid_modes() {
    let d = Scratch::new();
    fs::create_dir_all(d.path("src/sub")).unwrap();
    fs::write(d.path("src/sub/file"), b"data").unwrap();
    d.run(&["chmod", "-R", "--preserve-root", "700", "src"], 0);
    assert_eq!(
        d.path("src/sub/file").metadata().unwrap().mode() & 0o777,
        0o700
    );
    d.run(&["rm", "-rf", "--preserve-root=bad", "src"], 1);
    assert_eq!(fs::read(d.path("src/sub/file")).unwrap(), b"data");
    d.run(
        &[
            "rm",
            "-r",
            "--one-file-system",
            "--preserve-root=all",
            "src",
        ],
        0,
    );
    assert!(!d.path("src").exists());
}
