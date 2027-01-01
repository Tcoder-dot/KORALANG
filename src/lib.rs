//! KORA 0.1: authority rules. Anything not listed is blocked.
mod daily;

use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Can,
    Ask,
    Never,
}

#[derive(Debug)]
pub struct Rules {
    pub agent: String,
    actions: HashMap<String, ActionRule>,
}

#[derive(Debug, Clone, Copy)]
enum ActionRule {
    Plain(Decision),
    Limited {
        can_limit: Option<u64>,
        ask_limit: Option<u64>,
        daily_limit: Option<u64>,
    },
}

impl Rules {
    /// Unlisted actions are always blocked. Limited rules require an amount.
    pub fn decide(&self, action: &str) -> Decision {
        self.decide_with_amount(action, None)
    }

    /// Evaluate an action with an optional non-negative whole-number amount.
    pub fn decide_with_amount(&self, action: &str, amount: Option<u64>) -> Decision {
        if self.daily_limit(action).is_some() {
            return Decision::Never;
        }
        self.decide_without_daily_limit(action, amount)
    }

    fn decide_without_daily_limit(&self, action: &str, amount: Option<u64>) -> Decision {
        match self.actions.get(action) {
            Some(ActionRule::Plain(decision)) => *decision,
            Some(ActionRule::Limited {
                can_limit,
                ask_limit,
                daily_limit,
                ..
            }) => match amount {
                Some(amount)
                    if can_limit.is_some_and(|limit| amount <= limit)
                        || (can_limit.is_none()
                            && ask_limit.is_none()
                            && daily_limit.is_some()) =>
                {
                    Decision::Can
                }
                Some(amount) if ask_limit.is_some_and(|limit| amount <= limit) => Decision::Ask,
                _ => Decision::Never,
            },
            None => Decision::Never,
        }
    }

