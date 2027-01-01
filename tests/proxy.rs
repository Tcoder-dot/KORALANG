use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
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
            "koralang-proxy-{}-{unique}-{}",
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

    fn marker(&self) -> PathBuf {
        self.0.join("server-calls")
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn run_proxy(path: &Path, marker: &Path, input: &str, options: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kora"))
        .arg("proxy")
        .arg(path)
        .args(options)
        .arg("--")
        .arg("sh")
        .arg("-c")
        .arg(
            r#"while IFS= read -r line; do
printf '%s\n' "$line" >> "$1"
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{}}'
done"#,
        )
        .arg("fake-server")
        .arg(marker)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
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

fn call(id: u64, name: &str, args: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{name}","arguments":{args}}}}}"#
    )
}

#[test]
fn proxy_forwards_only_can_calls_and_rejects_bad_or_unapproved_messages() {
    let directory = TestDir::new();
    let path = directory.rules("agent Assistant\nread can 10, ask 20\nask_me ask\nblocked never\n");
    let marker = directory.marker();
    let messages = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"progress":1}}"#
            .to_string(),
        r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2}}"#
            .to_string(),
        call(3, "read", r#"{"amount":5}"#),
        call(4, "read", r#"{"amount":15}"#),
        call(5, "ask_me", "{}"),
        call(6, "blocked", "{}"),
        call(7, "unlisted", "{}"),
        call(8, "read", "{}"),
        call(9, "read", r#"{"amount":1.5}"#),
        r#"{"jsonrpc":"2.0","id":10,"method":"resources/list"}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"read","name":"blocked","arguments":{"amount":1}}}"#.to_string(),
        r#"[{"jsonrpc":"2.0","id":12,"method":"ping"}]"#.to_string(),
        "{bad json}".to_string(),
    ]
    .join("\n")
        + "\n";

    let output = run_proxy(&path, &marker, &messages, &["--amount", "read=amount"]);
    let reached = fs::read_to_string(marker).unwrap();

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        reached
            .lines()
            .filter(|line| line.contains(r#""method":"tools/call""#))
            .count(),
        1,
        "only the `can` call should reach the server: {reached}\nstderr: {}",
        text(&output.stderr)
    );
    assert!(reached.contains("notifications/initialized"));
    assert!(reached.contains("notifications/progress"));
    assert!(!reached.contains("notifications/cancelled"));
    assert!(reached.contains(r#""name":"read""#));
    assert!(reached.contains(r#""amount":5"#));
    let stdout = text(&output.stdout);
    assert!(stdout.contains(r#""isError":true"#));
    assert!(stdout.contains("Method not allowed by KORA"));
    let stderr = text(&output.stderr);
    assert!(stderr.contains("\"read\" can"));
    assert!(stderr.contains("\"read\" ask"));
    assert!(stderr.contains("\"ask_me\" ask"));
    assert!(stderr.contains("\"blocked\" never"));
    assert!(stderr.contains("\"unlisted\" never"));
    assert!(stderr.contains("rejected client JSON"));
    assert!(!stderr.contains("\"amount\""));
}

#[test]
fn proxy_applies_the_selected_helper_rules() {
    let directory = TestDir::new();
    let path = directory.rules("agent Assistant\nread can 10\n  helper Intern\n    read never\n");
    let marker = directory.marker();
    let output = run_proxy(
        &path,
        &marker,
        &format!("{}\n", call(1, "read", r#"{"amount":1}"#)),
        &["--as", "Intern", "--amount", "read=amount"],
    );

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(!marker.exists());
    assert!(text(&output.stdout).contains(r#""isError":true"#));
    assert!(text(&output.stdout).contains("helper Intern"));
}

#[test]
fn proxy_requires_mapped_amounts_to_be_whole_numbers() {
    let directory = TestDir::new();
    let path = directory.rules("agent Assistant\nread can 10\n");
    let marker = directory.marker();
    let input = format!(
        "{}\n{}\n{}\n",
        call(1, "read", r#"{"amount":-1}"#),
        call(2, "read", r#"{"amount":"1"}"#),
        call(3, "read", r#"{"amount":1}"#)
    );
    let output = run_proxy(&path, &marker, &input, &["--amount", "read=amount"]);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        fs::read_to_string(marker)
            .unwrap()
            .matches(r#""method":"tools/call""#)
            .count(),
        1
    );
    assert!(text(&output.stdout).contains("must be a whole number"));
}

#[test]
fn proxy_records_automatic_approvals_in_daily_totals() {
    let directory = TestDir::new();
    let path = directory.rules("agent Assistant\nread can 10, 5 a day\n");
    let marker = directory.marker();
    let input = format!(
        "{}\n{}\n",
        call(1, "read", r#"{"amount":3}"#),
        call(2, "read", r#"{"amount":3}"#)
    );
    let output = run_proxy(&path, &marker, &input, &["--amount", "read=amount"]);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        fs::read_to_string(marker)
            .unwrap()
            .matches(r#""method":"tools/call""#)
            .count(),
        1
    );
    assert!(text(&output.stdout).contains("remaining daily cap"));
}

#[test]
fn proxy_logs_ask_as_ask_while_blocking_the_call() {
    let directory = TestDir::new();
    let path = directory.rules("agent Assistant\nwrite_file ask\n");
    let marker = directory.marker();
    let output = run_proxy(
        &path,
        &marker,
        &format!("{}\n", call(1, "write_file", r#"{"path":"blocked.txt"}"#)),
        &[],
    );

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(!marker.exists());
    assert!(text(&output.stdout).contains(r#""isError":true"#));
    assert!(text(&output.stderr).contains("\"write_file\" ask"));
    assert!(!text(&output.stderr).contains("\"write_file\" never"));
}

#[test]
fn proxy_accepts_punctuated_tool_names_with_daily_totals() {
    let directory = TestDir::new();
    let path = directory.rules("agent Assistant\nfilesystem.read-file can 10, 5 a day\n");
    let marker = directory.marker();
    let input = format!(
        "{}\n{}\n",
        call(1, "filesystem.read-file", r#"{"amount":3}"#),
        call(2, "filesystem.read-file", r#"{"amount":3}"#)
    );
    let output = run_proxy(
        &path,
        &marker,
        &input,
        &["--amount", "filesystem.read-file=amount"],
    );

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        fs::read_to_string(marker)
            .unwrap()
            .matches(r#""method":"tools/call""#)
            .count(),
        1
    );
    assert!(text(&output.stdout).contains("remaining daily cap"));
}

#[test]
fn invalid_rules_do_not_start_server() {
    let directory = TestDir::new();
    let path = directory.rules("agent Assistant\nread maybe\n");
    let marker = directory.marker();
    let output = run_proxy(&path, &marker, "", &[]);

    assert_eq!(output.status.code(), Some(1));
    assert!(!marker.exists());
    assert!(text(&output.stderr).contains("line 2"));
    assert!(text(&output.stderr).contains("bad line: read maybe"));
}

#[test]
fn recipient_rule_examples_have_expected_decisions_and_blocked_calls_never_reach_server() {
    let directory = TestDir::new();
    let path =
        directory.rules("agent MailAgent\nsend_email can to @acme.com, ask to bob@other.com\n");
    let marker = directory.marker();
    let examples = [
        (r#"{"to":"alice@acme.com"}"#, "can"),
        (r#"{"to":"bob@other.com"}"#, "ask"),
        (r#"{"to":"eve@elsewhere.test"}"#, "never"),
        (r#"{"to":"alice@sub.acme.com"}"#, "never"),
        (r#"{"to":["alice@acme.com","bob@other.com"]}"#, "ask"),
        (
            r#"{"to":["alice@acme.com"],"cc":["eve@elsewhere.test"]}"#,
            "never",
        ),
        (r#"{"to":"bob@other.com","cc":"alice@acme.com"}"#, "ask"),
        (r#"{"bcc":"alice@acme.com"}"#, "can"),
        (r#"{"subject":"No recipient"}"#, "never"),
        (r#"{"to":[]}"#, "never"),
        (r#"{"to":42}"#, "never"),
        (r#"{"to":"not-an-address"}"#, "never"),
        (
            r#"{"to":"alice@acme.com","from":"alice@acme.com"}"#,
            "never",
        ),
        (
            r#"{"to":"alice@acme.com","subject":"Hello","body":"Hi"}"#,
            "can",
        ),
        (r#"{"to":"ALICE@ACME.COM"}"#, "can"),
    ];
    let input = examples
        .iter()
        .enumerate()
        .map(|(index, (arguments, _))| call(index as u64 + 1, "send_email", arguments))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let output = run_proxy(
        &path,
        &marker,
        &input,
        &[
            "--to",
            "send_email=to,cc,bcc",
            "--safe",
            "send_email=subject,body",
        ],
    );

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let forwarded = fs::read_to_string(marker).unwrap();
    let forwarded_ids: Vec<_> = forwarded
        .lines()
        .map(|line| {
            serde_json::from_str::<serde_json::Value>(line).unwrap()["id"]
                .as_u64()
                .unwrap()
        })
        .collect();
    let expected_can_ids: Vec<_> = examples
        .iter()
        .enumerate()
        .filter_map(|(index, (_, decision))| (*decision == "can").then_some(index as u64 + 1))
        .collect();
    assert_eq!(forwarded_ids, expected_can_ids);
    assert_eq!(
        text(&output.stdout).matches(r#""isError":true"#).count(),
        11
    );
    let stderr = text(&output.stderr);
    let logged_decisions: Vec<_> = stderr
        .lines()
        .filter_map(|line| line.strip_prefix("kora proxy: \"send_email\" "))
        .collect();
    let expected_decisions: Vec<_> = examples.iter().map(|(_, decision)| *decision).collect();
    assert_eq!(logged_decisions, expected_decisions);
}

#[test]
fn recipient_parser_rejects_malformed_single_string_addresses_before_forwarding() {
    let directory = TestDir::new();
    let path = directory.rules("agent MailAgent\nsend_email can to @acme.com\n");
    let marker = directory.marker();
    let invalid = [
        r#"{"to":"a@acme.com, eve@evil.com"}"#,
        r#"{"to":"eve%evil.com@acme.com"}"#,
        r#"{"to":"a@evil.com@acme.com"}"#,
        r#"{"to":"a@acme.com."}"#,
        r#"{"to":"\"a\"@acme.com"}"#,
        r#"{"to":"a@bücher.example"}"#,
    ];
    let input = invalid
        .iter()
        .enumerate()
        .map(|(index, arguments)| call(index as u64 + 1, "send_email", arguments))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let output = run_proxy(&path, &marker, &input, &["--to", "send_email=to"]);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(!marker.exists(), "malformed recipients reached the server");
    assert_eq!(text(&output.stdout).matches(r#""isError":true"#).count(), 6);
    assert_eq!(
        text(&output.stderr).matches("\"send_email\" never").count(),
        6
    );
}

#[test]
fn recipient_rule_without_to_mapping_is_blocked_before_forwarding() {
    let directory = TestDir::new();
    let path = directory.rules("agent MailAgent\nsend_email can to @acme.com\n");
    let marker = directory.marker();
    let output = run_proxy(
        &path,
        &marker,
        &format!("{}\n", call(1, "send_email", r#"{"to":"a@acme.com"}"#)),
        &[],
    );

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(!marker.exists());
    assert!(text(&output.stdout).contains(r#""isError":true"#));
    assert!(text(&output.stderr).contains("\"send_email\" never"));
}

#[test]
fn recipient_rule_with_selected_helper_is_never_and_never_reaches_server() {
    let directory = TestDir::new();
    let path = directory.rules(
        "agent MailAgent\nsend_email can to @acme.com\n  helper Intern\n    send_email never\n",
    );
    let marker = directory.marker();
    let output = run_proxy(
        &path,
        &marker,
        &format!("{}\n", call(1, "send_email", r#"{"to":"a@acme.com"}"#)),
        &["--as", "Intern", "--to", "send_email=to"],
    );

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(
        !marker.exists(),
        "the helper's recipient call reached the server"
    );
    assert!(text(&output.stdout).contains(r#""isError":true"#));
    assert!(text(&output.stderr).contains("\"send_email\" never"));
}

#[test]
fn recipient_proxy_rejects_amount_mapping_for_to_rule() {
    let directory = TestDir::new();
    let path = directory.rules("agent MailAgent\nsend_email can to @acme.com\n");
    let marker = directory.marker();
    let output = run_proxy(&path, &marker, "", &["--amount", "send_email=amount"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(!marker.exists());
    assert!(text(&output.stderr).contains("cannot be combined with --to"));
}

#[test]
fn recipient_proxy_rejects_undeclared_and_non_scalar_safe_fields() {
    let directory = TestDir::new();
    let path = directory.rules("agent MailAgent\nsend_email can to @acme.com\n");
    let marker = directory.marker();
    let input = [
        r#"{"to":"a@acme.com","options":{"to":"eve@evil.com"}}"#,
        r#"{"to":"a@acme.com","subject":{"to":"eve@evil.com"}}"#,
        r#"{"to":"a@acme.com","subject":null}"#,
    ]
    .iter()
    .enumerate()
    .map(|(index, arguments)| call(index as u64 + 1, "send_email", arguments))
    .collect::<Vec<_>>()
    .join("\n")
        + "\n";
    let output = run_proxy(
        &path,
        &marker,
        &input,
        &[
            "--to",
            "send_email=to,cc,bcc",
            "--safe",
            "send_email=subject",
        ],
    );

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(!marker.exists(), "unsafe arguments reached the server");
    assert_eq!(text(&output.stdout).matches(r#""isError":true"#).count(), 3);
}
