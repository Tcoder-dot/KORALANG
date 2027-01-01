use koralang::{approve_with_daily_limit_policy_and_reason_as, parse, ApprovalError, Decision};
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Number, Value};
use std::collections::HashSet;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::process::{ChildStdin, Command, ExitCode, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

const USAGE: &str = "usage:
  kora proxy rules.kora [--as Name] [--amount tool=field] -- <server cmd>";

enum InputEvent {
    ClientLine(io::Result<String>),
    ServerLine(io::Result<String>),
    ClientEof,
    ServerEof,
}

pub fn run(args: &[String]) -> ExitCode {
    match run_inner(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("kora proxy: {error}");
            ExitCode::from(1)
        }
    }
}

fn run_inner(args: &[String]) -> io::Result<()> {
    let (rules_path, helper, amount_fields, command) = parse_args(args)?;
    let source = std::fs::read_to_string(&rules_path).map_err(|error| {
        io::Error::other(format!("{rules_path}: cannot read rules file: {error}"))
    })?;
    parse(&source).map_err(|error| {
        io::Error::other(format!(
            "{rules_path}, line {}: {}\n  bad line: {}\n  example: {}",
            error.line, error.message, error.bad_line, error.example
        ))
    })?;

    let mut child = Command::new(&command[0])
        .args(&command[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| io::Error::other(format!("cannot start server: {error}")))?;
    let child_stdin = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("server stdin is unavailable"))?;
    let child_stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("server stdout is unavailable"))?;

    let (sender, receiver) = mpsc::channel();
    spawn_client_reader(sender.clone());
    spawn_server_reader(sender, child_stdout);
    let result = relay(
        receiver,
        child_stdin,
        &source,
        &rules_path,
        helper.as_deref(),
        &amount_fields,
    );
    if result.is_err() {
        let _ = child.kill();
    }
    child.wait()?;
    result
}

fn parse_args(
    args: &[String],
) -> io::Result<(String, Option<String>, Vec<(String, String)>, Vec<String>)> {
    if args.is_empty() {
        return Err(io::Error::other(USAGE));
    }
    let rules_path = args[0].clone();
    let mut helper = None;
    let mut amount_fields = Vec::new();
    let mut index = 1;
    while index < args.len() && args[index] != "--" {
        match args[index].as_str() {
            "--as" if helper.is_none() && index + 1 < args.len() => {
                helper = Some(args[index + 1].clone());
                index += 2;
            }
            "--amount" if index + 1 < args.len() => {
                let mapping = &args[index + 1];
                let Some((tool, field)) = mapping.split_once('=') else {
                    return Err(io::Error::other(format!(
                        "invalid amount mapping \"{mapping}\"; use tool=field"
                    )));
                };
                if tool.is_empty() || field.is_empty() || field.contains('=') {
                    return Err(io::Error::other(format!(
                        "invalid amount mapping \"{mapping}\"; use tool=field"
                    )));
                }
                if amount_fields.iter().any(|(existing, _)| existing == tool) {
                    return Err(io::Error::other(format!(
                        "duplicate amount mapping for tool \"{tool}\""
                    )));
                }
                amount_fields.push((tool.to_string(), field.to_string()));
                index += 2;
            }
            _ => return Err(io::Error::other(USAGE)),
        }
    }
    if index >= args.len() || args[index] != "--" || index + 1 >= args.len() {
        return Err(io::Error::other(USAGE));
    }
    Ok((
        rules_path,
        helper,
        amount_fields,
        args[index + 1..].to_vec(),
    ))
}

fn spawn_client_reader(sender: Sender<InputEvent>) {
    thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            if sender.send(InputEvent::ClientLine(line)).is_err() {
                return;
            }
        }
        let _ = sender.send(InputEvent::ClientEof);
    });
}

fn spawn_server_reader(sender: Sender<InputEvent>, stdout: std::process::ChildStdout) {
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if sender.send(InputEvent::ServerLine(line)).is_err() {
                return;
            }
        }
        let _ = sender.send(InputEvent::ServerEof);
    });
}

