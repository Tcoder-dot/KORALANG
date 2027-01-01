# KORA 0.1

Say what an AI agent can do.

    agent Assistant

    read_email   can
    send_email   ask
    delete_files never

Anything not listed is `never`. A file with any error allows nothing.

Per-action limits can make approval depend on an amount:

    agent Assistant
    refund can 50, ask 500
    pay ask 200

For `refund`, amounts up to 50 are `can`, amounts 51 through 500 are `ask`,
and amounts above 500 are `never`. `pay ask 200` asks for amounts up to 200
and returns `never` above 200. Limited rules without an amount return `never`.
Amounts must be whole numbers from 0 through the largest supported unsigned
64-bit value. Plain `can`, `ask`, and `never` rules continue to apply at any
amount.

Add a daily cap to a limited rule with `a day`:

    refund can 50, ask 500, 200 a day

The cap is the sum of amounts automatically allowed for that action in a UTC
day. If an automatic approval would exceed it, KORA asks when the amount is
within the rule's `ask` limit, and otherwise denies it. Human-approved actions
do not count toward the cap. Only `kora approve` records automatic approvals;
plain checks read the total without changing it. Totals are kept beside the
rules file in a `<rules-file>.kora-totals` file, protected by a lock and
atomically updated. Anyone who can edit or delete that totals file can alter or
reset the cap. Copying a rules file starts with a fresh daily total because its
totals are stored beside that file. Totals and lock files are ignored by Git.

A rule without an ask limit never asks after the daily cap is reached:

    refund can 200, 100 a day

A cap can also limit an otherwise unbounded `can` rule:

    refund can 100 a day

## Delegation

Define a helper by indenting its declaration and rules beneath the parent:

    agent Boss
    refund can 50, ask 500, 200 a day
      helper Intern
        refund can 20, ask 100

A helper can use only actions it lists. Each helper rule must be no more
permissive than the matching parent rule; KORA rejects unknown actions,
escalated limits or decisions, duplicate helpers, nested helpers, and incorrect
helper indentation. A helper without its own daily cap still uses the parent's
cap. Automatic approvals made as a helper count against both the parent's cap
and that helper's cap, recorded together under the rules file's lock.

Select a helper when checking or approving an action:

    cargo run -- --as Intern examples/rules.kora refund 20
    cargo run -- approve --as Intern examples/rules.kora refund 20

Without `--as`, checks and approvals continue to use the parent rules.
An unknown helper returns `never`.

## MCP stdio proxy

Run a server through KORA to check each MCP tool call before forwarding it:

    kora proxy examples/rules.kora --amount refund=amount -- server-command --server-arg

Only `can` tool calls are forwarded. `ask`, `never`, unlisted tools, missing or
non-whole mapped amounts, and unsupported client requests are blocked without
prompting. The proxy permits `initialize`, `ping`, `tools/list`, `tools/call`,
and only the non-actioning `notifications/initialized` and
`notifications/progress` client notifications. JSON batches, malformed JSON,
and objects with duplicate keys are rejected. `--as Name` applies a delegation
helper. Repeat `--amount tool=field` to read each tool's non-negative integer
amount from that direct field in its `arguments` object. Successful automatic
calls use the same daily totals as `kora approve`.

The proxy is not a security boundary. Its checks can be bypassed by connecting
to the server directly or using another client/transport, by changing the rules
or totals files, or by the server process itself using other tools, programs,
or external services. It controls only client messages passing through this
proxy process.

## Try it (needs Rust: https://rustup.rs)

    cargo test
    cargo run -- examples/rules.kora
    cargo run -- examples/rules.kora send_email
    cargo run -- examples/rules.kora refund 51
    cargo run -- approve examples/rules.kora send_email
    cargo run -- approve examples/rules.kora refund 51
    cargo run -- examples/rules.kora refund 200

The original action check reports `can` (exit 0), `ask` (exit 2), or `never`
(exit 3). The `approve` command prompts only for an `ask` rule. Only `y` or
`yes` (case-insensitive) approves that one invocation; human approval is not
saved.
Declines, empty input, input errors, and non-terminal stdin deny the action
(exit 3). `can` and `never` do not prompt. Bad rules files still exit 1.

Treat only exit 0 as permission.

## Not yet

KORA does not authenticate who is answering or prevent access paths that
bypass the proxy.
