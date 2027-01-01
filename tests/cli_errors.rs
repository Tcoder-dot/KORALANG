use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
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
            "koralang-cli-errors-{}-{unique}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn rules(&self, source: &str) -> PathBuf {
        let path = self.0.join("rules.kora");
        fs::write(&path, source).unwrap();
        path
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn run(args: &[&str], input: &str) -> Output {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_kora"))
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}

fn assert_exit(output: &Output, code: i32) {
    assert_eq!(output.status.code(), Some(code));
}

#[test]
fn file_errors_show_path_line_bad_line_problem_and_example() {
    for (rule, misspelling, suggestion, example) in [
        ("refund cna 50", "cna", "can", "refund can 50"),
        (
            "refund can 50, aks 500",
            "aks",
            "ask",
            "refund can 50, ask 500",
        ),
        (
            "refund cna 50, 100 a day",
            "cna",
            "can",
            "refund can 50, 100 a day",
        ),
        (
            "refund can 50, aks 500, 100 a day",
            "aks",
            "ask",
            "refund can 50, ask 500, 100 a day",
        ),
        ("send nevr", "nevr", "never", "send never"),
        ("send CAN", "CAN", "can", "send can"),
    ] {
        let directory = TestDir::new();
        let line = rule;
        let path = directory.rules(&format!("agent A\n{line}\n"));
        let output = run(&[path.to_str().unwrap()], "");

        assert_exit(&output, 1);
        assert_eq!(text(&output.stdout), "");
        assert_eq!(
            text(&output.stderr),
            format!(
                "{}, line 2: unknown word \"{misspelling}\". Did you mean \"{suggestion}\"?\n  bad line: {line}\n  example: {example}\n",
                path.display()
            )
        );
    }
}

#[test]
fn ask_and_never_reasons_go_to_stderr_without_changing_stdout_or_exit_codes() {
    let directory = TestDir::new();
    let path = directory.rules("agent A\nrefund can 50, ask 500\npay ask 200\ndelete never\n");

    let ask = run(&[path.to_str().unwrap(), "refund", "51"], "");
    assert_exit(&ask, 2);
    assert_eq!(text(&ask.stdout), "ask\n");
    assert_eq!(text(&ask.stderr), "51 is over the can limit of 50\n");

    let never = run(&[path.to_str().unwrap(), "refund", "501"], "");
    assert_exit(&never, 3);
    assert_eq!(text(&never.stdout), "never\n");
    assert_eq!(text(&never.stderr), "501 is over the ask limit of 500\n");

    let unlisted = run(&[path.to_str().unwrap(), "missing"], "");
    assert_exit(&unlisted, 3);
    assert_eq!(text(&unlisted.stdout), "never\n");
    assert_eq!(text(&unlisted.stderr), "not listed\n");

    let never_rule = run(&[path.to_str().unwrap(), "delete"], "");
    assert_exit(&never_rule, 3);
    assert_eq!(text(&never_rule.stdout), "never\n");
    assert_eq!(text(&never_rule.stderr), "rule is never\n");

    let missing_amount = run(&[path.to_str().unwrap(), "pay"], "");
    assert_exit(&missing_amount, 3);
    assert_eq!(text(&missing_amount.stdout), "never\n");
    assert_eq!(
        text(&missing_amount.stderr),
        "an amount is required for this limited rule\n"
    );
}

#[test]
fn exhausted_daily_cap_explains_the_denial() {
    let directory = TestDir::new();
    let path = directory.rules("agent A\nrefund can 200, 100 a day\n");
    let day = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / (24 * 60 * 60);
    fs::write(daily_path(&path), format!("{day}\nrefund 100\n")).unwrap();

    let output = run(&[path.to_str().unwrap(), "refund", "1"], "");

    assert_exit(&output, 3);
    assert_eq!(text(&output.stdout), "never\n");
    assert_eq!(
        text(&output.stderr),
        "1 exceeds the remaining daily cap of 0\n"
    );
}

#[test]
fn totals_and_lock_errors_name_the_failed_file_and_guidance() {
    let directory = TestDir::new();
    let path = directory.rules("agent A\nrefund can 200, 100 a day\n");
    let totals = daily_path(&path);
    let lock = appended_path(&totals, ".lock");

    fs::write(&totals, "broken\n").unwrap();
    let output = run(&[path.to_str().unwrap(), "refund", "1"], "");
    assert_exit(&output, 3);
    assert!(
        text(&output.stderr).contains(&format!("cannot read totals file {}:", totals.display()))
    );
    assert!(text(&output.stderr)
        .contains("check its format and read permissions; do not delete it just to reset the cap"));

    fs::remove_file(&totals).unwrap();
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();
    let output = run(&[path.to_str().unwrap(), "refund", "1"], "");
    assert_exit(&output, 3);
    assert!(text(&output.stderr).contains(&format!("cannot open lock file {}:", lock.display())));
    assert!(text(&output.stderr).contains("check that its directory exists and is writable"));
}

#[test]
fn noninteractive_approval_denial_prints_its_reason() {
    let directory = TestDir::new();
    let path = directory.rules("agent A\nsend ask\n");
    let output = run(&["approve", path.to_str().unwrap(), "send"], "");

    assert_exit(&output, 3);
    assert_eq!(text(&output.stdout), "");
    assert_eq!(text(&output.stderr), "rule requires approval\n");
}

fn daily_path(rules: &Path) -> PathBuf {
    appended_path(rules, ".kora-totals")
}

fn appended_path(path: &Path, suffix: &str) -> PathBuf {
    let mut value = path.as_os_str().to_owned();
    value.push(suffix);
    PathBuf::from(value)
}
