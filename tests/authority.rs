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
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn handles_windows_files() {
    let r = parse("\u{feff}agent A\r\nread can\r\n").unwrap();
    assert_eq!(r.decide("read"), Decision::Can);
}
