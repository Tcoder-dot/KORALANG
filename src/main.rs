use koralang::{approve, parse, ApprovalError, Decision};
use std::io::{self, IsTerminal};
use std::process::ExitCode;

const USAGE: &str = "usage:
  kora <rules.kora>            check the file
  kora <rules.kora> <action>   can, ask or never?
  kora approve <rules.kora> <action>  prompt for ask rules
exit codes: 0 = can / file ok / approved, 2 = ask, 3 = never / declined, 1 = error";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let is_approval = args.first().is_some_and(|arg| arg == "approve");
    if args.is_empty() || (is_approval && args.len() != 3) || (!is_approval && args.len() > 2) {
        eprintln!("{USAGE}");
        return ExitCode::from(1);
    }
    let (path, action) = if is_approval {
        (&args[1], Some(&args[2]))
    } else {
        (&args[0], args.get(1))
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
        return match approve(
            &source,
            action.expect("approval command requires an action"),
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
            Err(ApprovalError::Io(e)) => {
                eprintln!("cannot display approval prompt: {e}");
                ExitCode::from(1)
            }
        };
    }
    let rules = match parse(&source) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{path}, line {}: {}", e.line, e.message);
            return ExitCode::from(1);
        }
    };
    let Some(action) = action else {
        println!("ok: agent {} has {} rule(s)", rules.agent, rules.len());
        return ExitCode::SUCCESS;
    };
    let (text, code) = match rules.decide(action) {
        Decision::Can => ("can", 0),
        Decision::Ask => ("ask", 2),
        Decision::Never => ("never", 3),
    };
    println!("{text}");
    ExitCode::from(code)
}
