# KORA 0.1

Say what an AI agent can do.

    agent Assistant

    read_email   can
    send_email   ask
    delete_files never

Anything not listed is `never`. A file with any error allows nothing.

## Try it (needs Rust: https://rustup.rs)

    cargo test
    cargo run -- examples/rules.kora
    cargo run -- examples/rules.kora send_email

Exit codes: 0 can / file ok, 2 ask, 3 never, 1 error.
Treat only 0 as permission.

## Not yet

KORA 0.1 only answers the question. It does not run or block tools itself,
prompt for approval, apply limits or handle delegation.
