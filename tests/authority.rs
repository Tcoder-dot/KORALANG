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
        "agent A\nre@ad can",
        "agent A\ngood can\nbroken",
        "agent A\nrefund can 50, ask 50",
        "agent A\nrefund can 51, ask 50",
        "agent A\nrefund can 50, ask 500000000000000000000000000000",
        "agent A\nrefund ask -1",
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn handles_windows_files() {
    let r = parse("\u{feff}agent A\r\nread can\r\n").unwrap();
    assert_eq!(r.decide("read"), Decision::Can);
}

#[test]
fn accepts_mcp_action_names_with_dots_and_hyphens() {
    let rules = parse("agent Assistant\nfilesystem.read-file can\n").unwrap();
    assert_eq!(rules.decide("filesystem.read-file"), Decision::Can);
}

#[test]
fn evaluates_recipient_rules_and_requires_every_recipient_to_match() {
    let rules =
        parse("agent MailAgent\nsend_email can to @acme.com, ask to bob@other.com\n").unwrap();
    assert!(rules.requires_recipients("send_email"));
    assert_eq!(
        rules.decide_with_recipients("send_email", &["alice@acme.com".to_string()]),
        Decision::Can
    );
    assert_eq!(
        rules.decide_with_recipients("send_email", &["bob@other.com".to_string()]),
        Decision::Ask
    );
    assert_eq!(
        rules.decide_with_recipients(
            "send_email",
            &["alice@acme.com".to_string(), "bob@other.com".to_string()]
        ),
        Decision::Ask
    );
    assert_eq!(
        rules.decide_with_recipients(
            "send_email",
            &[
                "alice@acme.com".to_string(),
                "eve@elsewhere.test".to_string()
            ]
        ),
        Decision::Never
    );
    assert_eq!(
        rules.decide_with_recipients("send_email", &["alice@sub.acme.com".to_string()]),
        Decision::Never
    );
    assert_eq!(
        rules.decide_with_recipients("send_email", &["ALICE@ACME.COM".to_string()]),
        Decision::Can
    );
    assert_eq!(
        rules.decide_with_recipients("send_email", &[]),
        Decision::Never
    );
    assert_eq!(rules.decide("send_email"), Decision::Never);
    assert_eq!(
        rules.decide_with_amount("send_email", Some(1)),
        Decision::Never
    );
}

#[test]
fn rejects_malformed_recipient_rules_and_helper_recipient_rules() {
    for bad in [
        "agent A\nsend can to a%evil.com@acme.com\n",
        "agent A\nsend can to a@evil.com@acme.com\n",
        "agent A\nsend can to a@acme.com.\n",
        "agent A\nsend can to \"a\"@acme.com\n",
        "agent A\nsend can to a..b@acme.com\n",
        "agent A\nsend can to a@acme.com,\n",
        "agent A\nsend can to a@acme.com ask to b@acme.com\n",
        "agent A\nsend can to a@acme.com\nsend never\n",
        "agent A\nsend can 10 to a@acme.com\n",
        "agent A\nsend can to a@acme.com\n  helper Intern\n    send can to a@acme.com\n",
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn canonicalizes_idna_domains_without_matching_lookalikes() {
    let rules = parse("agent A\nsend can to @bücher.example\n").unwrap();
    assert_eq!(
        rules.decide_with_recipients("send", &["a@xn--bcher-kva.example".to_string()]),
        Decision::Can
    );
    assert_eq!(
        rules.decide_with_recipients("send", &["a@bucher.example".to_string()]),
        Decision::Never
    );
}

#[test]
fn recipient_rule_typos_keep_the_recipient_rule_shape_in_the_example() {
    let error = parse("agent A\nsend_email can to @acme.com, aks to bob@other.com\n").unwrap_err();
    assert!(error.message.contains("Did you mean \"ask\"?"));
    assert_eq!(
        error.example,
        "send_email can to @acme.com, ask to bob@other.com"
    );
}

#[test]
fn overlapping_recipient_clauses_take_the_most_restrictive_decision() {
    let rules =
        parse("agent A\nsend can to @acme.com, ask to alice@acme.com, never to blocked@acme.com\n")
            .unwrap();
    assert_eq!(
        rules.decide_with_recipients("send", &["alice@acme.com".to_string()]),
        Decision::Ask
    );
    assert_eq!(
        rules.decide_with_recipients("send", &["blocked@acme.com".to_string()]),
        Decision::Never
    );
}

#[test]
fn optional_rule_version_preserves_legacy_decisions() {
    let legacy_source = include_str!("../examples/rules.kora");
    let versioned_source = format!("kora 1\n{legacy_source}");
    let legacy = parse(legacy_source).unwrap();
    let versioned = parse(&versioned_source).unwrap();

    assert_eq!(legacy.agent, versioned.agent);
    assert_eq!(legacy.len(), versioned.len());
    for (action, amount) in [
        ("read_email", None),
        ("send_email", None),
        ("delete_files", None),
        ("refund", None),
        ("refund", Some(0)),
        ("refund", Some(50)),
        ("refund", Some(51)),
        ("refund", Some(500)),
        ("refund", Some(501)),
    ] {
        assert_eq!(
            legacy.decide_with_amount(action, amount),
            versioned.decide_with_amount(action, amount),
            "{action} {amount:?}"
        );
    }
}

#[test]
fn accepts_only_supported_rule_version_and_rejects_duplicate_headers() {
    let versioned = parse("# versioned rules\nkora 1\nagent A\nread can\n").unwrap();
    assert_eq!(versioned.decide("read"), Decision::Can);

    for (source, expected) in [
        (
            "kora 2\nagent A\nread can\n",
            "unsupported rule version \"2\"",
        ),
        (
            "kora 0\nagent A\nread can\n",
            "unsupported rule version \"0\"",
        ),
        (
            "kora 1\nkora 1\nagent A\nread can\n",
            "the rule version may be declared only once",
        ),
        (
            "kora 1 extra\nagent A\nread can\n",
            "version line as: kora 1",
        ),
        ("  kora 1\nagent A\nread can\n", "must not be indented"),
    ] {
        let error = parse(source).unwrap_err();
        assert!(error.message.contains(expected), "{source:?}: {error:?}");
    }
}