fn relay(
    receiver: Receiver<InputEvent>,
    child_stdin: ChildStdin,
    source: &str,
    rules_path: &str,
    helper: Option<&str>,
    amount_fields: &[(String, String)],
) -> io::Result<()> {
    let mut server_input = Some(BufWriter::new(child_stdin));
    let mut stdout = io::BufWriter::new(io::stdout().lock());
    let mut server_requests = HashSet::new();
    while let Ok(event) = receiver.recv() {
        match event {
            InputEvent::ClientLine(Err(error)) => return Err(error),
            InputEvent::ClientLine(Ok(line)) => {
                let message = match parse_json(&line) {
                    Ok(value) => value,
                    Err(error) => {
                        eprintln!("kora proxy: rejected client JSON: {error}");
                        write_json(&mut stdout, &rpc_error(Value::Null, -32700, "Parse error"))?;
                        continue;
                    }
                };
                if message.is_array() {
                    write_json(
                        &mut stdout,
                        &rpc_error(Value::Null, -32600, "Batch requests are not supported"),
                    )?;
                    continue;
                }
                if let Some(id) = message.get("id") {
                    if message.get("method").is_none() {
                        if server_requests.remove(&id.to_string()) {
                            write_to_server(&mut server_input, &message)?;
                        } else {
                            eprintln!("kora proxy: blocked unmatched client response");
                        }
                        continue;
                    }
                }
                let method = message.get("method").and_then(Value::as_str);
                let id = message.get("id");
                if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
                    || method.is_none()
                    || id.is_some_and(|id| !(id.is_string() || id.is_number()))
                {
                    if let Some(id) = id {
                        write_json(
                            &mut stdout,
                            &rpc_error(id.clone(), -32600, "Invalid Request"),
                        )?;
                    }
                    continue;
                }
                let method = method.unwrap();
                if id.is_none() {
                    if matches!(
                        method,
                        "notifications/initialized" | "notifications/progress"
                    ) {
                        write_to_server(&mut server_input, &message)?;
                    } else {
                        eprintln!("kora proxy: blocked client notification {method:?}");
                    }
                    continue;
                }
                if method == "tools/call" {
                    let id = id.unwrap().clone();
                    let (tool_name, amount) = match tool_call(&message, amount_fields) {
                        Ok((tool, amount)) => (tool, amount),
                        Err((tool, reason)) => {
                            log_decision(&tool, "never");
                            write_json(&mut stdout, &tool_error(id, &reason))?;
                            continue;
                        }
                    };
                    let mut input = io::Cursor::new(Vec::<u8>::new());
                    let mut prompt = Vec::new();
                    let result = approve_with_daily_limit_policy_and_reason_as(
                        source,
                        std::path::Path::new(rules_path),
                        &tool_name,
                        amount,
                        &mut input,
                        &mut prompt,
                        false,
                        helper,
                    );
                    match result {
                        Ok((policy_decision, Decision::Can, _)) => {
                            log_decision(&tool_name, decision_name(policy_decision));
                            write_to_server(&mut server_input, &message)?;
                        }
                        Ok((policy_decision, _, reason)) => {
                            log_decision(&tool_name, decision_name(policy_decision));
                            let reason = reason.unwrap_or_else(|| "blocked by policy".to_string());
                            write_json(&mut stdout, &tool_error(id, &reason))?;
                        }
                        Err(ApprovalError::Rules(error)) => {
                            log_decision(&tool_name, "never");
                            write_json(
                                &mut stdout,
                                &tool_error(id, &format!("invalid rules: {}", error.message)),
                            )?;
                        }
                        Err(ApprovalError::Daily(error)) => {
                            log_decision(&tool_name, "never");
                            write_json(
                                &mut stdout,
                                &tool_error(id, &format!("cannot enforce daily limit: {error}")),
                            )?;
                        }
                        Err(ApprovalError::Io(error)) => return Err(error),
                    }
                    continue;
                }
                if matches!(method, "initialize" | "ping" | "tools/list") {
                    write_to_server(&mut server_input, &message)?;
                } else {
                    write_json(
                        &mut stdout,
                        &rpc_error(id.unwrap().clone(), -32601, "Method not allowed by KORA"),
                    )?;
                }
            }
            InputEvent::ServerLine(Err(error)) => return Err(error),
            InputEvent::ServerLine(Ok(line)) => {
                let message = match parse_json(&line) {
                    Ok(value) => value,
                    Err(error) => {
                        eprintln!("kora proxy: rejected server JSON: {error}");
                        continue;
                    }
                };
                if message.get("method").is_some() && message.get("id").is_some() {
                    if let Some(id) = message.get("id") {
                        server_requests.insert(id.to_string());
                    }
                }
                write_json(&mut stdout, &message)?;
            }
            InputEvent::ClientEof => {
                drop(server_input.take());
            }
            InputEvent::ServerEof => break,
        }
    }
    if let Some(server_input) = server_input.as_mut() {
        server_input.flush()?;
    }
    stdout.flush()
}

