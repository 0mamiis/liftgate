#!/usr/bin/env node
// Records the README's dashboard GIFs (see README.md in this directory).
//
//   node scripts/readme-demo/record-dashboard.cjs --base 'http://127.0.0.1:5173/?demo' --locale en
//   node scripts/readme-demo/record-dashboard.cjs --base http://127.0.0.1:8799/ --locale zh
//
// `--base` is the dashboard to record. With `?demo` (`bun run dev` in web/) the clips are
// overview, providers, scheduler, tools, context and cache-usage; against a gateway, routing,
// which expects the one scripts/readme-demo/routing-demo.sh starts. `--clips a,b` picks clips.
// They are written to assets/readme/demo/web-<clip>[.zh-CN].gif unless `--out` names another
// directory.
"use strict";

const path = require("node:path");
const { recordClip, parseArgs } = require("./lib.cjs");

const args = parseArgs(process.argv.slice(2));
const base = args.base ?? "http://127.0.0.1:5173/?demo";
const locale = args.locale === "zh" ? "zh" : "en";
const outDir = path.resolve(args.out ?? path.join(__dirname, "..", "..", "assets", "readme", "demo"));
const suffix = locale === "zh" ? ".zh-CN" : "";
// Demo timestamps are relative to page load; a fixed zone keeps "today" from straddling midnight.
// The stand-in upstream of scripts/readme-demo/routing-demo.sh, which the routing clip drives.
const upstream = (args.upstream ?? "http://127.0.0.1:9911").replace(/\/$/, "");
const timezone = args.tz ?? (base.includes("demo") ? "Asia/Shanghai" : undefined);
// The demo backend's own notice says the data is synthetic; the README caption says so instead.
const CSS = `main.lg-main > .lg-note[data-tone="accent"]{display:none!important}`;

const L = (en, zh) => (locale === "zh" ? zh : en);
const card = (page, i) => page.locator("main section.lg-card").nth(i);

