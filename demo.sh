#!/bin/sh
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
DEMO_DIR=$(mktemp -d "${TMPDIR:-/tmp}/kora-demo.XXXXXX")
trap 'rm -rf "$DEMO_DIR"' EXIT HUP INT TERM

if ! command -v node >/dev/null 2>&1 || ! command -v npx >/dev/null 2>&1; then
    echo "demo.sh requires Node.js and npm (npx)." >&2
    exit 1
fi

KORA_BIN=${KORA_BIN:-"$ROOT/target/debug/kora"}
if [ ! -x "$KORA_BIN" ]; then
    cargo build --quiet --manifest-path "$ROOT/Cargo.toml"
fi

RULES="$DEMO_DIR/rules.kora"
PROTECTED="$DEMO_DIR/keep.txt"
printf 'agent Demo\nwrite_file can\ndelete_file ask\n' >"$RULES"
printf 'this file must remain unchanged\n' >"$PROTECTED"

node - "$KORA_BIN" "$RULES" "$DEMO_DIR" <<'NODE'
const { spawn } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");
const readline = require("node:readline");

const [kora, rules, root] = process.argv.slice(2);
const allowedFile = path.join(root, "approved.txt");
const protectedFile = path.join(root, "keep.txt");
const original = fs.readFileSync(protectedFile, "utf8");
const child = spawn(kora, [
  "proxy", rules, "--", "npx", "-y",
  "@modelcontextprotocol/server-filesystem", root,
], { stdio: ["pipe", "pipe", "pipe"] });

let stderr = "";
child.stderr.setEncoding("utf8").on("data", chunk => { stderr += chunk; });
const lines = readline.createInterface({ input: child.stdout });
const pending = new Map();
lines.on("line", line => {
  let message;
  try {
    message = JSON.parse(line);
  } catch {
    fail(new Error(`proxy emitted invalid JSON: ${line}`));
    return;
  }
  if (message.id !== undefined && pending.has(message.id)) {
    const { resolve, reject } = pending.get(message.id);
    pending.delete(message.id);
    if (message.error) reject(new Error(message.error.message));
    else resolve(message.result);
  }
});

function fail(error) {
  console.error(error.message);
  if (stderr) console.error(stderr.trimEnd());
  child.kill();
  process.exitCode = 1;
}

function request(id, method, params) {
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
    child.stdin.write(`${JSON.stringify({
      jsonrpc: "2.0", id, method, params,
    })}\n`, error => {
      if (error) {
        pending.delete(id);
        reject(error);
      }
    });
  });
}

function notify(method, params = {}) {
  child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", method, params })}\n`);
}

function waitForLog(text) {
  return new Promise((resolve, reject) => {
    const started = Date.now();
    const poll = () => {
      if (stderr.includes(text)) return resolve();
      if (Date.now() - started > 5000) return reject(new Error("proxy log did not arrive"));
      setTimeout(poll, 25);
    };
    poll();
  });
}

const timeout = setTimeout(() => fail(new Error("timed out waiting for MCP server")), 60000);

(async () => {
  await request(1, "initialize", {
    protocolVersion: "2024-11-05",
    capabilities: {},
    clientInfo: { name: "kora-demo", version: "1.0.0" },
  });
  notify("notifications/initialized");

  const allowed = await request(2, "tools/call", {
    name: "write_file",
    arguments: { path: allowedFile, content: "KORA allowed this write\n" },
  });
  if (allowed?.isError) throw new Error("the allowed write_file call was blocked");

  const blocked = await request(3, "tools/call", {
    name: "delete_file",
    arguments: { path: protectedFile },
  });
  if (!blocked?.isError) throw new Error("the ask delete_file call was not blocked");
  await waitForLog('"delete_file" ask');

  if (fs.readFileSync(allowedFile, "utf8") !== "KORA allowed this write\n") {
    throw new Error("the allowed file content is incorrect");
  }
  if (fs.readFileSync(protectedFile, "utf8") !== original) {
    throw new Error("the blocked call changed the protected file");
  }

  child.stdin.end();
  const exitCode = await new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("exit", code => resolve(code));
  });
  if (exitCode !== 0) throw new Error(`KORA proxy exited with status ${exitCode}`);
  clearTimeout(timeout);
  console.log("Allowed write_file: approved.txt created.");
  console.log("Blocked ask delete_file: keep.txt remains unchanged.");
  console.log('Proxy log: kora proxy: "delete_file" ask');
})().catch(error => {
  clearTimeout(timeout);
  fail(error);
});
NODE