    pub fn len(&self) -> usize {
        self.actions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Error {
    pub line: usize,
    pub message: String,
    pub bad_line: String,
    pub example: String,
}

#[derive(Debug)]
pub enum ApprovalError {
    Rules(Error),
    Daily(io::Error),
    Io(io::Error),
}

impl std::fmt::Display for ApprovalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rules(error) => write!(
                f,
                "line {}: {}\n  {}\n  example: {}",
                error.line, error.message, error.bad_line, error.example
            ),
            Self::Daily(error) => write!(f, "daily limit: {error}"),
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ApprovalError {}

fn err<T>(line: usize, message: impl Into<String>) -> Result<T, Error> {
    Err(Error {
        line,
        message: message.into(),
        bad_line: String::new(),
        example: String::new(),
    })
}

fn valid_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Any error rejects the whole file, so a broken file allows nothing.
pub fn parse(source: &str) -> Result<Rules, Error> {
    parse_inner(source).map_err(|mut error| {
        error.bad_line = source
            .lines()
            .nth(error.line.saturating_sub(1))
            .unwrap_or("<empty file>")
            .trim_start_matches('\u{feff}')
            .to_string();
        let has_agent_before_error = source
            .lines()
            .take(error.line.saturating_sub(1))
            .map(|line| {
                line.trim_start_matches('\u{feff}')
                    .split('#')
                    .next()
                    .unwrap_or("")
            })
            .any(|line| {
                matches!(
                    line.split_whitespace().collect::<Vec<_>>().as_slice(),
                    ["agent", _]
                )
            });
        if error.example.is_empty() {
            error.example = if has_agent_before_error {
                "send_email ask".to_string()
            } else {
                "agent Assistant".to_string()
            };
        }
        error
    })
}

fn parse_inner(source: &str) -> Result<Rules, Error> {
    let mut agent: Option<String> = None;
    let mut actions = HashMap::new();
    let mut first_seen: HashMap<String, usize> = HashMap::new();

    for (index, raw) in source.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = index + 1;
        let code = raw.split('#').next().unwrap_or("");
        let words: Vec<&str> = code.split_whitespace().collect();
        if words.is_empty() {
            continue;
        }
        if agent.is_none() {
            match words.as_slice() {
                ["agent", name] if valid_name(name) => agent = Some(name.to_string()),
                _ => return err(line, "the first line must be: agent <Name>"),
            }
            continue;
        }
        if words[0] == "agent" {
            return err(line, "only one agent per file");
        }
        let action = words[0];
        if !valid_name(action) {
            return err(
                line,
                format!("\"{action}\" is not a valid action name (use letters, numbers and _)"),
            );
        }
        if let Some((index, suggestion)) = rule_typo(&words) {
            let misspelling = words[index].trim_end_matches(',');
            let example = words
                .iter()
                .enumerate()
                .map(|(word_index, word)| {
                    if word_index == index {
                        if word.ends_with(',') {
                            format!("{suggestion},")
                        } else {
                            suggestion.to_string()
                        }
                    } else {
                        (*word).to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            return Err(Error {
                line,
                message: format!("unknown word \"{misspelling}\". Did you mean \"{suggestion}\"?"),
                bad_line: String::new(),
                example,
            });
        }
        let rule = match words.as_slice() {
            [_, decision] => ActionRule::Plain(parse_decision(decision, line)?),
            [_, "ask", limit] => ActionRule::Limited {
                can_limit: None,
                ask_limit: Some(parse_amount(limit, line)?),
                daily_limit: None,
            },
            [_, "can", can_limit, "ask", ask_limit, daily_limit, "a", "day"] => {
                let can_limit =
                    parse_amount(can_limit.strip_suffix(',').unwrap_or(can_limit), line)?;
                let ask_limit =
                    parse_amount(ask_limit.strip_suffix(',').unwrap_or(ask_limit), line)?;
                let daily_limit =
                    parse_amount(daily_limit.strip_suffix(',').unwrap_or(daily_limit), line)?;
                if ask_limit <= can_limit {
                    return err(line, "ask limit must exceed can limit");
                }
                ActionRule::Limited {
                    can_limit: Some(can_limit),
                    ask_limit: Some(ask_limit),
                    daily_limit: Some(daily_limit),
                }
            }
            [_, "can", daily_limit, "a", "day"] | [_, "can,", daily_limit, "a", "day"] => {
                ActionRule::Limited {
                    can_limit: None,
                    ask_limit: None,
                    daily_limit: Some(parse_amount(
                        daily_limit.strip_suffix(',').unwrap_or(daily_limit),
                        line,
                    )?),
                }
            }
            [_, "can", can_limit, daily_limit, "a", "day"] => ActionRule::Limited {
                can_limit: Some(parse_amount(
                    can_limit.strip_suffix(',').unwrap_or(can_limit),
                    line,
                )?),
                ask_limit: None,
                daily_limit: Some(parse_amount(
                    daily_limit.strip_suffix(',').unwrap_or(daily_limit),
                    line,
                )?),
            },
            [_, "can", can_limit] => ActionRule::Limited {
                can_limit: Some(parse_amount(
                    can_limit.strip_suffix(',').unwrap_or(can_limit),
                    line,
                )?),
                ask_limit: None,
                daily_limit: None,
            },
            [_, "can", can_limit, "ask", ask_limit] => {
                let can_limit =
                    parse_amount(can_limit.strip_suffix(',').unwrap_or(can_limit), line)?;
                let ask_limit =
                    parse_amount(ask_limit.strip_suffix(',').unwrap_or(ask_limit), line)?;
                if ask_limit <= can_limit {
                    return err(line, "ask limit must exceed can limit");
                }
                ActionRule::Limited {
                    can_limit: Some(can_limit),
                    ask_limit: Some(ask_limit),
                    daily_limit: None,
                }
            }
            [_, word, ..] => {
                return err(
                    line,
                    format!("invalid rule for action \"{action}\" near \"{word}\""),
                );
            }
            _ => {
                return err(
                    line,
                    "write one action and a decision, like: send_email ask",
                )
            }
        };
        if let Some(first) = first_seen.insert(action.to_string(), line) {
            return err(
                line,
                format!("\"{action}\" already has a rule on line {first}"),
            );
        }
        actions.insert(action.to_string(), rule);
    }

    match agent {
        Some(agent) => Ok(Rules { agent, actions }),
        None => err(1, "the file has no rules; start with: agent <Name>"),
    }
}

fn rule_typo(words: &[&str]) -> Option<(usize, &'static str)> {
    [1, 3]
        .into_iter()
        .filter_map(|index| {
            words.get(index).and_then(|word| {
                let normalized = word.trim_end_matches(',');
                decision_suggestion(normalized)
                    .filter(|suggestion| normalized != *suggestion)
                    .map(|suggestion| (index, suggestion))
            })
        })
        .next()
}

fn decision_suggestion(word: &str) -> Option<&'static str> {
    match word.trim_end_matches(',').to_ascii_lowercase().as_str() {
        "can" | "cna" | "cn" | "allow" => Some("can"),
        "ask" | "aks" | "sak" => Some("ask"),
        "never" | "nevr" | "nver" | "neve" | "deny" | "block" => Some("never"),
        _ => None,
    }
}

fn parse_decision(word: &str, line: usize) -> Result<Decision, Error> {
    match word {
        "can" => Ok(Decision::Can),
        "ask" => Ok(Decision::Ask),
        "never" => Ok(Decision::Never),
        other => {
            let hint = match decision_suggestion(other) {
                Some(suggestion) => format!(" Did you mean \"{suggestion}\"?"),
                None => " Use can, ask or never.".to_string(),
            };
            err(line, format!("unknown word \"{other}\".{hint}"))
        }
    }
}

fn parse_amount(value: &str, line: usize) -> Result<u64, Error> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return err(
            line,
            format!("invalid amount \"{value}\" (use a whole number 0 or more)"),
        );
    }
    value.parse().map_err(|_| Error {
        line,
        message: format!("amount \"{value}\" is too large"),
        bad_line: String::new(),
        example: String::new(),
    })
}

/// Evaluate an action and prompt for one-time approval when its rule is `ask`.
/// The caller supplies whether input is a terminal so non-interactive callers
/// fail closed without displaying a prompt.
pub fn approve<R: BufRead, W: Write>(
    source: &str,
    action: &str,
    input: &mut R,
    output: &mut W,
    stdin_is_terminal: bool,
) -> Result<Decision, ApprovalError> {
    approve_with_amount(source, action, None, input, output, stdin_is_terminal)
}

/// Evaluate an action and include its amount in any one-time approval prompt.
pub fn approve_with_amount<R: BufRead, W: Write>(
    source: &str,
    action: &str,
    amount: Option<u64>,
    input: &mut R,
    output: &mut W,
    stdin_is_terminal: bool,
) -> Result<Decision, ApprovalError> {
    let rules = parse(source).map_err(ApprovalError::Rules)?;
    approve_decision(
        &rules.agent,
        action,
        amount,
        rules.decide_with_amount(action, amount),
        input,
        output,
        stdin_is_terminal,
    )
}

/// Evaluate a rules file using its daily totals; only an automatic `can`
/// updates those totals.
pub fn decide_with_daily_limit(
    source: &str,
    rules_path: &Path,
    action: &str,
    amount: Option<u64>,
) -> Result<Decision, ApprovalError> {
    decide_with_daily_limit_and_reason(source, rules_path, action, amount)
        .map(|(decision, _)| decision)
}

/// Evaluate an action using daily totals and return a human-readable reason
/// when the result is `ask` or `never`.
pub fn decide_with_daily_limit_and_reason(
    source: &str,
    rules_path: &Path,
    action: &str,
    amount: Option<u64>,
) -> Result<(Decision, Option<String>), ApprovalError> {
    let rules = parse(source).map_err(ApprovalError::Rules)?;
    let Some(daily_limit) = rules.daily_limit(action) else {
        let decision = rules.decide_with_amount(action, amount);
        return Ok((decision, rules.reason_without_daily_limit(action, amount)));
    };
    let day = daily::utc_day().map_err(ApprovalError::Daily)?;
    let store = daily::TotalsLock::acquire(rules_path, day).map_err(ApprovalError::Daily)?;
    let used = store.used(action);
    let decision = rules.decide_with_daily_usage(action, amount, used, daily_limit);
    let reason = rules.reason_with_daily_usage(action, amount, used, daily_limit);
    store.release().map_err(ApprovalError::Daily)?;
    Ok((decision, reason))
}

/// Evaluate a rules file and record an automatic approval within its daily cap.
pub fn approve_with_daily_limit<R: BufRead, W: Write>(
    source: &str,
    rules_path: &Path,
    action: &str,
    amount: Option<u64>,
    input: &mut R,
    output: &mut W,
    stdin_is_terminal: bool,
) -> Result<Decision, ApprovalError> {
    approve_with_daily_limit_and_reason(
        source,
        rules_path,
        action,
        amount,
        input,
        output,
        stdin_is_terminal,
    )
    .map(|(decision, _)| decision)
}

/// Evaluate and approve an action, returning a reason for any policy result
/// that requires approval or is denied.
pub fn approve_with_daily_limit_and_reason<R: BufRead, W: Write>(
    source: &str,
    rules_path: &Path,
    action: &str,
    amount: Option<u64>,
    input: &mut R,
    output: &mut W,
    stdin_is_terminal: bool,
) -> Result<(Decision, Option<String>), ApprovalError> {
    let rules = parse(source).map_err(ApprovalError::Rules)?;
    let Some(daily_limit) = rules.daily_limit(action) else {
        let decision = rules.decide_with_amount(action, amount);
        let reason = rules.reason_without_daily_limit(action, amount);
        let result = approve_decision(
            &rules.agent,
            action,
            amount,
            decision,
            input,
            output,
            stdin_is_terminal,
        )?;
        return Ok((result, reason));
    };

    let day = daily::utc_day().map_err(ApprovalError::Daily)?;
    let mut store = daily::TotalsLock::acquire(rules_path, day).map_err(ApprovalError::Daily)?;
    let used = store.used(action);
    let decision = rules.decide_with_daily_usage(action, amount, used, daily_limit);
    let reason = rules.reason_with_daily_usage(action, amount, used, daily_limit);
    if decision == Decision::Can {
        let amount = amount.expect("daily automatic approval requires an amount");
        store.record(action, amount).map_err(ApprovalError::Daily)?;
    }
    store.release().map_err(ApprovalError::Daily)?;

    let result = approve_decision(
        &rules.agent,
        action,
        amount,
        decision,
        input,
        output,
        stdin_is_terminal,
    )?;
    Ok((result, reason))
}

impl Rules {
    fn reason_without_daily_limit(&self, action: &str, amount: Option<u64>) -> Option<String> {
        match self.actions.get(action) {
            None => Some("not listed".to_string()),
            Some(ActionRule::Plain(Decision::Can)) => None,
            Some(ActionRule::Plain(Decision::Ask)) => Some("rule requires approval".to_string()),
            Some(ActionRule::Plain(Decision::Never)) => Some("rule is never".to_string()),
            Some(ActionRule::Limited {
                can_limit,
                ask_limit,
                ..
            }) => match amount {
                None => Some("an amount is required for this limited rule".to_string()),
                Some(amount) if can_limit.is_some_and(|limit| amount <= limit) => None,
                Some(amount) if ask_limit.is_some_and(|limit| amount <= limit) => {
                    Some(match can_limit {
                        Some(limit) => format!("{amount} is over the can limit of {limit}"),
                        None => "rule requires approval".to_string(),
                    })
                }
                Some(amount) => match ask_limit {
                    Some(limit) => Some(format!("{amount} is over the ask limit of {limit}")),
                    None => match can_limit {
                        Some(limit) => Some(format!("{amount} is over the can limit of {limit}")),
                        None => None,
                    },
                },
            },
        }
    }

