use koralang::{
    approve_with_daily_limit_policy_and_reason_as, parse, ApprovalError, Decision, Rules,
};
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Number, Value};
use std::collections::HashSet;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::process::{ChildStdin, Command, ExitCode, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

const USAGE: &str = "usage:
  kora proxy rules.kora [--as Name] [--amount tool=field]
    [--to tool=field[,field...]] [--safe tool=field[,field...]] -- <server cmd>";

struct FieldMapping {
    action: String,
    fields: Vec<String>,
}

struct ProxyArgs {
    rules_path: String,
    helper: Option<String>,
    amount_fields: Vec<(String, String)>,
    recipient_fields: Vec<FieldMapping>,
    safe_fields: Vec<FieldMapping>,
    command: Vec<String>,
}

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
    let proxy_args = parse_args(args)?;
    let source = std::fs::read_to_string(&proxy_args.rules_path).map_err(|error| {
        io::Error::other(format!(
            "{}: cannot read rules file: {error}",
            proxy_args.rules_path
        ))
    })?;
    let rules = parse(&source).map_err(|error| {
        io::Error::other(format!(
            "{}, line {}: {}\n  bad line: {}\n  example: {}",
            proxy_args.rules_path, error.line, error.message, error.bad_line, error.example
        ))
    })?;
    validate_field_mappings(&rules, &proxy_args)?;

    let mut child = Command::new(&proxy_args.command[0])
        .args(&proxy_args.command[1..])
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
        &proxy_args.rules_path,
        proxy_args.helper.as_deref(),
        &proxy_args.amount_fields,
        &proxy_args.recipient_fields,
        &proxy_args.safe_fields,
        &rules,
    );
    if result.is_err() {
        let _ = child.kill();
    }
    child.wait()?;
    result
}

fn parse_args(args: &[String]) -> io::Result<ProxyArgs> {
    if args.is_empty() {
        return Err(io::Error::other(USAGE));
    }
    let rules_path = args[0].clone();
    let mut helper = None;
    let mut amount_fields = Vec::new();
    let mut recipient_fields = Vec::new();
    let mut safe_fields = Vec::new();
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
            "--to" if index + 1 < args.len() => {
                let mapping = parse_field_mapping(&args[index + 1], "--to")?;
                if recipient_fields
                    .iter()
                    .any(|existing: &FieldMapping| existing.action == mapping.action)
                {
                    return Err(io::Error::other(format!(
                        "duplicate --to mapping for tool \"{}\"",
                        mapping.action
                    )));
                }
                recipient_fields.push(mapping);
                index += 2;
            }
            "--safe" if index + 1 < args.len() => {
                let mapping = parse_field_mapping(&args[index + 1], "--safe")?;
                if safe_fields
                    .iter()
                    .any(|existing: &FieldMapping| existing.action == mapping.action)
                {
                    return Err(io::Error::other(format!(
                        "duplicate --safe mapping for tool \"{}\"",
                        mapping.action
                    )));
                }
                safe_fields.push(mapping);
                index += 2;
            }
            _ => return Err(io::Error::other(USAGE)),
        }
    }
    if index >= args.len() || args[index] != "--" || index + 1 >= args.len() {
        return Err(io::Error::other(USAGE));
    }
    Ok(ProxyArgs {
        rules_path,
        helper,
        amount_fields,
        recipient_fields,
        safe_fields,
        command: args[index + 1..].to_vec(),
    })
}

fn parse_field_mapping(value: &str, option: &str) -> io::Result<FieldMapping> {
    let Some((action, fields)) = value.split_once('=') else {
        return Err(io::Error::other(format!(
            "invalid {option} mapping \"{value}\"; use tool=field[,field...]"
        )));
    };
    let fields: Vec<_> = fields.split(',').map(str::to_string).collect();
    if action.is_empty()
        || fields.is_empty()
        || fields
            .iter()
            .any(|field| field.is_empty() || field.contains('='))
        || fields.iter().collect::<HashSet<_>>().len() != fields.len()
        || value.matches('=').count() != 1
    {
        return Err(io::Error::other(format!(
            "invalid {option} mapping \"{value}\"; use tool=field[,field...]"
        )));
    }
    Ok(FieldMapping {
        action: action.to_string(),
        fields,
    })
}

