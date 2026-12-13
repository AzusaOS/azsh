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
