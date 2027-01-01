use koralang::{
    approve_with_daily_limit_and_reason_as, decide_with_daily_limit_and_reason_as, parse, Decision,
};
use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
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
            "koralang-delegation-{}-{unique}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn rules_path(&self) -> PathBuf {
        self.0.join("rules.kora")
    }

    fn write_rules(&self, source: &str) -> PathBuf {
        let path = self.rules_path();
        fs::write(&path, source).unwrap();
        path
    }

    fn totals(&self) -> String {
        fs::read_to_string(self.0.join("rules.kora.kora-totals")).unwrap()
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn helper_uses_only_listed_actions_and_is_capped_by_parent_rules() {
    let directory = TestDir::new();
    let source = "agent Boss\nrefund can 50, ask 500, 200 a day\nsend can\n  helper Intern\n    refund can 20, ask 100\n";
    let path = directory.write_rules(source);

    assert_eq!(
        decide_with_daily_limit_and_reason_as(source, &path, "refund", Some(20), Some("Intern"))
            .unwrap()
            .0,
        Decision::Can
    );
    assert_eq!(
        decide_with_daily_limit_and_reason_as(source, &path, "refund", Some(21), Some("Intern"))
            .unwrap()
            .0,
        Decision::Ask
    );
    assert_eq!(
        decide_with_daily_limit_and_reason_as(source, &path, "refund", Some(101), Some("Intern"))
            .unwrap()
            .0,
        Decision::Never
    );
    let (decision, reason) =
        decide_with_daily_limit_and_reason_as(source, &path, "send", None, Some("Intern")).unwrap();
    assert_eq!(decision, Decision::Never);
    assert_eq!(reason.as_deref(), Some("helper Intern: not listed"));

    let (decision, reason) =
        decide_with_daily_limit_and_reason_as(source, &path, "refund", Some(1), Some("Unknown"))
            .unwrap();
    assert_eq!(decision, Decision::Never);
    assert_eq!(reason.as_deref(), Some("unknown helper \"Unknown\""));
}

#[test]
fn delegation_escalations_and_malformed_helpers_reject_the_file() {
    let cases = [
        (
            "agent Boss\nrefund can 50\n  helper Intern\n    other can\n",
            "unknown action",
        ),
        (
            "agent Boss\nrefund can 50, ask 500\n  helper Intern\n    refund can 51, ask 500\n",
            "allows more than parent",
        ),
        (
            "agent Boss\nrefund can 50, ask 500\n  helper Intern\n    refund can 50, ask 501\n",
            "allows more than parent",
        ),
        (
            "agent Boss\nrefund can 50, ask 500, 100 a day\n  helper Intern\n    refund can 50, ask 500, 101 a day\n",
            "allows more than parent",
        ),
        (
            "agent Boss\nrefund ask\n  helper Intern\n    refund can\n",
            "allows more than parent",
        ),
        (
            "agent Boss\nrefund never\n  helper Intern\n    refund can\n",
            "allows more than parent",
        ),
        (
            "agent Boss\nrefund never\n  helper Intern\n    refund ask\n",
            "allows more than parent",
        ),
        (
            "agent Boss\nrefund can\n  helper Intern\n    refund can\n  helper Intern\n    refund can\n",
            "duplicate helper",
        ),
        (
            "agent Boss\nrefund can\n  helper Intern\n    refund can\n    helper Nested\n      refund can\n",
            "helpers cannot be nested",
        ),
        (
            "agent Boss\nrefund can\n    helper Intern\n      refund can\n",
            "helper Intern: declaration must be indented by two spaces",
        ),
        (
            "agent Boss\nrefund can\n  helper Intern\n   refund can\n",
            "bad indentation",
        ),
    ];

    for (source, expected) in cases {
        let error = parse(source).unwrap_err();
        assert!(
            error.message.contains(expected),
            "expected {expected:?} in {:?} for {source:?}",
            error.message
        );
    }
}

#[test]
fn helper_rule_errors_name_the_helper_and_keep_example_indentation() {
    let error =
        parse("agent Boss\nrefund can 50\n  helper Intern\n    refund cna 20\n").unwrap_err();

    assert!(error.message.contains("helper Intern"));
    assert!(error.message.contains("Did you mean \"can\"?"));
    assert_eq!(error.example, "    refund can 20");
}

#[test]
fn helper_prompt_names_helper_and_accepted_ask_is_not_counted() {
    let directory = TestDir::new();
    let source =
        "agent Boss\nrefund can 50, ask 500\n  helper Intern\n    refund can 20, ask 100\n";
    let path = directory.write_rules(source);
    let mut input = Cursor::new(b"yes\n");
    let mut output = Vec::new();

    let (decision, reason) = approve_with_daily_limit_and_reason_as(
        source,
        &path,
        "refund",
        Some(30),
        &mut input,
        &mut output,
        true,
        Some("Intern"),
    )
    .unwrap();

    assert_eq!(decision, Decision::Can);
    assert_eq!(
        String::from_utf8(output).unwrap(),
        "Helper Intern requests action refund for amount 30.\nAllow once? [y/N] "
    );
    assert_eq!(
        reason.as_deref(),
        Some("helper Intern: 30 is over the can limit of 20")
    );
    assert!(!directory.0.join("rules.kora.kora-totals").exists());
}

#[test]
fn parent_and_helper_daily_caps_update_together_or_not_at_all() {
    let directory = TestDir::new();
    let source = "agent Boss\nrefund can 100, ask 200, 200 a day\n  helper Intern\n    refund can 100, ask 200, 40 a day\n  helper Temp\n    refund can 100, ask 200\n";
    let path = directory.write_rules(source);

    assert_eq!(approve(source, &path, "Intern", 30), Decision::Can);
    assert_eq!(approve(source, &path, "Intern", 20), Decision::Never);
    assert_eq!(approve(source, &path, "Temp", 100), Decision::Can);

    let totals = directory.totals();
    assert!(totals.lines().any(|line| line == "refund 130"));
    assert!(totals.lines().any(|line| line == "helper Intern refund 30"));
    assert!(!totals.lines().any(|line| line == "helper Temp refund"));
}

#[test]
fn existing_parent_totals_are_preserved_when_helpers_start_using_caps() {
    let directory = TestDir::new();
    let source =
        "agent Boss\nrefund can 100, 200 a day\n  helper Intern\n    refund can 100, 50 a day\n";
    let path = directory.write_rules(source);
    let day = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / (24 * 60 * 60);
    fs::write(
        directory.0.join("rules.kora.kora-totals"),
        format!("{day}\nrefund 7\n"),
    )
    .unwrap();

    assert_eq!(approve(source, &path, "Intern", 10), Decision::Can);

    let totals = directory.totals();
    assert!(totals.lines().any(|line| line == "refund 17"));
    assert!(totals.lines().any(|line| line == "helper Intern refund 10"));
}

#[test]
fn two_helpers_share_the_parent_cap_but_keep_separate_helper_totals() {
    let directory = TestDir::new();
    let source = "agent Boss\nrefund can 100, ask 200, 100 a day\n  helper Intern\n    refund can 100, ask 200, 60 a day\n  helper Temp\n    refund can 100, ask 200, 60 a day\n";
    let path = directory.write_rules(source);

    assert_eq!(approve(source, &path, "Intern", 40), Decision::Can);
    assert_eq!(approve(source, &path, "Temp", 40), Decision::Can);
    assert_eq!(approve(source, &path, "Intern", 20), Decision::Can);
    assert_eq!(approve(source, &path, "Temp", 1), Decision::Never);

    let totals = directory.totals();
    assert!(totals.lines().any(|line| line == "refund 100"));
    assert!(totals.lines().any(|line| line == "helper Intern refund 60"));
    assert!(totals.lines().any(|line| line == "helper Temp refund 40"));
}

#[test]
fn parallel_helpers_cannot_bypass_the_shared_parent_daily_cap() {
    let directory = TestDir::new();
    let source = "agent Boss\nrefund can 100, ask 200, 100 a day\n  helper Intern\n    refund can 100, ask 200\n  helper Temp\n    refund can 100, ask 200\n";
    let path = directory.write_rules(source);
    let barrier = Arc::new(Barrier::new(3));
    let handles: Vec<_> = ["Intern", "Temp"]
        .into_iter()
        .map(|helper| {
            let path = path.clone();
            let source = source.to_string();
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                let mut input = Cursor::new(b"");
                let mut output = Vec::new();
                barrier.wait();
                approve_with_daily_limit_and_reason_as(
                    &source,
                    &path,
                    "refund",
                    Some(60),
                    &mut input,
                    &mut output,
                    false,
                    Some(helper),
                )
                .unwrap()
                .0
            })
        })
        .collect();
    barrier.wait();
    let decisions: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();

    assert_eq!(
        decisions
            .iter()
            .filter(|decision| **decision == Decision::Can)
            .count(),
        1
    );
    assert_eq!(
        decisions
            .iter()
            .filter(|decision| **decision == Decision::Never)
            .count(),
        1
    );
    assert!(directory.totals().lines().any(|line| line == "refund 60"));
}

