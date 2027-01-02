# KORA policy specification

**Status:** `to` recipient rules are implemented for 0.2. Section 1 describes
current KORA behavior and the optional `kora 1` rule header. Section 2
specifies recipient rules and proxy extraction. Section 3 defers folder rules
to a later version.

The words **MUST**, **MUST NOT**, and **SHOULD** describe specification
requirements. `in` remains a future proposal and is not implemented.

## 1. Current rules

### 1.1 File structure and names

- A UTF-8 BOM at the beginning of the file is accepted. `#` starts a comment;
  blank lines and comments are ignored.
- The first non-empty, non-comment line may be `kora 1`; if present, it must
  be unindented and occur once before the agent declaration. The next
  non-empty, non-comment line MUST be `agent <Name>`. Unknown versions and
  malformed version declarations are rejected.
- Without a `kora 1` line, the first non-empty, non-comment line MUST be
  `agent <Name>`. This versionless form keeps its existing behavior exactly.
  There is no migration tool.
- `kora 1` and versionless files currently have identical rule and decision
  semantics. The version line may be preceded by blank lines or comments.
  Version markers are not allowed after the agent declaration.
- The agent and helper names start with an ASCII letter and contain only
  ASCII letters, digits, or `_`.
- Action names start with an ASCII letter and contain only ASCII letters,
  digits, `_`, `-`, or `.`. Matching is exact and case-sensitive.
- An action may have only one parent rule. A helper may have only one rule for
  each action. A malformed rule file is rejected as a whole; no valid prefix
  is used.
- Numeric limits are unsigned decimal whole numbers that fit in `u64`.

### 1.2 Decisions and amounts

For example, both forms below use the same current rule semantics:

```text
kora 1
agent Assistant
read_file can
```

```text
agent Assistant
read_file can
```

`can` is the most permissive decision, `ask` requires approval, and `never`
denies. An unlisted action is `never`.

| Rule form | Result |
| --- | --- |
| `action can` | `can` for any amount, including no amount |
| `action ask` | `ask` for any amount, including no amount |
| `action never` | `never` for any amount |
| `action can N` | `can` when amount is at most `N`; otherwise `never` |
| `action ask N` | `ask` when amount is at most `N`; otherwise `never` |
| `action can N ask M` | `can` through `N`, `ask` above `N` through `M`, then `never` |

For limited rules, a missing amount is `never`. Where both `can` and `ask`
limits exist, `M` MUST be greater than `N`.

### 1.3 Daily caps

The supported daily forms are:

```text
action can D a day
action can N, D a day
action can N, ask M, D a day
```

These are the canonical spellings. The current parser also accepts the
comma-less numeric equivalents and optional trailing commas on numeric
tokens; it additionally accepts `action can, D a day`.

They add a UTC daily cap of `D` to the action. The first form has no per-call
amount threshold other than the daily cap. In all forms with `N`, `can` also
requires the amount to be at most `N`. The third form returns `ask` for amounts
above `N` through `M`, and `never` above `M`.

Only automatic `can` approvals count. The amount is added to the action's
daily total. If a call would exceed the remaining cap, it becomes `ask` when
it remains within the rule's ask limit; otherwise it becomes `never`. A cap
with no ask limit does not turn an over-cap call into an approval prompt.
Totals use a lock and are stored beside the rules file. A copied rules file
starts with a fresh total.

### 1.4 Helpers

A helper is declared with exactly two leading spaces; its rules have exactly
four leading spaces:

```text
agent Boss
refund can 50, ask 500, 200 a day
  helper Intern
    refund can 20, ask 100
```

A helper may list only parent-listed actions. Its rule MUST NOT be more
permissive than the parent for any amount, and its daily cap MUST NOT exceed
the parent's cap when both have one. A helper does not inherit unlisted
actions. Helpers cannot be nested; duplicate helpers and bad indentation
reject the whole file.

With `--as <helper>`, the effective decision is the more restrictive of the
parent and helper decisions. An unknown helper is `never`. Without `--as`,
only the parent rule applies. Automatic helper approvals count against the
parent's cap and the helper's own cap, when present, under the shared totals
lock.

### 1.5 CLI and MCP proxy boundary

- A decision check prints `can`, `ask`, or `never` to stdout. Exit codes are
  respectively `0`, `2`, and `3`; errors use `1`. Explanations for `ask` and
  `never` go to stderr.
- `kora approve` can obtain a one-time terminal approval for `ask`. A `can`
  does not need prompting; a `never` is not approved by the prompt.