fn validate_field_mappings(rules: &Rules, args: &ProxyArgs) -> io::Result<()> {
    for (action, _) in &args.amount_fields {
        if rules.requires_recipients(action) {
            return Err(io::Error::other(format!(
                "amount mappings cannot be combined with --to for \"{action}\""
            )));
        }
    }
    for mapping in &args.recipient_fields {
        if !rules.requires_recipients(&mapping.action) {
            return Err(io::Error::other(format!(
                "--to mapping for \"{}\" has no recipient rule",
                mapping.action
            )));
        }
    }
    for mapping in &args.safe_fields {
        if !args
            .recipient_fields
            .iter()
            .any(|recipient| recipient.action == mapping.action)
        {
            return Err(io::Error::other(format!(
                "--safe mapping for \"{}\" requires a matching --to mapping",
                mapping.action
            )));
        }
    }
    for recipient in &args.recipient_fields {
        let safe = args
            .safe_fields
            .iter()
            .find(|mapping| mapping.action == recipient.action);
        if let Some(field) = safe.and_then(|mapping| {
            mapping
                .fields
                .iter()
                .find(|field| recipient.fields.contains(field))
        }) {
            return Err(io::Error::other(format!(
                "field \"{field}\" for \"{}\" cannot be both --to and --safe",
                recipient.action
            )));
        }
    }
    Ok(())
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
    recipient_fields: &[FieldMapping],
    safe_fields: &[FieldMapping],
    rules: &Rules,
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
                    let (tool_name, amount, recipients) = match tool_call(
                        &message,
                        amount_fields,
                        recipient_fields,
                        safe_fields,
                        rules,
                    ) {
                        Ok(call) => call,
                        Err((tool, reason)) => {
                            log_decision(&tool, "never");
                            write_json(&mut stdout, &tool_error(id, &reason))?;
                            continue;
                        }
                    };
                    let mut input = io::Cursor::new(Vec::<u8>::new());
                    let mut prompt = Vec::new();
                    let result = if let Some(recipients) = recipients {
                        let decision = if helper.is_some() {
                            Decision::Never
                        } else {
                            rules.decide_with_recipients(&tool_name, &recipients)
                        };
                        Ok((decision, decision, None))
                    } else {
                        approve_with_daily_limit_policy_and_reason_as(
                            source,
                            std::path::Path::new(rules_path),
                            &tool_name,
                            amount,
                            &mut input,
                            &mut prompt,
                            false,
                            helper,
                        )
                    };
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
    recipient_fields: &[FieldMapping],
    safe_fields: &[FieldMapping],
    rules: &Rules,
) -> Result<(String, Option<u64>, Option<Vec<String>>), (String, String)> {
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
    if rules.requires_recipients(&name) {
        return recipient_tool_call(message, &name, recipient_fields, safe_fields);
    }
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
    Ok((name, amount, None))
}

fn recipient_tool_call(
    message: &Value,
    name: &str,
    recipient_fields: &[FieldMapping],
    safe_fields: &[FieldMapping],
) -> Result<(String, Option<u64>, Option<Vec<String>>), (String, String)> {
    let mapping = recipient_fields
        .iter()
        .find(|mapping| mapping.action == name)
        .ok_or_else(|| {
            (
                name.to_string(),
                format!("recipient rule requires --to {name}=field[,field...]"),
            )
        })?;
    let safe = safe_fields.iter().find(|mapping| mapping.action == name);
    let arguments = message
        .get("params")
        .and_then(Value::as_object)
        .and_then(|params| params.get("arguments"))
        .and_then(Value::as_object)
        .ok_or_else(|| {
            (
                name.to_string(),
                "recipient rule requires an arguments object".to_string(),
            )
        })?;

    let mut recipients = Vec::new();
    for (field, value) in arguments {
        if mapping.fields.contains(field) {
            match value {
                Value::String(recipient) if !recipient.is_empty() => {
                    recipients.push(recipient.clone())
                }
                Value::Array(values) => {
                    for value in values {
                        match value {
                            Value::String(recipient) if !recipient.is_empty() => {
                                recipients.push(recipient.clone())
                            }
                            _ => {
                                return Err((
                                    name.to_string(),
                                    format!(
                                    "recipient field \"{field}\" must contain non-empty strings"
                                ),
                                ))
                            }
                        }
                    }
                }
                _ => {
                    return Err((
                        name.to_string(),
                        format!("recipient field \"{field}\" must be a string or array of strings"),
                    ))
                }
            }
        } else if safe.is_some_and(|safe| safe.fields.contains(field)) {
            if !matches!(value, Value::String(_) | Value::Number(_) | Value::Bool(_)) {
                return Err((
                    name.to_string(),
                    format!("safe field \"{field}\" must be a non-null JSON scalar"),
                ));
            }
        } else {
            return Err((
                name.to_string(),
                format!("argument field \"{field}\" is not declared by --to or --safe"),
            ));
        }
    }
    if recipients.is_empty() {
        return Err((
            name.to_string(),
            "recipient rule requires at least one recipient".to_string(),
        ));
    }
    Ok((name.to_string(), None, Some(recipients)))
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
