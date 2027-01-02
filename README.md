# KORA

**KORA is an early-alpha programming language for AI-agent security.** It
expresses, in readable rules, which actions an agent may perform, which require
approval, and which are forbidden. The policy lives outside the model so
developers and non-specialists can inspect it.

KORA can evaluate a decision, collect a one-time approval, or gate MCP stdio
tool calls through its proxy. It is not a sandbox: reliable enforcement also
requires preventing access to tools and services that bypass KORA.

## Install

Install Rust 1.89 or newer, then install KORA directly from GitHub:

```sh
cargo install --git https://github.com/RICH-IFEANYI/KORALANG.git
```

Check the installation:

```sh
kora --version
kora --help
```

## Five-minute quick start

Create a starter policy. This command creates `rules.kora` in the current
directory and refuses to overwrite an existing file:

```sh
kora init
```

Edit it to describe the actions your agent's tools expose:

```text
kora 1
agent Assistant
read_file can
write_file ask
delete_file never
```

The `kora 1` line is optional. Without it, rules continue to use the exact
existing versionless behavior; there is no migration tool. Unknown rule
versions are rejected.

Check decisions from a terminal:

```sh
kora rules.kora read_file
# can
kora rules.kora write_file
# ask
kora rules.kora delete_file
# never
kora rules.kora unknown_tool
# never
```

The exit codes for checks are `0` for `can`, `2` for `ask`, `3` for `never`,
and `1` for an error. Stdout contains the decision; explanations go to stderr.
Treat only exit code `0` as permission.

The separate `approve` command can ask a terminal user for a one-time decision:

```sh
kora approve rules.kora write_file
```

Only `y` or `yes` approves that invocation. With non-terminal stdin, an `ask`
is denied.

## Gate an MCP server

The stdio proxy checks each MCP `tools/call` before forwarding it. It forwards
only `can`; `ask` is logged as `ask` but remains blocked because the proxy
cannot interactively ask the user.

For example, configure an MCP client to launch the filesystem server through
KORA:

```json
{
  "mcpServers": {
    "local-files": {
      "command": "kora",
      "args": [
        "proxy",
        "/absolute/path/to/rules.kora",
        "--",
        "npx",
        "-y",
        "@modelcontextprotocol/server-filesystem",
        "/absolute/path/to/allowed-folder"
      ]
    }
  }
}
```

Replace both absolute paths with paths on your machine. Keep `rules.kora`
outside any directory the agent can modify. MCP client configuration formats
vary; use the equivalent `command` and `args` fields for your client.

For amount-limited rules, map the tool's argument field:

```sh
kora proxy rules.kora --amount refund=amount -- my-mcp-server
```

Add a `--amount tool=field` option for each tool with an amount rule. The proxy
reads the named field from that tool call's `arguments`. If a required mapping
is missing or is not a whole number, the call is blocked.

Run the end-to-end demo (requires Node.js/npm and network access to fetch the
official MCP filesystem server on first use):

```sh
./demo.sh
```

## Rule syntax

A file may start with `kora 1`, followed by one agent name, or start directly
with the agent name for the versionless format. Both currently have identical
semantics; unknown versions are rejected. Action names start with a letter and
may contain letters, numbers, `_`, `-`, and `.`; this supports common MCP tool
names. Anything not listed is `never`.

```text
kora 1
agent Assistant
read_file can
send_email ask
delete_file never
refund can 50, ask 500
pay ask 200
```

`can`, `ask`, and `never` apply to any amount. Amounts are non-negative whole
numbers. In `refund can 50, ask 500`, amounts through 50 are `can`, through
500 are `ask`, and larger amounts are `never`. `pay ask 200` asks for amounts
through 200 and returns `never` above that.

Add a UTC daily cap with `a day`:

```text
refund can 50, ask 500, 200 a day
```

Only automatic `can` approvals count toward a daily cap. The proxy and
`kora approve` store totals beside the rules file, protected by a lock. Copying
a rules file starts with fresh totals because the totals file is stored beside
the original.

### Recipient rules

A `to` rule is the complete rule for that action; it does not need a separate
base action rule:

```text
agent MailAgent
send_email can to @acme.com, ask to bob@other.com
```

`@acme.com` matches addresses at exactly `acme.com`, not its subdomains.
Full addresses match exactly. Every recipient must be listed; any unlisted
recipient makes the whole call `never`, while a listed `ask` recipient makes
the whole call `ask`. Domain matching is IDNA-canonicalized and
case-insensitive. Local parts accept only ASCII letters, digits, `.`, `_`,
`+`, and `-`; they cannot start or end with `.` or contain `..`.

The proxy must be told which tool arguments contain recipients and which
additional scalar arguments are safe non-routing data:

```sh
kora proxy rules.kora \
  --to send_email=to,cc,bcc \
  --safe send_email=subject,body \
  -- mail-server
```

Every recipient in every mapped field is checked. Every other top-level
argument must be named by `--safe`; null, object, or array safe values are
blocked. Do not mark a field safe if it can change delivery or add recipients.
For a `to`-ruled action, calls with missing mappings, missing recipients,
malformed recipient values, or undeclared fields are blocked. `to` rules
cannot use amounts or daily caps in 0.2, and recipient
rules are not available to helpers. The proxy still blocks `ask` calls; use
terminal `kora approve` for interactive approval of non-recipient rules.

### Helpers

Indented helper rules limit a delegate to a subset of the parent's authority:

```text
agent Boss
refund can 50, ask 500, 200 a day
  helper Intern
    refund can 20, ask 100
```

Every helper rule must name a parent-listed action and be no more permissive
than the parent. Select the helper with `--as Intern` in a check, approval, or
proxy command. Automatic helper approvals count against the parent's daily cap
and, when configured, the helper's own cap.

## Limits and bypasses

- KORA governs only calls routed through its CLI/proxy or a runtime that checks
  KORA decisions. A process can bypass it by contacting the underlying MCP
  server directly, using another tool, API, process, or transport, or ignoring
  a returned decision.
- The proxy is not a sandbox and does not restrict what a permitted server can
  do internally. It does not authenticate the agent, helper, or person
  approving an action.
- Policy action names match MCP tool names. Rules do not inspect file paths or
  other argument fields, except for an explicitly mapped numeric amount or
  recipient fields on a `to`-ruled action.
- Protect the rules, totals, lock files, proxy process, and server command from
  modification by the agent. A user who can change these can change or bypass
  policy.
- In the proxy, `ask` is intentionally denied rather than prompting; logs
  distinguish `ask` from `never`. Use `kora approve` for terminal approval.

**Early alpha:** expect changes and review the implementation before relying on
KORA for security-sensitive workloads. KORA is a policy language and decision
point, not a complete security boundary.

## Development

```sh
cargo fmt --all -- --check
cargo test
```
