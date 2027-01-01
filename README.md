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

## Try it (needs Rust: https://rustup.rs)

    cargo test
    cargo run -- examples/rules.kora
    cargo run -- examples/rules.kora send_email
    cargo run -- examples/rules.kora refund 51
    cargo run -- approve examples/rules.kora send_email
    cargo run -- approve examples/rules.kora refund 51

The original action check reports `can` (exit 0), `ask` (exit 2), or `never`
(exit 3). The `approve` command prompts only for an `ask` rule. Only `y` or
`yes` (case-insensitive) approves that one invocation; no approval is saved.
Declines, empty input, input errors, and non-terminal stdin deny the action
(exit 3). `can` and `never` do not prompt. Bad rules files still exit 1.

Treat only exit 0 as permission.

## Not yet

KORA only evaluates a rule and, with `approve`, collects a one-time human
response. It does not run or block tools itself, enforce that its decision is
obeyed, authenticate who is answering, prevent another process from bypassing
it, or handle delegation.