fn write_to_server(
    server_input: &mut Option<BufWriter<ChildStdin>>,
    message: &Value,
) -> io::Result<()> {
    let server_input = server_input
        .as_mut()
        .ok_or_else(|| io::Error::other("client input ended before server forwarding"))?;
    write_json(server_input, message)
}

fn tool_call(
    message: &Value,
    amount_fields: &[(String, String)],
) -> Result<(String, Option<u64>), (String, String)> {
    let params = message
        .get("params")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            (
                "<unknown>".to_string(),
                "missing tool parameters".to_string(),
            )
        })?;
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| ("<unknown>".to_string(), "missing tool name".to_string()))?
        .to_string();
    let mapping = amount_fields.iter().find(|(tool, _)| tool == &name);
    let amount = if let Some((_, field)) = mapping {
        let value = params
            .get("arguments")
            .and_then(Value::as_object)
            .and_then(|arguments| arguments.get(field))
            .ok_or_else(|| {
                (
                    name.clone(),
                    format!("amount field \"{field}\" is missing or unclear"),
                )
            })?;
        Some(value.as_u64().ok_or_else(|| {
            (
                name.clone(),
                format!("amount field \"{field}\" must be a whole number 0 or more"),
            )
        })?)
    } else {
        None
    };
    Ok((name, amount))
}

fn decision_name(decision: Decision) -> &'static str {
    match decision {
        Decision::Can => "can",
        Decision::Ask => "ask",
        Decision::Never => "never",
    }
}

fn log_decision(tool: &str, decision: &str) {
    eprintln!("kora proxy: {tool:?} {decision}");
}

fn tool_error(id: Value, reason: &str) -> Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "content": [{"type": "text", "text": reason}],
            "isError": true
        }
    })
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message}
    })
}

fn write_json(writer: &mut impl Write, message: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *writer, message).map_err(io::Error::other)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

fn parse_json(line: &str) -> Result<Value, serde_json::Error> {
    let mut deserializer = serde_json::Deserializer::from_str(line);
    let value = StrictValue::deserialize(&mut deserializer)?.0;
    deserializer.end()?;
    Ok(value)
}

struct StrictValue(Value);

impl<'de> Deserialize<'de> for StrictValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct StrictVisitor;

        impl<'de> Visitor<'de> for StrictVisitor {
            type Value = StrictValue;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a JSON value without duplicate object keys")
            }

            fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Bool(value)))
            }

            fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Number(Number::from(value))))
            }

            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Number(Number::from(value))))
            }

            fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Number::from_f64(value)
                    .map(Value::Number)
                    .map(StrictValue)
                    .ok_or_else(|| E::custom("non-finite number"))
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(StrictValue(Value::String(value.to_string())))
            }

            fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::String(value)))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Null))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Null))
            }

            fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                let mut values = Vec::new();
                while let Some(StrictValue(value)) = sequence.next_element()? {
                    values.push(value);
                }
                Ok(StrictValue(Value::Array(values)))
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut values = Map::new();
                while let Some((key, StrictValue(value))) =
                    map.next_entry::<String, StrictValue>()?
                {
                    if values.contains_key(&key) {
                        return Err(de::Error::custom(format!("duplicate JSON key \"{key}\"")));
                    }
                    values.insert(key, value);
                }
                Ok(StrictValue(Value::Object(values)))
            }
        }

        deserializer.deserialize_any(StrictVisitor)
    }
}
