# KORA 1.0 roadmap

This roadmap is based on the repository as it exists today. KORA is
early-alpha: the crate and CLI report version `0.1.0`; recipient-rule behavior
is described as 0.2 in [SPEC.md](./SPEC.md). This plan does not promise a
release date or change current behavior.

## What works today

- Rules use an `agent` declaration and `can`, `ask`, and `never`; unlisted
  actions are denied. Amount limits and UTC daily caps are supported.
- An optional `kora 1` header is accepted. Without it, existing rule files
  retain their current behavior. Unknown versions are rejected.
- Indented helpers can narrow parent rules. Automatic helper usage shares the
  parent's daily cap and uses the existing totals lock.
- `to` recipient rules support exact mailbox and domain matching, IDNA
  normalization of policy domains, and fail-closed checks over mapped proxy
  arguments. Runtime recipient strings must be ASCII.
- The stdio MCP proxy gates `tools/call`, forwards only `can`, logs the
  decision to stderr, and rejects malformed/undeclared recipient arguments.
  Proxy `ask` is blocked rather than interactively approved.
- The CLI provides check, terminal `approve`, `init`, help, and version
  commands. The tests cover parser, CLI, delegation, daily caps, and fake-server
  proxy behavior. `demo.sh` exercises a real MCP filesystem server.
- GitHub Actions currently checks Rust formatting and runs `cargo test`.

## What's missing and known weaknesses

- There is no migration tool, and none is planned for adding the optional
  version header: versionless files remain supported with today's semantics.
- There is no phone approval flow. Terminal approval is local and one-shot;
  it does not authenticate a remote approver.
- Proxy logs are decision messages on stderr, not a durable structured audit
  trail. They do not provide a complete, correlated record of requests,
  approvals, policy versions, or delivery outcomes.
- There is no proxy configuration file or `kora test` command.
- There is no fuzzing setup or repository threat model. CI does not currently
  check multiple operating systems, the declared minimum Rust version, or
  fuzz targets.
- `--to` and `--safe` mappings are supplied by the operator. KORA does not
  discover or verify the server's full argument schema or prove a field marked
  safe cannot influence delivery.
- Recipient rules are not available to helpers, and cannot be combined with
  amount limits or daily caps. The proxy blocks `ask`; it cannot ask the human
  during an MCP call.
- `in` folder rules are not implemented. The proxy is not a sandbox: direct
  server access, another process or API, mutable policy/totals, and server
  behavior outside the checked request can bypass policy.
- Local daily totals are locked and atomically rewritten, but are local state,
  not tamper-proof evidence. A copied rules file starts with fresh totals.

## Stages

### 1. Spec and rule version — complete

Specify the current grammar, decision precedence, helper interactions,
`to`/`--to`/`--safe` behavior, version marker, and fail-closed cases. The
optional `kora 1` line identifies the current format. With no version line,
the parser preserves the exact existing versionless behavior. Unknown
versions are rejected. No migration tool is planned.

**Compatibility warning:** a mandatory version line would break existing
files, including unversioned files that use `to`. Keep the line optional;
do not reinterpret, reject, or silently rewrite versionless files.

**Done when**

- `SPEC.md` defines versioned and versionless file structure, and matches the
  parser's behavior for accepted and rejected headers.
- Existing versionless rules and the same rules prefixed with `kora 1` produce
  the same decisions.
- Unsupported or malformed version declarations reject the whole file.

**Tests**

- Compatibility tests compare versionless and `kora 1` forms of the existing
  example over plain, limited, and unlisted actions and their amount
  boundaries.
- Parser tests cover comments/BOM around a version line, malformed headers,
  duplicate headers, indented headers, and unknown versions.
- The full existing `cargo test` suite passes without changing existing
  versionless fixtures.

### 2. Telegram phone approval

