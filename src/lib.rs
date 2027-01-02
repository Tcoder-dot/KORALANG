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
    recipient_actions: HashMap<String, Vec<RecipientClause>>,
    helpers: HashMap<String, HelperRules>,
}

#[derive(Debug)]
struct HelperRules {
    actions: HashMap<String, ActionRule>,
    action_lines: HashMap<String, usize>,
}

impl HelperRules {
    fn new() -> Self {
        Self {
            actions: HashMap::new(),
            action_lines: HashMap::new(),
        }
    }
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

#[derive(Debug, Clone, PartialEq, Eq)]
enum RecipientPattern {
    Domain(String),
    Mailbox { local: String, domain: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RecipientClause {
    decision: Decision,
    pattern: RecipientPattern,
}

impl Rules {
    /// Unlisted actions are always blocked. Limited rules require an amount.
    pub fn decide(&self, action: &str) -> Decision {
        self.decide_with_amount(action, None)
    }

    /// Evaluate an action with an optional non-negative whole-number amount.
    pub fn decide_with_amount(&self, action: &str, amount: Option<u64>) -> Decision {
        if self.recipient_actions.contains_key(action) {
            return Decision::Never;
        }
        if self.daily_limit(action).is_some() {
            return Decision::Never;
        }
        self.decide_without_daily_limit(action, amount)
    }

    /// Evaluate a recipient-scoped action against every supplied recipient.
    /// An empty, malformed, or unlisted recipient set is denied.
    pub fn decide_with_recipients(&self, action: &str, recipients: &[String]) -> Decision {
        let Some(clauses) = self.recipient_actions.get(action) else {
            return Decision::Never;
        };
        if recipients.is_empty() {
            return Decision::Never;
        }

        recipients
            .iter()
            .map(|recipient| {
                let Ok(recipient) = parse_mailbox(recipient) else {
                    return Decision::Never;
                };
                let mut matched = false;
                let mut decision = Decision::Can;
                for clause in clauses {
                    if clause_matches(&clause.pattern, &recipient) {
                        matched = true;
                        decision = less_permissive(decision, clause.decision);
                    }
                }
                if matched {
                    decision
                } else {
                    Decision::Never
                }
            })
            .fold(Decision::Can, less_permissive)
    }

    /// Whether this action requires recipient data rather than an amount.
    pub fn requires_recipients(&self, action: &str) -> bool {
        self.recipient_actions.contains_key(action)
    }

    fn decide_without_daily_limit(&self, action: &str, amount: Option<u64>) -> Decision {
        self.actions
            .get(action)
            .copied()
            .map_or(Decision::Never, |rule| {
                decide_rule_without_daily_limit(rule, amount)
            })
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

fn valid_action_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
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
    let mut version_seen = false;
    let mut actions = HashMap::new();
    let mut recipient_actions = HashMap::new();
    let mut action_lines = HashMap::new();
    let mut helpers = HashMap::new();
    let mut current_helper: Option<String> = None;

    for (index, raw) in source.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = index + 1;
        let prefix_len = raw
            .bytes()
            .take_while(|byte| matches!(byte, b' ' | b'\t'))
            .count();
        let indentation = raw[..prefix_len]
            .bytes()
            .filter(|byte| *byte == b' ')
            .count();
        let has_leading_tab = raw[..prefix_len].contains('\t');
        let content = &raw[prefix_len..];
        let code = content.split('#').next().unwrap_or("");
        let words: Vec<&str> = code.split_whitespace().collect();
        if words.is_empty() {
            continue;
        }
        if agent.is_none() {
            if words[0] == "kora" {
                match words.as_slice() {
                    ["kora", "1"] if version_seen => {
                        return err(line, "the rule version may be declared only once")
                    }
                    ["kora", "1"] if indentation == 0 && !has_leading_tab => {
                        version_seen = true;
                        continue;
                    }
                    ["kora", "1"] => return err(line, "the version line must not be indented"),
                    ["kora", version] => {
                        return err(line, format!("unsupported rule version \"{version}\""))
                    }
                    _ => return err(line, "write the version line as: kora 1"),
                }
            }
            match words.as_slice() {
                ["agent", name] if valid_name(name) => agent = Some(name.to_string()),
                _ => return err(line, "the first line must be: agent <Name>"),
            }
            continue;
        }

        let starts_helper = words[0] == "helper";
        if let Some(name) = current_helper.clone() {
            if has_leading_tab {
                return err(line, format!("helper {name}: bad indentation"));
            }
            if indentation == 0 || (indentation == 2 && starts_helper) {
                current_helper = None;
            } else {
                if indentation == 4 && starts_helper {
                    return err(line, format!("helper {name}: helpers cannot be nested"));
                }
                if indentation != 4 {
                    return err(line, format!("helper {name}: bad indentation"));
                }
                if words[0] == "agent" {
                    return err(
                        line,
                        format!("helper {name}: agent declaration is not allowed"),
                    );
                }
                parse_and_insert_rule(&mut helpers, &name, &words, line)?;
                continue;
            }
        }

        if starts_helper {
            if indentation != 2 || has_leading_tab {
                let name = words.get(1).copied().unwrap_or("<unnamed>");
                return err(
                    line,
                    format!("helper {name}: declaration must be indented by two spaces"),
                );
            }
            let name = match words.as_slice() {
                ["helper", name] if valid_name(name) => *name,
                ["helper", name] => {
                    return err(line, format!("\"{name}\" is not a valid helper name"))
                }
                _ => return err(line, "write a helper declaration as: helper <Name>"),
            };
            if helpers.contains_key(name) {
                return err(line, format!("duplicate helper \"{name}\""));
            }
            helpers.insert(name.to_string(), HelperRules::new());
            current_helper = Some(name.to_string());
            continue;
        }
        if words[0] == "agent" {
            return err(line, "only one agent per file");
        }
        let action = words[0];
        if !valid_action_name(action) {
            return err(
                line,
                format!("\"{action}\" is not a valid action name (use letters, numbers and _)"),
            );
        }
        let recipient_rule = words.get(2) == Some(&"to");
        let rule = if recipient_rule {
            ActionRule::Plain(Decision::Never)
        } else {
            parse_rule(&words, line)?
        };
        if let Some(first) = action_lines.insert(action.to_string(), line) {
            return err(
                line,
                format!("\"{action}\" already has a rule on line {first}"),
            );
        }
        actions.insert(action.to_string(), rule);
        if recipient_rule {
            recipient_actions.insert(action.to_string(), parse_recipient_rule(&words, line)?);
        }
    }

    let agent = match agent {
        Some(agent) => agent,
        None => return err(1, "the file has no rules; start with: agent <Name>"),
    };
    for (helper_name, helper) in &helpers {
        for (action, helper_rule) in &helper.actions {
            let line = helper.action_lines[action];
            let Some(parent_rule) = actions.get(action) else {
                return err(
                    line,
                    format!("helper {helper_name} lists unknown action \"{action}\""),
                );
            };
            if rule_escalates(*parent_rule, *helper_rule) {
                return err(
                    line,
                    format!("helper {helper_name} allows more than parent rule for \"{action}\""),
                );
            }
        }
    }
    Ok(Rules {
        agent,
        actions,
        recipient_actions,
        helpers,
    })
}

fn parse_and_insert_rule(
    helpers: &mut HashMap<String, HelperRules>,
    helper_name: &str,
    words: &[&str],
    line: usize,
) -> Result<(), Error> {
    let action = words[0];
    if !valid_action_name(action) {
        return err(
            line,
            format!(
                "helper {helper_name}: \"{action}\" is not a valid action name (use letters, numbers and _)"
            ),
        );
    }
    if words.get(2) == Some(&"to") {
        return err(
            line,
            format!("helper {helper_name}: recipient rules are not supported for helpers"),
        );
    }
    let rule = parse_rule(words, line).map_err(|mut error| {
        error.message = format!("helper {helper_name}: {}", error.message);
        if !error.example.is_empty() {
            error.example = format!("    {}", error.example);
        }
        error
    })?;
    let helper = helpers.get_mut(helper_name).expect("active helper exists");
    if let Some(first) = helper.action_lines.insert(action.to_string(), line) {
        return err(
            line,
            format!("helper {helper_name}: \"{action}\" already has a rule on line {first}"),
        );
    }
    helper.actions.insert(action.to_string(), rule);
    Ok(())
}

fn parse_rule(words: &[&str], line: usize) -> Result<ActionRule, Error> {
    if let Some((index, suggestion)) = rule_typo(words) {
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
    Ok(match words {
        [_, decision] => ActionRule::Plain(parse_decision(decision, line)?),
        [_, "ask", limit] => ActionRule::Limited {
            can_limit: None,
            ask_limit: Some(parse_amount(limit, line)?),
            daily_limit: None,
        },
        [_, "can", can_limit, "ask", ask_limit, daily_limit, "a", "day"] => {
            let can_limit = parse_amount(can_limit.strip_suffix(',').unwrap_or(can_limit), line)?;
            let ask_limit = parse_amount(ask_limit.strip_suffix(',').unwrap_or(ask_limit), line)?;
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
            let can_limit = parse_amount(can_limit.strip_suffix(',').unwrap_or(can_limit), line)?;
            let ask_limit = parse_amount(ask_limit.strip_suffix(',').unwrap_or(ask_limit), line)?;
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
                format!("invalid rule for action \"{}\" near \"{word}\"", words[0]),
            );
        }
        _ => {
            return err(
                line,
                "write one action and a decision, like: send_email ask",
            )
        }
    })
}

fn parse_recipient_rule(words: &[&str], line: usize) -> Result<Vec<RecipientClause>, Error> {
    let mut clauses = Vec::new();
    let mut index = 1;
    loop {
        let decision_index = index;
        let decision_word = words
            .get(index)
            .ok_or_else(|| rule_error(line, "expected can, ask, or never to recipient"))?;
        let decision = parse_decision(decision_word, line).map_err(|mut error| {
            if let Some(suggestion) = decision_suggestion(decision_word) {
                error.example = words
                    .iter()
                    .enumerate()
                    .map(|(word_index, word)| {
                        if word_index == decision_index {
                            suggestion
                        } else {
                            word
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
            }
            error
        })?;
        index += 1;
        if words.get(index) != Some(&"to") {
            return err(line, "write a recipient clause as: can to <recipient>");
        }
        index += 1;
        let raw_pattern = words
            .get(index)
            .ok_or_else(|| rule_error(line, "recipient is missing after to"))?;
        let (pattern, has_separator) = match raw_pattern.strip_suffix(',') {
            Some(pattern) => (pattern, true),
            None => (*raw_pattern, false),
        };
        if pattern.is_empty() || pattern.contains(',') {
            return err(line, "write one recipient per clause");
        }
        clauses.push(RecipientClause {
            decision,
            pattern: parse_recipient_pattern(pattern, line)?,
        });
        index += 1;
        if index == words.len() {
            if has_separator {
                return err(line, "a recipient clause cannot end with a comma");
            }
            return Ok(clauses);
        }
        if !has_separator {
            return err(line, "separate recipient clauses with a comma");
        }
    }
}

fn rule_error(line: usize, message: &str) -> Error {
    Error {
        line,
        message: message.to_string(),
        bad_line: String::new(),
        example: String::new(),
    }
}

fn parse_recipient_pattern(value: &str, line: usize) -> Result<RecipientPattern, Error> {
    if let Some(domain) = value.strip_prefix('@') {
        return Ok(RecipientPattern::Domain(parse_domain(domain, line)?));
    }
    let Some((local, domain)) = value.split_once('@') else {
        return err(line, format!("invalid recipient \"{value}\""));
    };
    if domain.contains('@') || !valid_local_part(local) {
        return err(line, format!("invalid recipient \"{value}\""));
    }
    Ok(RecipientPattern::Mailbox {
        local: local.to_string(),
        domain: parse_domain(domain, line)?,
    })
}

fn parse_mailbox(value: &str) -> Result<RecipientPattern, ()> {
    if !value.is_ascii() {
        return Err(());
    }
    let Some((local, domain)) = value.split_once('@') else {
        return Err(());
    };
    if domain.contains('@') || !valid_local_part(local) {
        return Err(());
    }
    let domain = parse_domain(domain, 0).map_err(|_| ())?;
    Ok(RecipientPattern::Mailbox {
        local: local.to_string(),
        domain,
    })
}

fn valid_local_part(local: &str) -> bool {
    !local.is_empty()
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && local
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'-'))
}

fn parse_domain(value: &str, line: usize) -> Result<String, Error> {
    if value.is_empty() || value.ends_with('.') {
        return err(line, format!("invalid recipient domain \"{value}\""));
    }
    let domain = idna::domain_to_ascii(value)
        .map_err(|_| rule_error(line, &format!("invalid recipient domain \"{value}\"")))?;
    if domain.len() > 253
        || domain.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
    {
        return err(line, format!("invalid recipient domain \"{value}\""));
    }
    Ok(domain.to_ascii_lowercase())
}

fn clause_matches(pattern: &RecipientPattern, recipient: &RecipientPattern) -> bool {
    match (pattern, recipient) {
        (RecipientPattern::Domain(expected), RecipientPattern::Mailbox { domain, .. }) => {
            expected == domain
        }
        (
            RecipientPattern::Mailbox {
                local: expected_local,
                domain: expected_domain,
            },
            RecipientPattern::Mailbox { local, domain },
        ) => expected_local == local && expected_domain == domain,
        _ => false,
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

fn rule_escalates(parent: ActionRule, helper: ActionRule) -> bool {
    let parent_daily = rule_daily_limit(parent);
    let helper_daily = rule_daily_limit(helper);
    if matches!((parent_daily, helper_daily), (Some(parent), Some(helper)) if helper > parent) {
        return true;
    }

    let mut boundaries = vec![0];
    for rule in [parent, helper] {
        if let ActionRule::Limited {
            can_limit,
            ask_limit,
            ..
        } = rule
        {
            for limit in [can_limit, ask_limit].into_iter().flatten() {
                boundaries.push(limit);
                if let Some(next) = limit.checked_add(1) {
                    boundaries.push(next);
                }
            }
        }
    }
    boundaries.into_iter().any(|amount| {
        decision_rank(decide_rule_without_daily_limit(helper, Some(amount)))
            > decision_rank(decide_rule_without_daily_limit(parent, Some(amount)))
    })
}

fn rule_daily_limit(rule: ActionRule) -> Option<u64> {
    match rule {
        ActionRule::Limited { daily_limit, .. } => daily_limit,
        ActionRule::Plain(_) => None,
    }
}

fn decision_rank(decision: Decision) -> u8 {
    match decision {
        Decision::Never => 0,
        Decision::Ask => 1,
        Decision::Can => 2,
    }
}

fn less_permissive(left: Decision, right: Decision) -> Decision {
    if decision_rank(left) <= decision_rank(right) {
        left
    } else {
        right
    }
}

fn evaluate_rule(
    rule: Option<ActionRule>,
    amount: Option<u64>,
    used: u64,
) -> (Decision, Option<String>) {
    let Some(rule) = rule else {
        return (Decision::Never, Some("not listed".to_string()));
    };
    let base_decision = decide_rule_without_daily_limit(rule, amount);
    let Some(daily_limit) = rule_daily_limit(rule) else {
        return (base_decision, rule_reason_without_daily_limit(rule, amount));
    };
    let decision = decide_rule_with_daily_usage(rule, amount, used, daily_limit);
    let reason = if base_decision == Decision::Can && decision != Decision::Can {
        let remaining = daily_limit.saturating_sub(used);
        amount.map(|amount| format!("{amount} exceeds the remaining daily cap of {remaining}"))
    } else {
        rule_reason_without_daily_limit(rule, amount)
    };
    (decision, reason)
}

fn rule_reason_without_daily_limit(rule: ActionRule, amount: Option<u64>) -> Option<String> {
    match rule {
        ActionRule::Plain(Decision::Can) => None,
        ActionRule::Plain(Decision::Ask) => Some("rule requires approval".to_string()),
        ActionRule::Plain(Decision::Never) => Some("rule is never".to_string()),
        ActionRule::Limited {
            can_limit,
            ask_limit,
            ..
        } => match amount {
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

fn decide_rule_with_daily_usage(
    rule: ActionRule,
    amount: Option<u64>,
    used: u64,
    daily_limit: u64,
) -> Decision {
    let ActionRule::Limited {
        can_limit,
        ask_limit,
        ..
    } = rule
    else {
        return decide_rule_without_daily_limit(rule, amount);
    };
    match amount {
        Some(amount)
            if can_limit.is_some_and(|limit| amount <= limit)
                || (can_limit.is_none() && ask_limit.is_none()) =>
        {
            if amount <= daily_limit.saturating_sub(used) {
                Decision::Can
            } else if ask_limit.is_some_and(|limit| amount <= limit) {
                Decision::Ask
            } else {
                Decision::Never
            }
        }
        _ => decide_rule_without_daily_limit(rule, amount),
    }
}

fn decide_rule_without_daily_limit(rule: ActionRule, amount: Option<u64>) -> Decision {
    match rule {
        ActionRule::Plain(decision) => decision,
        ActionRule::Limited {
            can_limit,
            ask_limit,
            daily_limit,
        } => match amount {
            Some(amount)
                if can_limit.is_some_and(|limit| amount <= limit)
                    || (can_limit.is_none() && ask_limit.is_none() && daily_limit.is_some()) =>
            {
                Decision::Can
            }
            Some(amount) if ask_limit.is_some_and(|limit| amount <= limit) => Decision::Ask,
            _ => Decision::Never,
        },
    }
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
        &format!("Agent {}", rules.agent),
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
    decide_with_daily_limit_and_reason_as(source, rules_path, action, amount, None)
}

pub fn decide_with_daily_limit_and_reason_as(
    source: &str,
    rules_path: &Path,
    action: &str,
    amount: Option<u64>,
    helper_name: Option<&str>,
) -> Result<(Decision, Option<String>), ApprovalError> {
    let rules = parse(source).map_err(ApprovalError::Rules)?;
    let Some(helper_name) = helper_name else {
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
        return Ok((decision, reason));
    };
    let Some(helper) = rules.helpers.get(helper_name) else {
        return Ok((
            Decision::Never,
            Some(format!("unknown helper \"{helper_name}\"")),
        ));
    };
    let parent_rule = rules.actions.get(action);
    let helper_rule = helper.actions.get(action);
    let parent_daily = parent_rule.and_then(|rule| rule_daily_limit(*rule));
    let helper_daily = helper_rule.and_then(|rule| rule_daily_limit(*rule));
    let needs_totals = parent_daily.is_some() || helper_daily.is_some();
    let mut store = if needs_totals {
        Some(
            daily::TotalsLock::acquire(rules_path, daily::utc_day().map_err(ApprovalError::Daily)?)
                .map_err(ApprovalError::Daily)?,
        )
    } else {
        None
    };
    let parent_used = store.as_ref().map_or(0, |store| store.used(action));
    let helper_used = store
        .as_ref()
        .map_or(0, |store| store.helper_used(helper_name, action));
    let (parent_decision, parent_reason) = evaluate_rule(parent_rule.copied(), amount, parent_used);
    let (helper_decision, helper_reason) = evaluate_rule(helper_rule.copied(), amount, helper_used);
    let decision = less_permissive(parent_decision, helper_decision);
    let reason = match decision {
        Decision::Can => None,
        _ if decision_rank(helper_decision) <= decision_rank(parent_decision) => helper_reason
            .map(|reason| format!("helper {helper_name}: {reason}"))
            .or_else(|| Some(format!("not listed for helper {helper_name}"))),
        _ => parent_reason.map(|reason| format!("helper {helper_name}: parent rule: {reason}")),
    };
    if let Some(store) = store.take() {
        store.release().map_err(ApprovalError::Daily)?;
    }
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
    approve_with_daily_limit_and_reason_as(
        source,
        rules_path,
        action,
        amount,
        input,
        output,
        stdin_is_terminal,
        None,
    )
}

pub fn approve_with_daily_limit_and_reason_as<R: BufRead, W: Write>(
    source: &str,
    rules_path: &Path,
    action: &str,
    amount: Option<u64>,
    input: &mut R,
    output: &mut W,
    stdin_is_terminal: bool,
    helper_name: Option<&str>,
) -> Result<(Decision, Option<String>), ApprovalError> {
    approve_with_daily_limit_policy_and_reason_as(
        source,
        rules_path,
        action,
        amount,
        input,
        output,
        stdin_is_terminal,
        helper_name,
    )
    .map(|(_, result, reason)| (result, reason))
}

/// Evaluate and approve an action, preserving both the policy decision and
/// the final outcome after any interactive approval.
pub fn approve_with_daily_limit_policy_and_reason_as<R: BufRead, W: Write>(
    source: &str,
    rules_path: &Path,
    action: &str,
    amount: Option<u64>,
    input: &mut R,
    output: &mut W,
    stdin_is_terminal: bool,
    helper_name: Option<&str>,
) -> Result<(Decision, Decision, Option<String>), ApprovalError> {
    let rules = parse(source).map_err(ApprovalError::Rules)?;
    let Some(helper_name) = helper_name else {
        let Some(daily_limit) = rules.daily_limit(action) else {
            let decision = rules.decide_with_amount(action, amount);
            let reason = rules.reason_without_daily_limit(action, amount);
            let result = approve_decision(
                &format!("Agent {}", rules.agent),
                action,
                amount,
                decision,
                input,
                output,
                stdin_is_terminal,
            )?;
            return Ok((decision, result, reason));
        };

        let day = daily::utc_day().map_err(ApprovalError::Daily)?;
        let mut store =
            daily::TotalsLock::acquire(rules_path, day).map_err(ApprovalError::Daily)?;
        let used = store.used(action);
        let decision = rules.decide_with_daily_usage(action, amount, used, daily_limit);
        let reason = rules.reason_with_daily_usage(action, amount, used, daily_limit);
        if decision == Decision::Can {
            let amount = amount.expect("daily automatic approval requires an amount");
            store.record(action, amount).map_err(ApprovalError::Daily)?;
        }
        store.release().map_err(ApprovalError::Daily)?;

        let result = approve_decision(
            &format!("Agent {}", rules.agent),
            action,
            amount,
            decision,
            input,
            output,
            stdin_is_terminal,
        )?;
        return Ok((decision, result, reason));
    };
    let Some(helper) = rules.helpers.get(helper_name) else {
        return Ok((
            Decision::Never,
            Decision::Never,
            Some(format!("unknown helper \"{helper_name}\"")),
        ));
    };
    let parent_rule = rules.actions.get(action);
    let helper_rule = helper.actions.get(action);
    let parent_daily = parent_rule.and_then(|rule| rule_daily_limit(*rule));
    let helper_daily = helper_rule.and_then(|rule| rule_daily_limit(*rule));
    let needs_totals = parent_daily.is_some() || helper_daily.is_some();
    let mut store = if needs_totals {
        Some(
            daily::TotalsLock::acquire(rules_path, daily::utc_day().map_err(ApprovalError::Daily)?)
                .map_err(ApprovalError::Daily)?,
        )
    } else {
        None
    };
    let parent_used = store.as_ref().map_or(0, |store| store.used(action));
    let helper_used = store
        .as_ref()
        .map_or(0, |store| store.helper_used(helper_name, action));
    let (parent_decision, parent_reason) = evaluate_rule(parent_rule.copied(), amount, parent_used);
    let (helper_decision, helper_reason) = evaluate_rule(helper_rule.copied(), amount, helper_used);
    let decision = less_permissive(parent_decision, helper_decision);
    let reason = match decision {
        Decision::Can => None,
        _ if decision_rank(helper_decision) <= decision_rank(parent_decision) => helper_reason
            .map(|reason| format!("helper {helper_name}: {reason}"))
            .or_else(|| Some(format!("not listed for helper {helper_name}"))),
        _ => parent_reason.map(|reason| format!("helper {helper_name}: parent rule: {reason}")),
    };
    if decision == Decision::Can {
        let amount = amount.expect("limited automatic approval requires an amount");
        if let Some(store) = store.as_mut() {
            store
                .record_approval(
                    action,
                    amount,
                    parent_daily.is_some(),
                    Some(helper_name),
                    helper_daily.is_some(),
                )
                .map_err(ApprovalError::Daily)?;
        }
    }
    if let Some(store) = store.take() {
        store.release().map_err(ApprovalError::Daily)?;
    }
    let result = approve_decision(
        &format!("Helper {helper_name}"),
        action,
        amount,
        decision,
        input,
        output,
        stdin_is_terminal,
    )?;
    Ok((decision, result, reason))
}

impl Rules {
    fn reason_without_daily_limit(&self, action: &str, amount: Option<u64>) -> Option<String> {
        match self.actions.get(action) {
            Some(rule) => rule_reason_without_daily_limit(*rule, amount),
            None => Some("not listed".to_string()),
        }
    }

    fn reason_with_daily_usage(
        &self,
        action: &str,
        amount: Option<u64>,
        used: u64,
        daily_limit: u64,
    ) -> Option<String> {
        let Some(rule) = self.actions.get(action).copied() else {
            return Some("not listed".to_string());
        };
        if rule_daily_limit(rule) == Some(daily_limit) {
            evaluate_rule(Some(rule), amount, used).1
        } else {
            self.reason_without_daily_limit(action, amount)
        }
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
        self.actions
            .get(action)
            .copied()
            .map_or(Decision::Never, |rule| {
                if rule_daily_limit(rule) == Some(daily_limit) {
                    decide_rule_with_daily_usage(rule, amount, used, daily_limit)
                } else {
                    decide_rule_without_daily_limit(rule, amount)
                }
            })
    }
}

fn approve_decision<R: BufRead, W: Write>(
    requester: &str,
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
                    "{} requests action {} for amount {}.\nAllow once? [y/N] ",
                    requester, action, amount
                ),
                None => write!(
                    output,
                    "{} requests action {}.\nAllow once? [y/N] ",
                    requester, action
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
