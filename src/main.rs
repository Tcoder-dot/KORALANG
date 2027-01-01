use koralang::{parse, Decision};
use std::process::ExitCode;

const USAGE: &str = "usage:
  kora <rules.kora>            check the file
  kora <rules.kora> <action>   can, ask or never?
exit codes: 0 = can / file ok, 2 = ask, 3 = never, 1 = error";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.len() > 2 {
        eprintln!("{USAGE}");
        return ExitCode::from(1);
    }
    let path = &args[0];
    let source = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{path}: cannot read file: {e}");
            return ExitCode::from(1);
        }
    };
    let rules = match parse(&source) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{path}, line {}: {}", e.line, e.message);
            return ExitCode::from(1);
        }
    };
    let Some(action) = args.get(1) else {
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
