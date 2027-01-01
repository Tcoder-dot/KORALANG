use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "koralang-cli-commands-{}-{unique}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn run(&self, args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_kora"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap()
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn init_creates_starter_rules_and_never_overwrites() {
    let directory = TestDir::new();

    let created = directory.run(&["init"]);
    assert_eq!(created.status.code(), Some(0));
    let rules = fs::read_to_string(directory.0.join("rules.kora")).unwrap();
    assert!(rules.starts_with("agent Assistant\n"));
    assert!(rules.contains("read_file can"));
    assert!(rules.contains("write_file ask"));
    assert!(rules.contains("delete_file never"));

    let refused = directory.run(&["init"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("already exists"));
    assert_eq!(
        fs::read_to_string(directory.0.join("rules.kora")).unwrap(),
        rules
    );
}

#[test]
fn help_and_version_are_available() {
    let directory = TestDir::new();

    let help = directory.run(&["--help"]);
    assert_eq!(help.status.code(), Some(0));
    let help = String::from_utf8(help.stdout).unwrap();
    assert!(help.contains("kora init"));
    assert!(help.contains("kora proxy"));

    let version = directory.run(&["--version"]);
    assert_eq!(version.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(version.stdout).unwrap(),
        format!("kora {}\n", env!("CARGO_PKG_VERSION"))
    );
}