// Until a trace shows an attempt that failed over, starts fresh Codex sessions (each one is
// weighted onto openai-team 30% of the time), so the clip always has a moved request to open.
async function ensureFailover(tries = 24) {
  const gateway = base.replace(/[?#].*$/, "").replace(/\/$/, "");
  const moved = async () => {
    const traces = await fetch(`${gateway}/api/traces?limit=200`).then((r) => r.json()).catch(() => []);
    return Array.isArray(traces) && traces.some((t) => t.steps?.some((s) => s.step === "attempt" && s.outcome !== "ok"));
  };
  const fn = (name, props) => ({ type: "function", name, description: name, parameters: { type: "object", properties: props } });
  for (let i = 0; i < tries && !(await moved()); i++) {
    const launch = Math.random().toString(16).slice(2, 8);
    await fetch(`${gateway}/l/codex/${launch}/v1/responses`, {
      method: "POST",
      headers: { "content-type": "application/json", originator: "codex_cli_rs" },
      body: JSON.stringify({
        model: "gpt-6.2-astra",
        stream: true,
        instructions: "You are a coding agent working in this repository.",
        tools: [fn("exec_command", { cmd: { type: "string" } }), fn("update_plan", { plan: { type: "array" } })],
        input: [{ type: "message", role: "user", content: [{ type: "input_text", text: "Run the suite" }] }],
      }),
    })
      .then((r) => r.text())
      .catch(() => {});
  }
}

const SCENES = {
  /** Live turns, the hit-rate chart and tool pulse, harness filters and a turn sheet. */
  async overview(c) {
    const { page } = c;
    await c.wait(600);
    const chart = await c.center(card(page, 0).locator("svg").first());
    const b = chart.box;
    await c.glide(b.x + b.width * 0.15, b.y + b.height * 0.45, 700);
    for (const k of [0.4, 0.68, 0.95]) await c.glide(b.x + b.width * k, b.y + b.height * 0.45, 600);
    await c.wait(400);
    const pulse = await c.center(card(page, 1).locator("svg.block").first());
    const p = pulse.box;
    await c.glide(p.x + p.width * 0.3, p.y + p.height * 0.5, 700);
    await c.glide(p.x + p.width * 0.7, p.y + p.height * 0.5, 800);
    await c.glide(700, 560, 400);
    await c.scroll(560, 1100);
    const chip = (h) => page.getByRole("button", { name: new RegExp(`^${h}\\s*\\d+$`) });
    await c.click(chip("Oh My Pi"), { after: 1200 });
    await c.click(chip("Codex"), { after: 1200 });
    await c.click(page.locator("main tbody tr").first(), { after: 1600 });
    const sheet = page.locator('[role="dialog"]').last();
    const sb = await sheet.boundingBox();
    if (sb) {
      await c.glide(sb.x + sb.width * 0.5, sb.y + sb.height * 0.55, 600);
      await c.scroll(560, 1200);
      await c.wait(1300);
    }
    await c.press("Escape", 700);
    await c.click(chip("Codex"), { after: 900 });
    await c.glide(760, 420, 500);
    await c.scroll(-1200, 1000);
    await c.wait(800);
  },

  /** The instance flow per sign-in kind, an instance's quota, its models with a live test, and the catalog. */
  async providers(c) {
    const { page, L } = c;
    const tab = (name) => page.locator("main button", { hasText: new RegExp(`^${name}\\s*\\d+$`) }).first();
    const row = (id) => page.locator("main button", { hasText: new RegExp(`^${id}gemini`) }).first();
    await c.wait(1300);
    await c.click(row("agy-2"), { after: 1100 });
    await c.click(tab("Codex"), { after: 1100 });
    await c.click(page.locator("main button", { hasText: L(/^Read quota$/, /^读取额度$/) }).first(), { after: 1600 });
    await c.click(tab("Anthropic"), { after: 1100 });
    await c.click(tab("Antigravity"), { after: 700 });
    await c.click(page.locator("main button", { hasText: L(/^All available models/, /^查看全部可用模型/) }).first(), { after: 1300 });
    const test = page.locator('[role="dialog"] button', { hasText: L(/^Test$/, /^测试$/) });
    await c.click(test.nth(1), { after: 3200 });
    await c.press("Escape", 600);
    await c.click(page.locator("main button", { hasText: L(/^Add provider$/, /^添加 Provider$/) }).first(), { after: 900 });
    await c.hover(page.locator('[role="dialog"] button', { hasText: /^Grok/ }).first(), { rest: 400 });
    await c.hover(page.locator('[role="dialog"] button', { hasText: /^Custom URL|^自定义 URL/ }).first(), { rest: 700 });
    await c.press("Escape", 500);
    await c.glide(900, 470, 500);
    await c.wait(400);
  },

  /** The timing wheel turning, a job's panel and the activity log's failures. */
  async scheduler(c) {
    const { page, L } = c;
    await c.wait(1200);
    const wheel = await c.center(card(page, 0).locator("svg").first());
    await c.glide(wheel.box.x + wheel.box.width * 0.2, wheel.box.y + wheel.box.height * 0.3, 700);
    await c.glide(wheel.box.x + wheel.box.width * 0.75, wheel.box.y + wheel.box.height * 0.6, 1300);
    await c.wait(600);
    const job = (re) => page.locator("main button", { hasText: re }).first();
    await c.click(job(L(/^Quota · grok/, /^额度 · grok/)), { after: 2000 });
    await c.click(job(L(/^Quota · grok/, /^额度 · grok/)), { after: 500 });
    await c.click(job(L(/^Auto-update/, /^自动升级/)), { after: 1800 });
    await c.click(page.locator("main button", { hasText: L(/^Failures$/, /^失败$/) }).first(), { after: 1400 });
    await c.click(page.locator("main button", { hasText: L(/^Results$/, /^执行结果$/) }).first(), { after: 600 });
    await c.click(job(L(/^Auto-update/, /^自动升级/)), { after: 500 });
    await c.glide(700, 400, 400);
    await c.scroll(-500, 500);
    await c.click(page.locator(`main button[aria-label="${L("Wheel settings", "时间轮设置")}"]`).first(), { after: 1800 });
    await c.press("Escape", 900);
  },

  /** Per-harness scorecards, the I/O skyline, the call stream filtered to patches and Code Mode. */
  async tools(c) {
    const { page, L } = c;
    await c.wait(500);
    await c.hover(page.locator("main .lg-hcard").nth(3), { rest: 300 });
    const sky = await c.center(card(page, 0).locator("svg").first());
    await c.glide(sky.box.x + sky.box.width * 0.15, sky.box.y + sky.box.height * 0.5, 700);
    await c.glide(sky.box.x + sky.box.width * 0.85, sky.box.y + sky.box.height * 0.5, 1500);
    await c.click(page.locator("main button", { hasText: L(/^Duration$/, /^耗时$/) }).first(), { after: 1100 });
    await c.click(page.locator("main button", { hasText: L(/^Size$/, /^体积$/) }).first(), { after: 500 });
    await c.glide(700, 520, 400);
    await c.scroll(420, 800);
    const chip = (re) => page.locator("main button", { hasText: re }).first();
    await c.click(chip(L(/^Patch\s*\d+$/, /^补丁\s*\d+$/)), { after: 900 });
    await c.click(page.locator("main .lg-call").nth(0), { after: 1900 });
    await c.click(chip(L(/^Patch\s*\d+$/, /^补丁\s*\d+$/)), { after: 400 });
    await c.click(chip(/^CodeMode\s*\d+$/), { after: 900 });
    await c.click(page.locator("main .lg-call").nth(1), { after: 2400 });
    await c.click(chip(/^CodeMode\s*\d+$/), { after: 500 });
    await c.glide(700, 400, 400);
    await c.scroll(-600, 700);
    await c.wait(500);
  },

  /** One captured turn: the three-stage pipeline, timeline, request structure, lg rewrites, output. */
  async context(c) {
    const { page, L } = c;
    await c.wait(900);
    await c.click(page.locator("main button", { hasText: L(/^Rewritten by lg\s*\d+$/, /^lg 改写过\s*\d+$/) }).first(), { after: 900 });
    const rows = page.locator("main tbody tr");
    const n = await rows.count();
    let pick = 0;
    for (let i = 0; i < n; i++) {
      const text = (await rows.nth(i).textContent()) ?? "";
      if (/Oh My Pi/.test(text) && !/Failed|失败|Tool errors|工具出错/.test(text)) {
        pick = i;
        break;
      }
    }
    await c.click(rows.nth(pick), { after: 2600 });
    const tabs = page.locator('[role="dialog"] [role="tab"]');
    const dialog = await page.locator('[role="dialog"]').last().boundingBox();
    if (dialog) await c.glide(dialog.x + dialog.width * 0.5, dialog.y + dialog.height * 0.62, 600);
    await c.scroll(380, 1000);
    await c.wait(1200);
    await c.click(tabs.nth(1), { after: 1700 });
    await c.scroll(320, 900);
    await c.wait(700);
    await c.click(tabs.nth(2), { after: 1700 });
    await c.scroll(260, 800);
    await c.wait(900);
    await c.click(tabs.last(), { after: 1800 });
    await c.press("Escape", 700);
    await c.click(page.locator("main button", { hasText: L(/^Rewritten by lg\s*\d+$/, /^lg 改写过\s*\d+$/) }).first(), { after: 600 });
  },

  /** Low-hit records by cause with one opened, then daily usage, the token mix and totals. */
  async "cache-usage"(c) {
    const { page, L } = c;
    await c.wait(900);
    await c.click(page.locator("main button", { hasText: L(/^Partial hit\s*\d+$/, /^部分命中\s*\d+$/) }).first(), { after: 900 });
    await c.click(page.locator("main tbody tr").first(), { after: 2400 });
    const dialog = await page.locator('[role="dialog"]').last().boundingBox();
    if (dialog) await c.glide(dialog.x + dialog.width * 0.5, dialog.y + dialog.height * 0.6, 600);
    await c.scroll(420, 1000);
    await c.wait(1000);
    await c.press("Escape", 600);
    await c.click(page.locator("main button", { hasText: L(/^All\s*\d+$/, /^全部\s*\d+$/) }).first(), { after: 500 });
    await c.click(page.locator("aside .lg-nav-item").nth(1), { after: 1600 });
    const bars = page.getByRole("button", { name: L(/^(Mon|Tue|Wed|Thu|Fri|Sat|Sun), /, /^\d+月\d+日/) });
    const count = await bars.count();
    for (const k of [0.55, 0.75, 0.92]) await c.hover(bars.nth(Math.floor(count * k)), { ms: 450, rest: 350 });
    await c.click(page.locator("main button", { hasText: L(/^Tokens$/, /^Token$/) }).first(), { after: 1100 });
    await c.click(page.locator("main button", { hasText: L(/^Cache hits$/, /^缓存命中$/) }).first(), { after: 1100 });
    await c.click(page.locator("main button", { hasText: L(/^Cost$/, /^费用$/) }).first(), { after: 500 });
    await c.glide(700, 520, 400);
    await c.scroll(900, 1400);
    await c.wait(1600);
    await c.scroll(-900, 800);
    await c.wait(500);
  },

  /**
   * A live gateway (scripts/readme-demo/routing-demo.sh): clients wired to instances, a fallback
   * stage added, simulated and committed, and a trace that moved after a quota error.
   */
  async routing(c) {
    const { page, L } = c;
    const tab = (en, zh) => page.locator("main button", { hasText: new RegExp(`^${L(en, zh)}$`) }).first();
    // The stand-in upstream starts refusing openai-team, so a live request moves to openai.
    await fetch(`${upstream}/_ctl?tag=team&fail=quota`, { method: "POST" }).catch(() => {});
    const failover = ensureFailover();
    await c.wait(2000);
    await c.hover(page.locator("main").getByText("Codex", { exact: true }).first(), { rest: 700 });
    await c.hover(page.locator("main").getByText("openai-team", { exact: true }).first(), { rest: 800 });
    await c.click(tab("Route graphs", "路由图"), { after: 700 });
    await c.click(page.locator("main button", { hasText: /^coding$/ }).first(), { after: 900 });
    await c.click(page.locator("main button", { hasText: L(/Add fallback stage/, /添加兜底层/) }).first(), { after: 900 });
    await c.click(page.locator('[role="dialog"] label', { hasText: /^openai-backup/ }).first(), { after: 400 });
    await c.click(page.locator('[role="dialog"] button', { hasText: L(/^Add/, /^添加/) }).last(), { after: 1300 });
    await c.click(page.locator("main button", { hasText: L(/Simulate/, /模拟/) }).first(), { after: 700 });
    const dialog = page.locator('[role="dialog"]').last();
    await c.click(dialog.locator("input").first(), { after: 200 });
    await c.type("gpt-6.2-astra", 45);
    const addFailure = dialog.locator("button", { hasText: L(/Add/, /添加/) }).first();
    await c.click(addFailure, { after: 400 });
    await c.hover(dialog.locator("select").nth(0), { rest: 200 });
    await dialog.locator("select").nth(0).selectOption("openai");
    await c.click(addFailure, { after: 400 });
    await c.hover(dialog.locator("select").nth(2), { rest: 200 });
    await dialog.locator("select").nth(2).selectOption("openai-team");
    await c.wait(400);
    await c.click(dialog.locator("button", { hasText: L(/Run/, /运行/) }).first(), { after: 2400 });
    await c.press("Escape", 500);
    await c.click(page.locator("main button", { hasText: L(/Commit/, /提交/) }).last(), { after: 800 });
    await c.click(page.locator('[role="dialog"] input').first(), { after: 200 });
    await c.type(L("Fall back to the backup key", "额度用完时改用备用 key"), 40);
    // The dialog stays open on its "committed" note until closed.
    await c.click(page.locator('[role="dialog"] button', { hasText: L(/Commit/, /提交/) }).last(), { after: 1900 });
    await c.press("Escape", 500);
    await failover;
    for (let i = 0; i < 3 && !page.url().includes("/traces"); i++) await c.click(tab("Traces", "轨迹"), { ms: i ? 250 : 650, after: 900 });
    await c.click(page.locator("main tbody tr", { hasText: /✗ →/ }).first(), { after: 2500 });
    await c.press("Escape", 500);
    await c.glide(700, 300, 400);
    await c.scroll(-1500, 500);
    await c.click(tab("Overview", "总览"), { after: 1800 });
    await fetch(`${upstream}/_ctl?tag=team&fail=none`, { method: "POST" }).catch(() => {});
  },
};

async function main() {
  const demo = base.includes("demo");
  const wanted =
    typeof args.clips === "string"
      ? args.clips.split(",")
      : Object.keys(SCENES).filter((name) => (name === "routing") !== demo);
  for (const name of wanted) {
    const scene = SCENES[name];
    if (!scene) throw new Error(`unknown clip ${name}; known: ${Object.keys(SCENES).join(", ")}`);
    const sep = base.includes("#") ? "" : "#";
    const url = `${base}${sep}/${name === "cache-usage" ? "cache" : name}`;
    const out = await recordClip({
      name: `web-${name}${suffix}`,
      outDir,
      url,
      css: CSS,
      fps: Number(args.fps ?? 6),
      init: { locale, timezone, storage: { lg_locale: locale, theme: "dark" } },
      scene: (c) => scene(Object.assign(c, { L })),
    });
    console.log(`wrote ${path.relative(process.cwd(), out)}`);
  }
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