Use Telegram for phone approval. Specify bot setup, pairing, approver
allowlisting, credential storage, request expiry, revocation, and recovery
before enabling the feature. Bind every approval to the exact pending action,
recipient or amount, helper, policy identity/version, expiry, and one-time
request ID. Authenticate the response and prevent replay or request
substitution. Fail closed on timeout, Telegram/API errors, or unavailable
connectivity. Avoid sending secrets or unnecessary tool content to Telegram.

**Done when**

- The Telegram approval protocol and deployment/security guidance are
  reviewed, including what the bot host and Telegram can observe.
- An approval authorizes only the displayed, current request once; users can
  revoke an approver or disable the integration.
- Rejection, timeout, malformed/replayed response, wrong request ID, network
  failure, and unavailable Telegram all result in no forwarding.
- The feature is opt-in and does not change terminal approval behavior when
  Telegram is not configured.

**Tests**

- Protocol tests use a deterministic fake Telegram API; CI requires no bot,
  account, token, or external network.
- Test pairing/allowlisting, one-time approval, rejection, expiry, replay,
  wrong request ID, changed action/recipient/amount, revocation, API errors,
  timeouts, and concurrent requests.
- Fake-server integration tests prove an authorized call is forwarded once
  and every rejected or unverifiable call is forwarded zero times.

### 3. Audit log

Add a structured, durable audit record for policy decisions and final
outcomes. Before forwarding a `can` call or a phone-approved `ask`, write and
flush a decision/authorization record. If that record cannot be written, do
not forward the call. Define a stable schema, correlation IDs, timestamps,
policy identity/version, action, helper, decision/reason category, approval
reference, and outcome. Redact recipient values and other sensitive arguments
by default. Specify storage, rotation, retention, privacy, and the limits of
local tamper evidence.

A post-forward outcome record cannot undo an action that has already reached
the server. The design must surface that failure explicitly and must not claim
the action was rolled back.

**Done when**

- Every forwarded action has a durable pre-forward authorization record;
  failure to write it means no request bytes are sent to the server.
- Blocked attempts and post-forward outcomes have correlated,
machine-readable records; log schema is versioned.
- Raw tool arguments and recipient addresses are omitted unless explicitly
  opted in with documented privacy consequences.
- Audit write failures are visible and never produce success-shaped fallbacks.

**Tests**

- Schema tests cover event types, ordering, correlation IDs, encoding, and
  redaction.
- Proxy tests cover `can`, `ask`, `never`, malformed requests, and server
  forwarding outcomes.
- Fault injection makes the audit destination unwritable or simulates partial
  writes; assert that a failed pre-forward record sends zero bytes to the fake
  server.
- Test rotation, restart/recovery, and post-forward outcome-write failure
  without claiming that completed server actions can be reversed.

### 4. Proxy configuration file

Add a configuration file for proxy options that are currently supplied on the
command line, including server invocation and per-action `--amount`, `--to`,
and `--safe` mappings. Define its format, paths, permission guidance,
validation, and precedence with command-line options. Invalid, duplicate, or
ambiguous configuration must fail before starting the server; do not silently
merge conflicting policy.

**Done when**

- Users can run the proxy from a documented config file without repeating
  mappings on each invocation.
- Validation rejects unknown keys, invalid types, duplicate/conflicting
  mappings, and unsupported versions before launching the server.
- CLI overrides, if supported, have documented deterministic precedence and
  cannot weaken recipient or safe-field checks implicitly.
- Existing command-line proxy invocations continue to work unchanged.

**Tests**

- Config parser tests cover valid examples, missing/unknown keys, malformed
  values, duplicate keys, invalid mappings, and version handling.
- Integration tests compare CLI-only behavior to equivalent config behavior
  and exercise each documented override/conflict rule.
- Invalid config tests assert the fake server never starts or receives input.

### 5. `kora test`

Add a policy test command that evaluates declarative inputs without executing
tools. Define fixtures for action, amount or recipients, helper, expected
decision, and deterministic daily-cap state. The command must not prompt,
forward requests, or alter a real totals file.

