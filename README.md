# KORA

KORA

KORA is a domain-specific programming language for defining and governing AI agent authority. Express permissions, human approval requirements, action limits and operational boundaries through simple, explicit syntax.

KORA lets developers define what AI agents are allowed to do, what requires human approval, and what must never happen.

Using a simple, explicit syntax, developers can declare agent permissions, action limits, approval thresholds and operational boundaries.

KORA 0.1 introduces three fundamental permission states:

- "can" — automatically allowed.
- "ask" — requires a human decision.
- "never" — explicitly prohibited.

Actions not declared in the rules file are denied by default.

KORA is designed as a standalone domain-specific programming language, implemented in Rust. Its current implementation evaluates authority rules, supports one-time human approval and maintains daily action limits.

KORA defines the boundaries of AI agent authority.

It makes decisions; it does not yet enforce those decisions against every possible execution path. It is not a sandbox.

## Demo

The example rules in [`examples/rules.kora`](examples/rules.kora) allow
`read_email`, ask before `send_email`, block `delete_files`, and limit
`refund` amounts:

```text
agent Assistant
read_email   can
send_email   ask
delete_files never
refund can 50, ask 500
```

Check actions and amounts:

```sh
cargo run -- examples/rules.kora read_email
# can

cargo run -- examples/rules.kora send_email
# ask

cargo run -- examples/rules.kora refund 51
# ask

cargo run -- examples/rules.kora refund 501
# never
```

The `approve` command prompts for `ask` decisions:

```sh
cargo run -- approve examples/rules.kora send_email
```

Only `y` or `yes` approves that invocation; approval is not saved. A limited
rule requires an amount. Amounts must be non-negative whole numbers.

To gate an MCP server, run it as a child of the proxy:

```sh
cargo run -- proxy examples/rules.kora --amount refund=amount -- my-mcp-server --server-arg
```

Replace `my-mcp-server --server-arg` with the command used to start your MCP
stdio server. `--amount refund=amount` reads the `amount` field from the
`refund` tool's `arguments`; add another `--amount tool=field` for each
amount-limited tool. Without an amount mapping the tool is checked without an
amount, so amount-limited rules block it. The proxy forwards only `can` calls;
`ask`, `never`, unlisted tools, and missing or invalid mapped amounts return a
tool error without prompting. Use `--as Name` to apply a helper's rules:

```sh
cargo run -- proxy examples/rules.kora --as Intern --amount refund=amount -- my-mcp-server
```

## Setup

1. Install Rust and Cargo using [rustup](https://rustup.rs). The project
   requires Rust 1.89 or newer.
2. Clone this repository and enter its directory:

   ```sh
   git clone https://github.com/Tcoder-dot/KORALANG.git
   cd KORALANG
   ```

3. Build and run the tests:

   ```sh
   cargo build --release
   cargo test
   ```

4. Copy `examples/rules.kora` and edit the copy for your agent. Keep the rules
   file somewhere the agent cannot modify if you rely on it for policy.
5. Use `target/release/kora rules.kora action [amount]` to check a decision,
   `target/release/kora approve rules.kora action [amount]` for an interactive
   approval, or `target/release/kora proxy rules.kora [options] -- server-command`
   to gate an MCP stdio server.

## Rules

A rules file starts with one agent declaration. Each following rule names one
action:

```text
agent Assistant
read_email can
send_email ask
delete_files never
refund can 50, ask 500
pay ask 200
```

For `refund`, amounts through 50 are `can`, through 500 are `ask`, and larger
amounts are `never`. `pay ask 200` asks for amounts through 200 and blocks
larger amounts. Plain `can`, `ask`, and `never` rules apply regardless of
amount. Any malformed rules file is rejected.

Add `a day` for a UTC daily cap:

```text
refund can 50, ask 500, 200 a day
```

Only automatic approvals count toward the cap. The proxy and `kora approve`
record approvals in a totals file beside the rules file, protected by a lock.
Copying a rules file starts with a fresh total because the totals are stored
beside the original file, not inside it.

### Helpers

Indented helper rules restrict a delegated agent further than the parent:

```text
agent Boss
refund can 50, ask 500, 200 a day
  helper Intern
    refund can 20, ask 100
```

A helper can use only its listed actions, and its rules cannot be more
permissive than the parent's. Select one with `--as Intern`.

## MCP proxy scope and bypasses

The stdio proxy checks every `tools/call` before forwarding it and records
automatic `can` approvals using the same daily totals as `kora approve`. It
forwards `initialize`, `ping`, `tools/list`, allowed `tools/call` messages, and
the non-actioning `notifications/initialized` and `notifications/progress`
notifications. It blocks other client requests, JSON batches, malformed JSON,
and JSON objects with duplicate keys.

The proxy only controls messages that pass through that process. Its checks
can be bypassed by:

- Connecting to the underlying MCP server directly, or using another client,
  transport, or server process that does not go through this proxy.
- Changing the rules file, helper rules, or daily totals/lock files, or
  replacing the configured server command.
- Having the MCP server or agent perform the action through another tool,
  process, API, or external service.
- Ignoring a decision outside the proxy. KORA does not authenticate the person
  approving an action, sandbox the server, or ensure that a downstream system
  obeys a decision.

For meaningful enforcement, control access to the server and protect the rules
and totals files separately. Do not treat the proxy as a security boundary.

## Output and exit codes

For a decision check, stdout is `can`, `ask`, or `never`. Exit codes are 0 for
`can`, 2 for `ask`, 3 for `never`, and 1 for an error. The `approve` command
denies `ask` when stdin is not a terminal, when approval is declined, or when
input fails. Treat only exit code 0 as permission.

The proxy uses stdout only for MCP messages and writes tool names and policy
decisions to stderr. Invalid rules prevent it from starting the server.
