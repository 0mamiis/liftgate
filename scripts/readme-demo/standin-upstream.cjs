#!/usr/bin/env node
// A stand-in upstream for recording the README's Routing clip without real accounts. It answers
// OpenAI Responses, Anthropic Messages and Gemini streamGenerateContent with short canned
// streams, under one path prefix per instance (`/<tag>/v1/...`), and fails on request:
//
//   node scripts/readme-demo/standin-upstream.cjs --port 9911
//   curl -X POST 'http://127.0.0.1:9911/_ctl?tag=team&fail=quota'   # rate_limited, unavailable, none
//
// Never point a real harness at it: it ignores the prompt and always answers the same way.
"use strict";

const http = require("node:http");

const port = Number(process.argv[process.argv.indexOf("--port") + 1] || 9911);
const failures = new Map();

const MODELS = {
  openai: ["gpt-6.2-astra", "gpt-6-luna"],
  team: ["gpt-6.2-astra", "gpt-6-luna"],
  backup: ["gpt-6.2-astra", "gpt-6-luna"],
  anthropic: ["claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5"],
  gemini: ["gemini-4-carbon", "gemini-4-neon"],
};

const REPLIES = [
  "Read src/router.rs and the failing test; the cooldown never cleared after a retry, so I reset it when an attempt succeeds and added a regression test.",
  "The pool keeps each session on the member it got, so the cache stays warm. I only changed the weight for new sessions.",
  "Ran the suite: 214 passed. The flaky case was a timer race; it now waits on the event instead of sleeping.",
  "Split the parser into a tokenizer and a reducer. Same output on every fixture, about 30% less allocation.",
  "Added the missing docs for --fallback and an example that chains a second plan behind the first.",
];

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const pick = (a) => a[Math.floor(Math.random() * a.length)];
const chunks = (text) => text.match(/\S+\s*/g) ?? [text];

function readBody(req) {
  return new Promise((resolve) => {
    let size = 0;
    const parts = [];
    req.on("data", (c) => {
      size += c.length;
      if (size < 8 * 1024 * 1024) parts.push(c);
    });
    req.on("end", () => resolve(Buffer.concat(parts).toString("utf8")));
  });
}

function sse(res) {
  res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
  return (obj, event) => res.write(`${event ? `event: ${event}\n` : ""}data: ${JSON.stringify(obj)}\n\n`);
}

function fail(res, mode) {
  if (mode === "rate_limited") {
    res.writeHead(429, { "content-type": "application/json", "retry-after": "45" });
    res.end(JSON.stringify({ error: { type: "rate_limit_error", code: "rate_limit_exceeded", message: "Rate limit reached" } }));
  } else if (mode === "quota") {
    res.writeHead(429, { "content-type": "application/json" });
    res.end(JSON.stringify({ error: { type: "insufficient_quota", code: "insufficient_quota", message: "You exceeded your current quota" } }));
  } else if (mode === "unavailable") {
    res.writeHead(503, { "content-type": "application/json" });
    res.end(JSON.stringify({ error: { type: "overloaded_error", message: "Service unavailable" } }));
  } else {
    res.writeHead(401, { "content-type": "application/json" });
    res.end(JSON.stringify({ error: { type: "authentication_error", message: "Invalid API key" } }));
  }
}

function usage(text) {
  const input = 18000 + Math.floor(Math.random() * 30000);
  const cached = Math.floor(input * (0.82 + Math.random() * 0.15));
  return { input, cached, output: Math.ceil(text.length / 4) + 40 };
}

async function openaiResponses(res, model) {
  const send = sse(res);
  const id = `resp_${Math.random().toString(16).slice(2, 14)}`;
  const text = pick(REPLIES);
  send({ type: "response.created", response: { id, model, status: "in_progress" } });
  await sleep(500 + Math.random() * 900);
  for (const c of chunks(text)) {
    send({ type: "response.output_text.delta", delta: c });
    await sleep(45 + Math.random() * 60);
  }
  const u = usage(text);
  send({ type: "response.output_item.done", item: { type: "message", role: "assistant", content: [{ type: "output_text", text }] } });
  send({
    type: "response.completed",
    response: {
      id,
      model,
      status: "completed",
      usage: { input_tokens: u.input, output_tokens: u.output, input_tokens_details: { cached_tokens: u.cached }, output_tokens_details: { reasoning_tokens: 0 } },
    },
  });
  res.end();
}