- The MCP stdio proxy forwards a `tools/call` only when the effective result
  is `can`. It logs the policy result, so a blocked `ask` is logged as `ask`.
  The proxy does not prompt; both `ask` and `never` are blocked.
- The proxy does not inspect tool arguments generally. An optional
  `--amount tool=field` extracts one whole-number field from that tool's
  `arguments`; a missing, negative, fractional, or otherwise invalid mapped
  amount blocks the call. A limited rule without an amount is `never`.
- KORA controls only requests that actually pass through a KORA-aware
  decision point. It is not a sandbox and cannot prevent a direct connection
  to the underlying server, another tool/API/process, or an action performed
  outside the checked boundary.

## 2. Recipient rules for 0.2

The optional `kora 1` line can be used with any current rule, including `to`.
Its absence does not change parsing or decisions for existing files.

`to` is a complete rule for an action, not an extra qualifier on a separate
base rule. An action still has exactly one rule. Its one rule may contain a
`can` recipient clause, an `ask` recipient clause, or both:

```text
send_email can to @acme.com, ask to bob@other.com
```

`@acme.com` matches mailboxes at exactly `acme.com`; it does not match
`sub.acme.com` or `acme.com.attacker.test`. A full address such as
`bob@other.com` matches only that address. A recipient matching neither
clause is `never`; no separate base `send_email` rule is required.

An action rule has one line. Each clause is `<decision> to <recipient>`, and
clauses are comma-separated. A recipient is either one complete mailbox
address or `@` followed by one complete domain. To list several recipients
at the same level, repeat the clause, for example:

```text
send_email can to alice@acme.com, can to carol@acme.com, ask to bob@other.com
```

In 0.2, a `to` rule MUST NOT include amount limits or a daily cap. Existing
amount and daily-cap rules remain available for actions without `to`; combining
them with a `to` rule is deferred.

### 2.1 Recipient matching and decisions

- Parse each recipient as one complete mailbox. Reject display-name ambiguity,
  malformed addresses, unsupported recipient objects, and empty entries.
- Accept only plain local parts made of ASCII letters, digits, `.`, `_`, `+`,
  and `-`. The local part must not start or end with `.` or contain `..`.
  Quoted local parts and other punctuation are rejected.
- Canonicalize the domain using IDNA to ASCII A-label form and compare it
  case-insensitively. Compare the local part exactly. Do not infer aliases,
  provider-specific case folding, plus-address equivalence, or delivery
  expansion.
- Recipient values in tool-call arguments MUST be pure ASCII. International
  domains must be sent in punycode form; a Unicode domain or local part in a
  call argument is `never`. Policy rules may use IDNA input and are normalized
  when the rules file is parsed.
- An `@domain` entry matches that domain only, not a parent or child domain.
  Full addresses match exactly. There are no wildcard or suffix patterns.
- Unicode lookalikes and different punycode labels are distinct. Do not use
  fuzzy matching or equate visually similar domains.
- Evaluate every recipient. If any recipient is unlisted or explicitly
  `never`, the whole call is `never`. If all recipients are listed and at
  least one is `ask`, the call is `ask`; otherwise it is `can`.
- If clauses overlap, use the most restrictive matching decision:
  `never` over `ask` over `can`. For example, an exact `ask` address inside a
  `can` domain is `ask`.
- Missing recipient data, an empty complete recipient set, malformed input,
  or a recipient field the runtime cannot understand is `never`.

The `to` syntax supplies the whole action rule: only listed recipients can
reach `can` or `ask`. A listed `ask` recipient is not made `can` by a separate
unscoped action rule. In 0.2, helper rules cannot use `to`; calling
a `to`-ruled action as a helper without a supported helper recipient rule is
`never`.

### 2.2 Proxy field declarations

The proxy needs an explicit mapping from each `to`-ruled action to every
argument field that can carry recipients:

```sh
kora proxy rules.kora \
  --to send_email=to,cc,bcc \
  --safe send_email=subject,body \
  -- mail-server
```

`--to action=field[,field...]` declares recipient-bearing fields for that
action. Each present recipient field accepts one string or an array of
strings; every value is parsed and checked. A configured field may be absent
or empty when another configured field supplies at least one recipient, but
the combined recipient set must not be empty. Every relevant delivery field
must be listed; if the tool has another way to direct delivery and it is not
mapped, KORA cannot safely authorize that action.

`--safe action=field[,field...]` declares exact top-level argument fields that
are known not to select or change recipients. For 0.2, each safe field must
be a non-null JSON scalar (string, number, or boolean). Objects and arrays are
not safe by default; nested fields and wildcards are not supported. A field
may not be declared both recipient-bearing and safe. The operator MUST list
only fields whose values cannot redirect, add, remove, or transform a
recipient. For example, a known mail tool's `subject` and `body` can be
declared safe; a generic `options`, `metadata`, or `headers` object cannot.

