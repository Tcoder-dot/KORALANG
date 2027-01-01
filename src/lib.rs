//! KORA 0.1: authority rules. Anything not listed is blocked.
use std::collections::HashMap;
use std::io::{self, BufRead, Write};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Can,
    Ask,
    Never,
}

#[derive(Debug)]
pub struct Rules {
    pub agent: String,
    actions: HashMap<String, Decision>,
}

impl Rules {
    /// Unlisted actions are always blocked.
    pub fn decide(&self, action: &str) -> Decision {
        self.actions.get(action).copied().unwrap_or(Decision::Never)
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
}

#[derive(Debug)]
pub enum ApprovalError {
    Rules(Error),
    Io(io::Error),
}

impl std::fmt::Display for ApprovalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rules(error) => write!(f, "line {}: {}", error.line, error.message),
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ApprovalError {}

fn err<T>(line: usize, message: impl Into<String>) -> Result<T, Error> {
    Err(Error { line, message: message.into() })
}

fn valid_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Any error rejects the whole file, so a broken file allows nothing.
pub fn parse(source: &str) -> Result<Rules, Error> {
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
        if words.len() != 2 {
            return err(line, "write one action and one word, like: send_email ask");
        }
        let (action, word) = (words[0], words[1]);
        if !valid_name(action) {
            return err(line, format!("\"{action}\" is not a valid action name (use letters, numbers and _)"));
        }
        let decision = match word {
            "can" => Decision::Can,
            "ask" => Decision::Ask,
            "never" => Decision::Never,
            other => {
                let hint = match other.to_ascii_lowercase().as_str() {
                    "cna" | "cn" | "can" | "allow" => " Did you mean \"can\"?",
                    "aks" | "sak" | "ask" => " Did you mean \"ask\"?",
                    "nver" | "neve" | "never" | "deny" | "block" => " Did you mean \"never\"?",
                    _ => " Use can, ask or never.",
                };
                return err(line, format!("unknown word \"{other}\".{hint}"));
            }
        };
        if let Some(first) = first_seen.insert(action.to_string(), line) {
            return err(line, format!("\"{action}\" already has a rule on line {first}"));
        }
        actions.insert(action.to_string(), decision);
    }

    match agent {
        Some(agent) => Ok(Rules { agent, actions }),
        None => err(1, "the file has no rules; start with: agent <Name>"),
    }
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
    let rules = parse(source).map_err(ApprovalError::Rules)?;
    match rules.decide(action) {
        Decision::Can => Ok(Decision::Can),
        Decision::Never => Ok(Decision::Never),
        Decision::Ask if !stdin_is_terminal => Ok(Decision::Never),
        Decision::Ask => {
            write!(
                output,
                "Agent {} requests action {}.\nAllow once? [y/N] ",
                rules.agent, action
            )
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
    use super::{approve, ApprovalError, Decision};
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