async function anthropicMessages(res, model) {
  const send = sse(res);
  const text = pick(REPLIES);
  const u = usage(text);
  send({ type: "message_start", message: { id: `msg_${Math.random().toString(16).slice(2, 14)}`, model, role: "assistant", content: [], usage: { input_tokens: u.input - u.cached, cache_read_input_tokens: u.cached, cache_creation_input_tokens: 0, output_tokens: 1 } } }, "message_start");
  send({ type: "content_block_start", index: 0, content_block: { type: "text", text: "" } }, "content_block_start");
  await sleep(500 + Math.random() * 900);
  for (const c of chunks(text)) {
    send({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: c } }, "content_block_delta");
    await sleep(45 + Math.random() * 60);
  }
  send({ type: "content_block_stop", index: 0 }, "content_block_stop");
  send({ type: "message_delta", delta: { stop_reason: "end_turn" }, usage: { output_tokens: u.output } }, "message_delta");
  send({ type: "message_stop" }, "message_stop");
  res.end();
}

async function geminiStream(res) {
  const send = sse(res);
  const text = pick(REPLIES);
  const u = usage(text);
  await sleep(500 + Math.random() * 900);
  const parts = chunks(text);
  for (let i = 0; i < parts.length; i++) {
    const last = i === parts.length - 1;
    send({
      candidates: [{ content: { role: "model", parts: [{ text: parts[i] }] }, ...(last ? { finishReason: "STOP" } : {}) }],
      ...(last ? { usageMetadata: { promptTokenCount: u.input, cachedContentTokenCount: u.cached, candidatesTokenCount: u.output, totalTokenCount: u.input + u.output } } : {}),
    });
    await sleep(45 + Math.random() * 60);
  }
  res.end();
}

const server = http.createServer(async (req, res) => {
  const url = new URL(req.url ?? "/", "http://localhost");
  const body = await readBody(req);
  if (url.pathname === "/_ctl") {
    const tag = url.searchParams.get("tag") ?? "";
    const mode = url.searchParams.get("fail") ?? "none";
    if (mode === "none") failures.delete(tag);
    else failures.set(tag, mode);
    res.end(JSON.stringify(Object.fromEntries(failures)));
    return;
  }
  const [, tag, ...rest] = url.pathname.split("/");
  const path = `/${rest.join("/")}`;
  const models = MODELS[tag];
  if (!models) {
    res.writeHead(404).end();
    return;
  }
  if (req.method === "GET" && (path === "/v1/models" || path === "/models")) {
    res.writeHead(200, { "content-type": "application/json" });
    const anthropic = req.headers["anthropic-version"] !== undefined;
    res.end(JSON.stringify(anthropic ? { data: models.map((id) => ({ id, type: "model", display_name: id })) } : { object: "list", data: models.map((id) => ({ id, object: "model", owned_by: tag })) }));
    return;
  }
  if (req.method === "GET" && path === "/v1beta/models") {
    res.writeHead(200, { "content-type": "application/json" });
    res.end(JSON.stringify({ models: models.map((id) => ({ name: `models/${id}`, displayName: id, inputTokenLimit: 1048576, outputTokenLimit: 65536, supportedGenerationMethods: ["generateContent", "streamGenerateContent"] })) }));
    return;
  }
  const mode = failures.get(tag);
  if (mode && req.method === "POST") {
    await sleep(150);
    fail(res, mode);
    return;
  }
  let model = models[0];
  try {
    model = JSON.parse(body).model ?? model;
  } catch {
    // Gemini names the model in the path.
  }
  if (path.endsWith("/responses")) return openaiResponses(res, model);
  if (path.endsWith("/messages")) return anthropicMessages(res, model);
  if (path.includes(":streamGenerateContent")) return geminiStream(res);
  res.writeHead(404).end();
});

server.listen(port, "127.0.0.1", () => console.log(`stand-in upstream on http://127.0.0.1:${port}`));