**Done when**

- Users can run a fixture file against a rules file; invalid fixtures or any
  mismatch produce a nonzero exit status.
- Fixtures can cover parent/helper behavior, `to` matching, amount boundaries,
  daily-cap exhaustion, missing/unlisted inputs, and fail-closed cases.
- Execution is deterministic and side-effect-free.

**Tests**

- CLI tests cover all-pass, mismatch, malformed fixture, invalid rules, and
  stdout/stderr/exit-code contracts.
- Fixtures include the 15 recipient cases in `SPEC.md` and malformed or
  undeclared recipient arguments.
- Assert tests never create or modify daily totals and never start a server.

### 6. Fuzzing and threat model

Write a threat model for the parser, CLI, proxy, recipient extraction,
Telegram approval, audit storage, and assumptions about the MCP server and
host. Add fuzz targets for rule files, JSON-RPC parsing, recipient parsing,
proxy config, and `kora test` fixtures. Keep fuzz tooling out of runtime
dependencies.

**Done when**

- The threat model names assets, trust boundaries, attacker capabilities,
  security invariants, mitigations, and explicit out-of-scope risks.
- Fuzz targets run reproducibly; CI runs a bounded smoke job and longer
  campaigns run separately.
- Crashes and policy invariant violations found through fuzzing are fixed or
  tracked with an explicit block; minimized regressions are retained.
- Security review confirms denied, malformed, ambiguous, or partially
  extracted calls cannot reach the server.

**Tests**

- Fuzz the complete rule parser, strict JSON parser, recipient/domain parser,
  proxy config parser, and `kora test` fixture parser with arbitrary and
  structured input.
- Assert no panic, hang, unbounded allocation, or invalid parser success on
  malformed data.
- Property tests assert monotonic restrictions, including that adding an
  unlisted recipient never makes a decision more permissive.
- Run fake-server tests under adversarial payloads and assert no denied call
  is forwarded.

### 7. Developer release-candidate testing

Before calling a build a release candidate, have KORA developers follow a
repeatable hands-on checklist against the candidate artifact. Cover clean
installation, legacy and versioned rules, MCP setup, Telegram approval,
audit-failure blocking, proxy config, `kora test`, and documented recovery.
Use disposable test accounts and fake servers where possible; do not use
production credentials or real sensitive actions.

**Done when**

- Every supported developer platform has a named tester and completed
  checklist for the exact candidate commit/artifact.
- Findings are fixed or explicitly accepted with an owner; security-critical
  failures block release.
- Results, platform/build identity, and unresolved limitations are recorded
  with the release candidate.

**Tests**

- Developers manually run quick start, legacy-policy compatibility, recipient
  allow/ask/deny cases, a denied-call no-forward test, and the real MCP demo.
- Exercise Telegram approval and audit write failure using a test bot and
  disposable policy/server setup.
- Run the full automated suite and smoke-test installation from the candidate
  artifact before sign-off.

### 8. Releases and docs

Prepare a release process with versioned artifacts, checksums, provenance,
release notes, and tested installation/upgrade instructions. Document the
language, versionless compatibility, Telegram setup and recovery, audit
failure behavior, proxy config, `kora test`, threat model, limitations, and
direct-access bypasses. Do not describe KORA as a complete sandbox or
security boundary.

**Done when**

- Supported release targets build reproducibly, and published artifacts are
  checksummed and attributable to a tagged source.
- Release notes state rule-format compatibility; versionless rules remain
  supported without a migration tool.
- New-user and operator documentation is exercised by developers during RC
  testing and every command/output is verified.
- The release checklist, support policy, and security limitations are public.

**Tests**

- CI runs formatting, unit/integration tests, `kora test` fixtures, and the
  real-server demo where prerequisites are available.
- Build and install smoke tests run for every supported target, including the
  declared minimum Rust version or a documented release toolchain.
- Validate release checksums/provenance and perform a clean install from the
  candidate artifact.