    fn reason_with_daily_usage(
        &self,
        action: &str,
        amount: Option<u64>,
        used: u64,
        daily_limit: u64,
    ) -> Option<String> {
        let Some(amount) = amount else {
            return self.reason_without_daily_limit(action, amount);
        };
        let Some(ActionRule::Limited { can_limit, .. }) = self.actions.get(action) else {
            return self.reason_without_daily_limit(action, Some(amount));
        };
        if can_limit.is_some_and(|limit| amount > limit) {
            return self.reason_without_daily_limit(action, Some(amount));
        }
        let remaining = daily_limit.saturating_sub(used);
        if amount > remaining {
            return Some(format!(
                "{amount} exceeds the remaining daily cap of {remaining}"
            ));
        }
        None
    }

    fn daily_limit(&self, action: &str) -> Option<u64> {
        match self.actions.get(action) {
            Some(ActionRule::Limited { daily_limit, .. }) => *daily_limit,
            _ => None,
        }
    }

    fn decide_with_daily_usage(
        &self,
        action: &str,
        amount: Option<u64>,
        used: u64,
        daily_limit: u64,
    ) -> Decision {
        let Some(ActionRule::Limited {
            can_limit,
            ask_limit,
            ..
        }) = self.actions.get(action)
        else {
            return self.decide_without_daily_limit(action, amount);
        };
        match amount {
            Some(amount)
                if can_limit.is_some_and(|limit| amount <= limit)
                    || (can_limit.is_none() && ask_limit.is_none()) =>
            {
                if amount <= daily_limit.saturating_sub(used) {
                    Decision::Can
                } else {
                    ask_limit
                        .is_some_and(|limit| amount <= limit)
                        .then_some(Decision::Ask)
                        .unwrap_or(Decision::Never)
                }
            }
            _ => self.decide_without_daily_limit(action, amount),
        }
    }
}

fn approve_decision<R: BufRead, W: Write>(
    agent: &str,
    action: &str,
    amount: Option<u64>,
    decision: Decision,
    input: &mut R,
    output: &mut W,
    stdin_is_terminal: bool,
) -> Result<Decision, ApprovalError> {
    match decision {
        Decision::Can => Ok(Decision::Can),
        Decision::Never => Ok(Decision::Never),
        Decision::Ask if !stdin_is_terminal => Ok(Decision::Never),
        Decision::Ask => {
            match amount {
                Some(amount) => write!(
                    output,
                    "Agent {} requests action {} for amount {}.\nAllow once? [y/N] ",
                    agent, action, amount
                ),
                None => write!(
                    output,
                    "Agent {} requests action {}.\nAllow once? [y/N] ",
                    agent, action
                ),
            }
            .map_err(ApprovalError::Io)?;
            output.flush().map_err(ApprovalError::Io)?;

            let mut answer = String::new();
            if input.read_line(&mut answer).is_err() {
                return Ok(Decision::Never);
            }
            if matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                Ok(Decision::Can)
            } else {
                Ok(Decision::Never)
            }
        }
    }
}

