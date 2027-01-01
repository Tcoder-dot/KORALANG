use koralang::{parse, Decision};

const GOOD: &str = "# office helper\nagent Assistant\n\nread_email   can\nsend_email   ask   # needs a yes\ndelete_files never\n";

#[test]
fn decides_listed_actions() {
    let r = parse(GOOD).unwrap();
    assert_eq!(r.decide("read_email"), Decision::Can);
    assert_eq!(r.decide("send_email"), Decision::Ask);
    assert_eq!(r.decide("delete_files"), Decision::Never);
}

#[test]
fn enforces_per_action_amount_limits_at_each_boundary() {
    let rules = parse("agent A\nrefund can 50, ask 500\npay ask 200\n").unwrap();

    for (action, amount, expected) in [
        ("refund", None, Decision::Never),
        ("refund", Some(50), Decision::Can),
        ("refund", Some(51), Decision::Ask),
        ("refund", Some(500), Decision::Ask),
        ("refund", Some(501), Decision::Never),
        ("pay", None, Decision::Never),
        ("pay", Some(0), Decision::Ask),
        ("pay", Some(200), Decision::Ask),
        ("pay", Some(201), Decision::Never),
    ] {
        assert_eq!(
            rules.decide_with_amount(action, amount),
            expected,
            "{action} {amount:?}"
        );
    }
}

#[test]
fn plain_rules_apply_to_any_amount() {
    let rules = parse("agent A\nalways can\nconfirm ask\nblocked never\n").unwrap();
    for amount in [None, Some(0), Some(50), Some(u64::MAX)] {
        assert_eq!(rules.decide_with_amount("always", amount), Decision::Can);
        assert_eq!(rules.decide_with_amount("confirm", amount), Decision::Ask);
        assert_eq!(rules.decide_with_amount("blocked", amount), Decision::Never);
    }
}

#[test]
fn blocks_unlisted_and_lookalikes() {
    let r = parse(GOOD).unwrap();
    for a in ["pay", "Read_email", "read_email ", "read_emails", ""] {
        assert_eq!(r.decide(a), Decision::Never, "{a:?}");
    }
}

#[test]
fn typo_gets_a_hint() {
    let e = parse("agent A\n\nsend cna\n").unwrap_err();
    assert_eq!(e.line, 3);
    assert!(e.message.contains("Did you mean \"can\"?"));
}

#[test]
fn rejects_bad_files() {
    for bad in [
        "",
        "read can",
        "agent A\nx can\nx never",
        "agent A\nx CAN",
        "agent A\nx can ask",
        "agent A\nagent B",
        "agent A\nre-ad can",
        "agent A\ngood can\nbroken",
        "agent A\nrefund can 50, ask 50",
        "agent A\nrefund can 51, ask 50",
        "agent A\nrefund can 50, ask 500000000000000000000000000000",
        "agent A\nrefund ask -1",
        "agent A\nrefund can 50",
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn handles_windows_files() {
    let r = parse("\u{feff}agent A\r\nread can\r\n").unwrap();
    assert_eq!(r.decide("read"), Decision::Can);
}
