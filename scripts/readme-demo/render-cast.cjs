#!/usr/bin/env node
// Renders an asciicast v2 file (from record-terminal.py) to a GIF: the cast plays in real time
// in xterm.js inside a window frame, recorded like the dashboard clips.
//
//   node scripts/readme-demo/render-cast.cjs <in.cast> <out.gif> [--title "lg · route graphs"] [--fps 10]
//
// Needs xterm.js: `npm i @xterm/xterm@5` in this directory, the current one or any directory
// named by --xterm (its node_modules is searched).
"use strict";

const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { recordClip, parseArgs, WIDTH, HEIGHT } = require("./lib.cjs");

const args = parseArgs(process.argv.slice(2));
const [input, output] = process.argv.slice(2).filter((a, i, all) => !a.startsWith("--") && !(all[i - 1] ?? "").startsWith("--"));
if (!input || !output) {
  console.error("usage: render-cast.cjs <in.cast> <out.gif> [--title text] [--fps n] [--xterm dir]");
  process.exit(2);
}

function findXterm() {
  const paths = [args.xterm, __dirname, process.cwd()].filter(Boolean);
  try {
    return path.dirname(path.dirname(require.resolve("@xterm/xterm/lib/xterm.js", { paths })));
  } catch {
    console.error("xterm.js is missing: npm i @xterm/xterm@5 (here, in the current directory, or in --xterm <dir>)");
    process.exit(1);
  }
}

const THEME = {
  background: "#1d1d2d",
  foreground: "#dde1f5",
  cursor: "#dde1f5",
  cursorAccent: "#1d1d2d",
  selectionBackground: "#383d56",
  black: "#2a2d3f",
  red: "#ff6b81",
  green: "#7bd88f",
  yellow: "#f6c177",
  blue: "#7aa2f7",
  magenta: "#c49bf2",
  cyan: "#7dcfff",
  white: "#c8cde6",
  brightBlack: "#6b7091",
  brightRed: "#ff8fa0",
  brightGreen: "#9ce5ab",
  brightYellow: "#ffd699",
  brightBlue: "#9ab8ff",
  brightMagenta: "#d7b8ff",
  brightCyan: "#a4e0ff",
  brightWhite: "#f2f4ff",
};

function page(cast, title, xtermDir) {
  const lines = fs.readFileSync(cast, "utf8").split("\n").filter(Boolean);
  const header = JSON.parse(lines[0]);
  const events = lines.slice(1).map((l) => JSON.parse(l)).filter((e) => e[1] === "o");
  const js = fs.readFileSync(path.join(xtermDir, "lib", "xterm.js"), "utf8");
  const css = fs.readFileSync(path.join(xtermDir, "css", "xterm.css"), "utf8");
  const html = `<!doctype html><html><head><meta charset="utf-8"><style>${css}
html,body{margin:0;height:100%;background:${THEME.background};overflow:hidden}
.bar{height:30px;display:flex;align-items:center;justify-content:center;position:relative;
  font:13px "DejaVu Sans Mono",Menlo,monospace;color:#8e92a9;letter-spacing:.02em}
.dots{position:absolute;left:12px;top:10px;display:flex;gap:7px}
.dots i{width:11px;height:11px;border-radius:50%;display:block}
#term{position:absolute;left:0;right:0;top:38px;bottom:0;display:flex;justify-content:center}
.xterm .xterm-viewport{overflow:hidden!important;background:transparent!important}
</style></head><body>
<div class="bar"><div class="dots"><i style="background:#ff5f57"></i><i style="background:#febc2e"></i><i style="background:#28c840"></i></div>${title.replace(/</g, "&lt;")}</div>
<div id="term"></div>
<script>${js}</script>
<script>
const header = ${JSON.stringify({ width: header.width, height: header.height })};
const events = ${JSON.stringify(events)};
const term = new Terminal({ cols: header.width, rows: header.height, fontFamily: '"DejaVu Sans Mono", Menlo, Consolas, monospace',
  fontSize: 20, lineHeight: 1.12, theme: ${JSON.stringify(THEME)}, allowProposedApi: true, cursorBlink: false, scrollback: 0, drawBoldTextInBrightColors: false });
term.open(document.getElementById("term"));
window.fit = async () => {
  const box = document.getElementById("term").getBoundingClientRect();
  for (let size = 22; size >= 11; size--) {
    term.options.fontSize = size;
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    const s = document.querySelector(".xterm-screen").getBoundingClientRect();
    if (s.width <= box.width - 24 && s.height <= box.height - 10) return size;
  }
  return 11;
};
window.play = () => new Promise((resolve) => {
  const t0 = performance.now();
  let i = 0;
  const tick = () => {
    const now = (performance.now() - t0) / 1000;
    let chunk = "";
    while (i < events.length && events[i][0] <= now) chunk += events[i++][2];
    if (chunk) term.write(chunk);
    if (i < events.length) setTimeout(tick, Math.max(4, Math.min(40, (events[i][0] - now) * 1000)));
    else term.write("", resolve);
  };
  tick();
});
</script></body></html>`;
  const file = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "lg-cast-")), "cast.html");
  fs.writeFileSync(file, html);
  return file;
}

async function main() {
  const title = args.title ?? "lg";
  const html = page(input, title, findXterm());
  const out = path.resolve(output);
  await recordClip({
    name: path.basename(out, ".gif"),
    outDir: path.dirname(out),
    url: `file://${html}`,
    fps: Number(args.fps ?? 10),
    cursor: false,
    init: { settleMs: 300 },
    setup: async (p) => p.evaluate(() => window.fit()),
    scene: async (c) => {
      await c.page.evaluate(() => window.play());
      await c.wait(Number(args.hold ?? 700));
    },
  });
  fs.rmSync(path.dirname(html), { recursive: true, force: true });
  console.log(`wrote ${path.relative(process.cwd(), out)} (${WIDTH}x${HEIGHT})`);
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