#[cfg(test)]
mod approval_tests {
    use super::{approve, approve_with_amount, ApprovalError, Decision};
    use std::io::{self, BufRead, Cursor};

    fn run(
        source: &str,
        action: &str,
        answer: &str,
        terminal: bool,
    ) -> (Result<Decision, ApprovalError>, String) {
        let mut input = Cursor::new(answer.as_bytes());
        let mut output = Vec::new();
        let result = approve(source, action, &mut input, &mut output, terminal);
        (result, String::from_utf8(output).unwrap())
    }

    #[test]
    fn can_and_never_do_not_prompt() {
        for (action, expected) in [
            ("read", Decision::Can),
            ("delete", Decision::Never),
            ("other", Decision::Never),
        ] {
            let (result, prompt) = run(
                "agent Helper\nread can\ndelete never\n",
                action,
                "yes\n",
                true,
            );
            assert!(matches!(result, Ok(actual) if actual == expected));
            assert!(prompt.is_empty());
        }
    }

    #[test]
    fn ask_shows_agent_and_action_and_accepts_only_y_or_yes() {
        for answer in ["y\n", "Y\n", "yes\n", "YES\n", " YeS \n"] {
            let (result, prompt) = run("agent Helper\nsend ask\n", "send", answer, true);
            assert!(matches!(result, Ok(Decision::Can)), "{answer:?}");
            assert_eq!(
                prompt,
                "Agent Helper requests action send.\nAllow once? [y/N] "
            );
        }
    }

