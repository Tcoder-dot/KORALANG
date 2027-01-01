use koralang::{approve_with_daily_limit, decide_with_daily_limit, parse, ApprovalError, Decision};
use std::io::{self, IsTerminal};
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "usage:
  kora <rules.kora>            check the file
  kora <rules.kora> <action> [amount]   can, ask or never?
  kora approve <rules.kora> <action> [amount]  prompt for ask rules
exit codes: 0 = can / file ok / approved, 2 = ask, 3 = never / declined, 1 = error";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let is_approval = args.first().is_some_and(|arg| arg == "approve");
    if args.is_empty()
        || (is_approval && !(3..=4).contains(&args.len()))
        || (!is_approval && args.len() > 3)
    {
        eprintln!("{USAGE}");
        return ExitCode::from(1);
    }
    let (path, action, amount_arg) = if is_approval {
        (&args[1], Some(&args[2]), args.get(3))
    } else {
        (&args[0], args.get(1), args.get(2))
    };
    let amount = match amount_arg.map(|value| parse_amount(value)).transpose() {
        Ok(amount) => amount,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };
    let source = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{path}: cannot read file: {e}");
            return ExitCode::from(1);
        }
    };
    if is_approval {
        let stdin = io::stdin();
        let stdout = io::stdout();
        let stdin_is_terminal = stdin.is_terminal();
        return match approve_with_daily_limit(
            &source,
            Path::new(path),
            action.expect("approval command requires an action"),
            amount,
            &mut stdin.lock(),
            &mut stdout.lock(),
            stdin_is_terminal,
        ) {
            Ok(Decision::Can) => ExitCode::SUCCESS,
            Ok(Decision::Ask | Decision::Never) => ExitCode::from(3),
            Err(ApprovalError::Rules(e)) => {
                eprintln!("{path}, line {}: {}", e.line, e.message);
                ExitCode::from(1)
            }
            Err(ApprovalError::Daily(e)) => {
                eprintln!("{path}: cannot enforce daily limit: {e}");
                ExitCode::from(3)
            }
            Err(ApprovalError::Io(e)) => {
                eprintln!("cannot display approval prompt: {e}");
                ExitCode::from(1)
            }
        };
    }
    let Some(action) = action else {
        let rules = match parse(&source) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("{path}, line {}: {}", e.line, e.message);
                return ExitCode::from(1);
            }
        };
        println!("ok: agent {} has {} rule(s)", rules.agent, rules.len());
        return ExitCode::SUCCESS;
    };
    let decision = match decide_with_daily_limit(&source, Path::new(path), action, amount) {
        Ok(decision) => decision,
        Err(ApprovalError::Rules(e)) => {
            eprintln!("{path}, line {}: {}", e.line, e.message);
            return ExitCode::from(1);
        }
        Err(ApprovalError::Daily(e)) => {
            eprintln!("{path}: cannot enforce daily limit: {e}");
            return ExitCode::from(3);
        }
        Err(ApprovalError::Io(e)) => {
            eprintln!("cannot display approval prompt: {e}");
            return ExitCode::from(1);
        }
    };
    let (text, code) = match decision {
        Decision::Can => ("can", 0),
        Decision::Ask => ("ask", 2),
        Decision::Never => ("never", 3),
    };
    println!("{text}");
    ExitCode::from(code)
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
    use super::parse_amount;

    #[test]
    fn parses_only_non_negative_whole_amounts_that_fit() {
        assert_eq!(parse_amount("0"), Ok(0));
        assert_eq!(parse_amount("500"), Ok(500));
        for invalid in ["", "-1", "1.5", "1x", "18446744073709551616"] {
            assert!(parse_amount(invalid).is_err(), "{invalid:?}");
        }
    }
}