For an action with a `to` rule, the proxy MUST block the call if no `--to`
mapping is configured. For a mapped action, every top-level argument field
must appear in either its `--to` list or its `--safe` list. Undeclared fields,
wrong types, nested undeclared values, duplicate JSON keys, or a failed
recipient parse produce `never`. A mapping does not certify the server's
behavior: the operator must verify its schema and ensure no safe field has
hidden routing semantics.

Without a `to` rule, existing action and amount behavior is unchanged.
Existing `--amount` mappings do not add support for combining amounts with
`to` in 0.2. A CLI check or `approve` invocation has no recipient argument
contract in 0.2, so a `to`-ruled action without proxy-extracted recipients
is `never`.

### 2.3 Example calls as decision tests

Given:

```text
kora 1
agent MailAgent
send_email can to @acme.com, ask to bob@other.com
```

and:

```sh
--to send_email=to,cc,bcc --safe send_email=subject,body
```

the following are expected decisions:

| # | `arguments` | Expected |
|---:|---|---|
| 1 | `{"to":"alice@acme.com"}` | `can` |
| 2 | `{"to":"bob@other.com"}` | `ask` |
| 3 | `{"to":"eve@elsewhere.test"}` | `never` |
| 4 | `{"to":"alice@sub.acme.com"}` | `never` |
| 5 | `{"to":["alice@acme.com","bob@other.com"]}` | `ask` |
| 6 | `{"to":["alice@acme.com"],"cc":["eve@elsewhere.test"]}` | `never` |
| 7 | `{"to":"bob@other.com","cc":"alice@acme.com"}` | `ask` |
| 8 | `{"bcc":"alice@acme.com"}` | `can` |
| 9 | `{"subject":"No recipient"}` | `never` |
| 10 | `{"to":[]}` | `never` |
| 11 | `{"to":42}` | `never` |
| 12 | `{"to":"not-an-address"}` | `never` |
| 13 | `{"to":"alice@acme.com","from":"alice@acme.com"}` | `never` |
| 14 | `{"to":"alice@acme.com","subject":"Hello","body":"Hi"}` | `can` |
| 15 | `{"to":"ALICE@ACME.COM"}` | `can` |

These 15 vectors are executable proxy integration tests and define the
expected decisions for the rule and field mappings shown above.

### 2.4 Recipient bypasses and limits

| Attempt or ambiguity | Required behavior |
| --- | --- |
| `@acme.com` used to authorize `alice@sub.acme.com` | No match; `never`. Domain matching is exact, with no subdomains. |
| Lookalike, Unicode, punycode, or suffix domain | Exact IDNA-canonical domain comparison only; never fuzzy-match or suffix-match. |
| Multiple recipients across `to`, `cc`, and `bcc` | Inspect all declared fields and entries. Any unlisted or `never` recipient makes the whole call `never`; any `ask` makes it `ask` if all others are listed. |
| Missing, empty, malformed, wrong-type, or unrecognized recipient field | `never`; do not skip it or assume a safe empty recipient. |
| Undeclared field or hidden routing value in an object | `never`. Declare only known scalar safe fields; do not mark routing-capable fields safe. |
| Alias, forwarder, mailing list, or provider-side redirect | KORA checks only the submitted address. Downstream routing must be controlled separately if it is in scope. |
| Direct server access, another process/API, or mutable rules/proxy | Outside KORA's boundary. Restrict access and protect policy/runtime separately. |

## 3. Later proposal: folder rules with `in`

`in` is deferred and is not part of 0.2. A future rule might look like:

```text
read_file can in /srv/work/public, ask in /srv/work/review
```

Any future implementation must treat `in` as filesystem containment, not a
string-prefix test. It must define trusted handling for `..`, separators,
symlinks, check/use races, hard links, mount changes, missing target files,
and every path-bearing argument. If the runtime cannot prove that the actual
operation remains inside the authorized directory, the decision must be
`never`. A generic MCP proxy cannot assume that a path string corresponds to
the object the server will access.

## 4. Decisions needed before implementation

1. Define versioned, audited argument schemas for each action mapped with
   `--to`; the option list alone cannot prove that a server has no hidden
   delivery field.
2. Decide how downstream aliases, mailing lists, and forwarding are handled
   if policy must cover ultimate delivery rather than the submitted address.
3. Before implementing `in`, select supported operating systems and exact
   race-resistant filesystem APIs. Until a platform meets the containment
   requirements, its scoped filesystem checks must deny.
