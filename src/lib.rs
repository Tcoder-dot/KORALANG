//! KORA 0.1: authority rules. Anything not listed is blocked.
use std::collections::HashMap;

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