    #[test]
    fn amount_appears_in_the_approval_prompt() {
        let mut input = Cursor::new(b"yes\n");
        let mut output = Vec::new();
        let result = approve_with_amount(
            "agent Helper\nrefund can 50, ask 500\n",
            "refund",
            Some(51),
            &mut input,
            &mut output,
            true,
        );
        assert!(matches!(result, Ok(Decision::Can)));
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "Agent Helper requests action refund for amount 51.\nAllow once? [y/N] "
        );
    }

    #[test]
    fn ask_denies_other_answers_and_empty_input() {
        for answer in ["", "\n", "n\n", "no\n", "yeah\n"] {
            let (result, prompt) = run("agent Helper\nsend ask\n", "send", answer, true);
            assert!(matches!(result, Ok(Decision::Never)), "{answer:?}");
            assert!(prompt.ends_with("Allow once? [y/N] "));
        }
    }

    #[test]
    fn ask_without_terminal_does_not_prompt() {
        let (result, prompt) = run("agent Helper\nsend ask\n", "send", "yes\n", false);
        assert!(matches!(result, Ok(Decision::Never)));
        assert!(prompt.is_empty());
    }

    struct BrokenInput;

    impl BufRead for BrokenInput {
        fn fill_buf(&mut self) -> io::Result<&[u8]> {
            Err(io::Error::other("input failed"))
        }

        fn consume(&mut self, _: usize) {}
    }

    impl io::Read for BrokenInput {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("input failed"))
        }
    }

    #[test]
    fn ask_read_error_denies_after_prompt() {
        let mut input = BrokenInput;
        let mut output = Vec::new();
        let result = approve(
            "agent Helper\nsend ask\n",
            "send",
            &mut input,
            &mut output,
            true,
        );
        assert!(matches!(result, Ok(Decision::Never)));
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "Agent Helper requests action send.\nAllow once? [y/N] "
        );
    }

    #[test]
    fn invalid_rules_return_error_without_prompt() {
        let (result, prompt) = run("agent Helper\nsend maybe\n", "send", "yes\n", true);
        assert!(matches!(result, Err(ApprovalError::Rules(_))));
        assert!(prompt.is_empty());
    }

    #[test]
    fn approval_is_one_call_only() {
        let (first, _) = run("agent Helper\nsend ask\n", "send", "yes\n", true);
        let (second, _) = run("agent Helper\nsend ask\n", "send", "", true);
        assert!(matches!(first, Ok(Decision::Can)));
        assert!(matches!(second, Ok(Decision::Never)));
    }
}
