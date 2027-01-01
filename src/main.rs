mod proxy;

use koralang::{
    approve_with_daily_limit_and_reason_as, decide_with_daily_limit_and_reason_as, parse,
    ApprovalError, Decision, Error,
};
use std::io::{self, IsTerminal};
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "usage:
  kora <rules.kora>            check the file
  kora [--as <helper>] <rules.kora> <action> [amount]   can, ask or never?
  kora approve [--as <helper>] <rules.kora> <action> [amount]  prompt for ask rules
exit codes: 0 = can / file ok / approved, 2 = ask, 3 = never / declined, 1 = error";

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "proxy") {
        return proxy::run(&args[1..]);
    }
    let is_approval = args.first().is_some_and(|arg| arg == "approve");
    if is_approval {
        args.remove(0);
    }
    let mut helper = None;
    let mut positional = Vec::new();
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--as" {
            if helper.is_some() || index + 1 >= args.len() {
                eprintln!("{USAGE}");
                return ExitCode::from(1);
            }
            helper = Some(args[index + 1].clone());
            index += 2;
        } else {
            positional.push(args[index].clone());
            index += 1;
        }
    }
    if (is_approval && !(2..=3).contains(&positional.len()))
        || (!is_approval && positional.len() > 3)
        || positional.is_empty()
        || (helper.is_some() && !is_approval && positional.len() == 1)
    {
        eprintln!("{USAGE}");
        return ExitCode::from(1);
    }
    let (path, action, amount_arg) = if is_approval {
        (&positional[0], Some(&positional[1]), positional.get(2))
    } else {
        (&positional[0], positional.get(1), positional.get(2))
    };
    let amount = match amount_arg.map(|value| parse_amount(value)).transpose() {
        Ok(amount) => amount,
        Err(message) => {
            if let Some(helper) = &helper {
                eprintln!("helper {helper}: {message}");
            } else {
                eprintln!("{message}");
            }
            return ExitCode::from(1);
        }
    };
    let source = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            if let Some(helper) = &helper {
                eprintln!("{path}: helper {helper}: cannot read file: {e}");
            } else {
                eprintln!("{path}: cannot read file: {e}");
            }
            return ExitCode::from(1);
        }
    };
    if is_approval {
        let stdin = io::stdin();
        let stdout = io::stdout();
        let stdin_is_terminal = stdin.is_terminal();
        return match approve_with_daily_limit_and_reason_as(
            &source,
            Path::new(path),
            action.expect("approval command requires an action"),
            amount,
            &mut stdin.lock(),
            &mut stdout.lock(),
            stdin_is_terminal,
            helper.as_deref(),
        ) {
            Ok((decision, reason)) => {
                if let Some(reason) = reason_for_result(decision, reason) {
                    eprintln!("{reason}");
                }
                match decision {
                    Decision::Can => ExitCode::SUCCESS,
                    Decision::Ask | Decision::Never => ExitCode::from(3),
                }
            }
            Err(ApprovalError::Rules(e)) => {
                report_rules_error(path, helper.as_deref(), e);
                ExitCode::from(1)
            }
            Err(ApprovalError::Daily(e)) => {
                report_runtime_error(path, helper.as_deref(), "cannot enforce daily limit", e);
                ExitCode::from(3)
            }
            Err(ApprovalError::Io(e)) => {
                if let Some(helper) = &helper {
                    eprintln!("helper {helper}: cannot display approval prompt: {e}");
                } else {
                    eprintln!("cannot display approval prompt: {e}");
                }
                ExitCode::from(1)
            }
        };
    }
    let Some(action) = action else {
        let rules = match parse(&source) {
            Ok(r) => r,
            Err(e) => {
                report_rules_error(path, helper.as_deref(), e);
                return ExitCode::from(1);
            }
        };
        println!("ok: agent {} has {} rule(s)", rules.agent, rules.len());
        return ExitCode::SUCCESS;
    };
    let (decision, reason) = match decide_with_daily_limit_and_reason_as(
        &source,
        Path::new(path),
        action,
        amount,
        helper.as_deref(),
    ) {
        Ok(result) => result,
        Err(ApprovalError::Rules(e)) => {
            report_rules_error(path, helper.as_deref(), e);
            return ExitCode::from(1);
        }
        Err(ApprovalError::Daily(e)) => {
            report_runtime_error(path, helper.as_deref(), "cannot enforce daily limit", e);
            return ExitCode::from(3);
        }
        Err(ApprovalError::Io(e)) => {
            if let Some(helper) = &helper {
                eprintln!("helper {helper}: cannot display approval prompt: {e}");
            } else {
                eprintln!("cannot display approval prompt: {e}");
            }
            return ExitCode::from(1);
        }
    };
    if let Some(reason) = reason {
        eprintln!("{reason}");
    }
    let (text, code) = match decision {
        Decision::Can => ("can", 0),
        Decision::Ask => ("ask", 2),
        Decision::Never => ("never", 3),
    };
    println!("{text}");
    ExitCode::from(code)
}

fn reason_for_result(decision: Decision, reason: Option<String>) -> Option<String> {
    match decision {
        Decision::Ask | Decision::Never => reason,
        Decision::Can => None,
    }
}

fn report_rules_error(path: &str, helper: Option<&str>, error: Error) {
    if let Some(helper) = helper {
        eprintln!(
            "{path}, helper {helper}, line {}: {}\n  bad line: {}\n  example: {}",
            error.line, error.message, error.bad_line, error.example
        );
    } else {
        eprintln!(
            "{path}, line {}: {}\n  bad line: {}\n  example: {}",
            error.line, error.message, error.bad_line, error.example
        );
    }
}

fn report_runtime_error(path: &str, helper: Option<&str>, message: &str, error: std::io::Error) {
    if let Some(helper) = helper {
        eprintln!("{path}: helper {helper}: {message}: {error}");
    } else {
        eprintln!("{path}: {message}: {error}");
    }
}

fn parse_amount(value: &str) -> Result<u64, String> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!(
            "invalid amount \"{value}\" (use a whole number 0 or more)"
        ));
    }
    value
        .parse()
        .map_err(|_| format!("amount \"{value}\" is too large"))
}

#[cfg(test)]
mod tests {
    use super::{parse_amount, reason_for_result};
    use koralang::Decision;

    #[test]
    fn parses_only_non_negative_whole_amounts_that_fit() {
        assert_eq!(parse_amount("0"), Ok(0));
        assert_eq!(parse_amount("500"), Ok(500));
        for invalid in ["", "-1", "1.5", "1x", "18446744073709551616"] {
            assert!(parse_amount(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn only_ask_and_never_results_report_reasons() {
        let reason = Some("rule requires approval".to_string());
        assert_eq!(reason_for_result(Decision::Can, reason.clone()), None);
        assert_eq!(reason_for_result(Decision::Ask, reason.clone()), reason);
        assert_eq!(
            reason_for_result(Decision::Never, Some("not listed".to_string())),
            Some("not listed".to_string())
        );
    }
}
