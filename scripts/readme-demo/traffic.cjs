#!/usr/bin/env node
// Scripted clients for the README's Routing clip: a few launch scopes per harness that take
// turns against a gateway, so its Routing view has sessions, bindings and traces to draw.
//
//   node scripts/readme-demo/traffic.cjs --gateway http://127.0.0.1:8787 --seconds 120
"use strict";

const { parseArgs } = require("./lib.cjs");

const args = parseArgs(process.argv.slice(2));
const gateway = (args.gateway ?? "http://127.0.0.1:8787").replace(/\/$/, "");
const until = Date.now() + Number(args.seconds ?? 120) * 1000;

const TASKS = [
  "Fix the flaky cooldown test in the router",
  "Add a --fallback example to the docs",
  "Why does the second session miss the cache?",
  "Split the parser into a tokenizer and a reducer",
  "Run the suite and summarize the failures",
];

const CLIENTS = [
  { harness: "codex", api: "responses", model: "gpt-6.2-astra", gap: [2500, 6000] },
  { harness: "codex", api: "responses", model: "gpt-6.2-astra", gap: [3000, 7000] },
  { harness: "codex", api: "responses", model: "gpt-6.2-astra", gap: [3500, 8000] },
  { harness: "claude-code", api: "messages", model: "claude-opus-5-5", gap: [3000, 7000] },
  { harness: "claude-code", api: "messages", model: "gemini-4-carbon", gap: [4000, 9000] },
  { harness: "opencode", api: "responses", model: "gemini-4-neon", gap: [4000, 9000] },
];

// Each harness's own tool signatures, so the gateway recognizes the client as it would the real one.
const obj = (props, required = Object.keys(props)) => ({ type: "object", properties: props, required });
const str = { type: "string" };
const TOOLS = {
  codex: [
    ["exec_command", "Runs a command in a PTY.", obj({ cmd: str, workdir: str }, ["cmd"])],
    ["update_plan", "Updates the task plan.", obj({ plan: { type: "array", items: obj({ step: str, status: str }) } })],
  ],
  "claude-code": [
    ["Bash", "Executes a bash command.", obj({ command: str, description: str }, ["command"])],
    ["Read", "Reads a file.", obj({ file_path: str }, ["file_path"])],
    ["Edit", "Replaces text in a file.", obj({ file_path: str, old_string: str, new_string: str })],
    ["TodoWrite", "Updates the todo list.", obj({ todos: { type: "array", items: obj({ content: str, status: str }) } })],
  ],
  opencode: [
    ["bash", "Runs a shell command.", obj({ command: str, description: str }, ["command"])],
    ["read", "Reads a file.", obj({ filePath: str }, ["filePath"])],
    ["edit", "Edits a file.", obj({ filePath: str, oldString: str, newString: str })],
    ["todowrite", "Updates the todo list.", obj({ todos: { type: "array", items: obj({ content: str, status: str }) } })],
  ],
};

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const between = ([a, b]) => a + Math.random() * (b - a);

async function turn(client, history) {
  const base = `${gateway}/l/${client.harness}/${client.launch}/v1/${client.api}`;
  const headers = { "content-type": "application/json", accept: "text/event-stream" };
  let body;
  if (client.api === "responses") {
    headers.originator = client.harness === "codex" ? "codex_cli_rs" : client.harness;
    body = {
      model: client.model,
      stream: true,
      instructions: "You are a coding agent working in this repository.",
      tools: TOOLS[client.harness].map(([name, description, parameters]) => ({ type: "function", name, description, parameters })),
      input: history.map((m) => ({ type: "message", role: m.role, content: [{ type: m.role === "user" ? "input_text" : "output_text", text: m.text }] })),
    };
  } else {
    headers["anthropic-version"] = "2023-06-01";
    body = {
      model: client.model,
      stream: true,
      max_tokens: 2048,
      system: "You are a coding agent working in this repository.",
      tools: TOOLS[client.harness].map(([name, description, input_schema]) => ({ name, description, input_schema })),
      messages: history.map((m) => ({ role: m.role, content: m.text })),
    };
  }
  const res = await fetch(base, { method: "POST", headers, body: JSON.stringify(body) });
  const text = await res.text();
  const reply = [...text.matchAll(/"(?:delta|text)":"((?:[^"\\]|\\.)*)"/g)].map((m) => m[1]).join("").slice(0, 400);
  return { status: res.status, reply: reply || "ok" };
}

async function run(client) {
  const history = [];
  await sleep(Math.random() * 2500);
  while (Date.now() < until) {
    // A fresh launch, and so a new session, for each run and once a conversation gets long.
    if (history.length === 0 || history.length > 12) {
      client.launch = Math.random().toString(16).slice(2, 8);
      history.length = 0;
    }
    history.push({ role: "user", text: TASKS[Math.floor(Math.random() * TASKS.length)] });
    try {
      const { status, reply } = await turn(client, history);
      history.push({ role: "assistant", text: reply });
      if (args.verbose) console.log(`${client.harness}/${client.launch} ${status}`);
    } catch (e) {
      if (args.verbose) console.log(`${client.harness}/${client.launch} ${e.message}`);
      history.pop();
    }
    await sleep(between(client.gap));
  }
}

Promise.all(CLIENTS.map(run)).then(() => console.log("traffic done"));