#[test]
fn cli_as_option_selects_helper_and_unknown_helper_is_never() {
    let directory = TestDir::new();
    let source = "agent Boss\nrefund can 50\n  helper Intern\n    refund can 20\n";
    let path = directory.write_rules(source);

    let selected = Command::new(env!("CARGO_BIN_EXE_kora"))
        .args(["--as", "Intern", path.to_str().unwrap(), "refund", "30"])
        .output()
        .unwrap();
    assert_eq!(selected.status.code(), Some(3));
    assert_eq!(String::from_utf8(selected.stdout).unwrap(), "never\n");
    assert!(String::from_utf8(selected.stderr)
        .unwrap()
        .contains("helper Intern: 30 is over the can limit of 20"));

    let unknown = Command::new(env!("CARGO_BIN_EXE_kora"))
        .args(["--as", "Missing", path.to_str().unwrap(), "refund", "10"])
        .output()
        .unwrap();
    assert_eq!(unknown.status.code(), Some(3));
    assert_eq!(String::from_utf8(unknown.stdout).unwrap(), "never\n");
    assert!(String::from_utf8(unknown.stderr)
        .unwrap()
        .contains("unknown helper \"Missing\""));

    let approved = Command::new(env!("CARGO_BIN_EXE_kora"))
        .args([
            "approve",
            path.to_str().unwrap(),
            "refund",
            "10",
            "--as",
            "Intern",
        ])
        .output()
        .unwrap();
    assert_eq!(approved.status.code(), Some(0));
    assert!(approved.stdout.is_empty());
    assert!(approved.stderr.is_empty());

    let example_path = directory.0.join("example.kora");
    fs::write(&example_path, include_str!("../examples/rules.kora")).unwrap();
    let documented = Command::new(env!("CARGO_BIN_EXE_kora"))
        .args([
            "--as",
            "Intern",
            example_path.to_str().unwrap(),
            "refund",
            "20",
        ])
        .output()
        .unwrap();
    assert_eq!(documented.status.code(), Some(0));
    assert_eq!(String::from_utf8(documented.stdout).unwrap(), "can\n");
}

fn approve(source: &str, path: &PathBuf, helper: &str, amount: u64) -> Decision {
    let mut input = Cursor::new(b"");
    let mut output = Vec::new();
    approve_with_daily_limit_and_reason_as(
        source,
        path,
        "refund",
        Some(amount),
        &mut input,
        &mut output,
        false,
        Some(helper),
    )
    .unwrap()
    .0
}
