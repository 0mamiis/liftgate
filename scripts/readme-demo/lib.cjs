// Shared helpers for the README demo recorders: a Chromium page whose screen is captured with
// the DevTools screencast, a drawn cursor (headless Chromium paints none), eased mouse moves,
// and GIF encoding with ffmpeg. Needs Node 20+, Playwright with Chromium, and ffmpeg on PATH.
"use strict";

const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

let playwright;
try {
  playwright = require("playwright");
} catch {
  console.error("Playwright is missing: npm i -g playwright && npx playwright install chromium");
  process.exit(1);
}

const WIDTH = 1280;
const HEIGHT = 800;

// A pointer drawn in the page; it follows real mouse events, so every move below shows.
const CURSOR_SCRIPT = `
(() => {
  if (window.__lgCursor) return;
  window.__lgCursor = true;
  const install = () => {
    const c = document.createElement("div");
    c.id = "lg-demo-cursor";
    c.innerHTML = '<svg width="22" height="22" viewBox="0 0 24 24"><path d="M5 2.5v17.2l4.3-4.1 2.7 6.3 3-1.3-2.7-6.2h6z" fill="#fff" stroke="#111" stroke-width="1.4" stroke-linejoin="round"/></svg>';
    c.style.cssText = "position:fixed;left:0;top:0;z-index:2147483647;pointer-events:none;transform:translate(-100px,-100px);transition:none;filter:drop-shadow(0 1px 2px rgba(0,0,0,.45))";
    const ring = document.createElement("div");
    ring.style.cssText = "position:absolute;left:-11px;top:-11px;width:30px;height:30px;border-radius:50%;background:rgba(80,140,255,.35);opacity:0;transform:scale(.4)";
    c.appendChild(ring);
    document.documentElement.appendChild(c);
    window.addEventListener("mousemove", (e) => { c.style.transform = "translate(" + (e.clientX - 4) + "px," + (e.clientY - 2) + "px)"; }, true);
    window.addEventListener("mousedown", () => {
      ring.animate([{ opacity: 0.9, transform: "scale(.4)" }, { opacity: 0, transform: "scale(1.3)" }], { duration: 380, easing: "ease-out" });
    }, true);
  };
  if (document.documentElement) install(); else document.addEventListener("DOMContentLoaded", install);
})();
`;

/**
 * Opens a page, records it with the DevTools screencast while `scene(ctl)` runs, and writes
 * `<outDir>/<name>.gif`. `setup(page)` runs before the recording starts; `cursor: false` leaves
 * the pointer out.
 */
async function recordClip({ name, outDir, url, init = {}, css = "", fps = 8, scene, setup, cursor = true, colors = 256 }) {
  const browser = await playwright.chromium.launch();
  const context = await browser.newContext({
    viewport: { width: WIDTH, height: HEIGHT },
    deviceScaleFactor: 1,
    colorScheme: "dark",
    locale: init.locale === "zh" ? "zh-CN" : "en-US",
    ...(init.timezone ? { timezoneId: init.timezone } : {}),
  });
  await context.addInitScript(
    ({ storage, cursor, style }) => {
      for (const [k, v] of Object.entries(storage)) window.localStorage.setItem(k, v);
      // eslint-disable-next-line no-new-func
      new Function(cursor)();
      if (style) {
        const add = () => {
          const s = document.createElement("style");
          s.textContent = style;
          document.head.appendChild(s);
        };
        if (document.head) add(); else document.addEventListener("DOMContentLoaded", add);
      }
    },
    { storage: init.storage ?? {}, cursor: cursor ? CURSOR_SCRIPT : "", style: css },
  );
  const page = await context.newPage();
  await page.goto(url);
  await page.waitForTimeout(init.settleMs ?? 2500);
  if (setup) await setup(page);

  const ctl = makeController(page);
  if (cursor) await ctl.park();

  const cdp = await context.newCDPSession(page);
  const frames = [];
  cdp.on("Page.screencastFrame", (f) => {
    frames.push({ data: f.data, t: f.metadata.timestamp });
    cdp.send("Page.screencastFrameAck", { sessionId: f.sessionId }).catch(() => {});
  });
  await cdp.send("Page.startScreencast", { format: "png", maxWidth: WIDTH, maxHeight: HEIGHT, everyNthFrame: 1 });
  const start = Date.now() / 1000;
  await page.waitForTimeout(400);
  try {
    await scene(ctl);
  } catch (e) {
    await page.screenshot({ path: path.join(outDir, `${name}.error.png`) }).catch(() => {});
    await browser.close();
    throw e;
  }
  const end = Date.now() / 1000;
  await cdp.send("Page.stopScreencast");
  await browser.close();

  if (frames.length === 0) throw new Error(`${name}: no frames captured`);
  const out = path.join(outDir, `${name}.gif`);
  encodeGif(frames, start, end, fps, out, colors);
  return out;
}

/** Keeps at most `fps` frames per second (the newest of each slot) and encodes them. */
function encodeGif(frames, start, end, fps, out, colors) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "lg-demo-"));
  const step = 1 / fps;
  const kept = [];
  for (const f of frames) {
    const slot = Math.floor((Math.max(f.t, start) - start) / step);
    if (kept.length > 0 && kept[kept.length - 1].slot === slot) kept[kept.length - 1] = { ...f, slot };
    else kept.push({ ...f, slot });
  }
  let list = "";
  kept.forEach((f, i) => {
    const file = path.join(dir, `f${String(i).padStart(5, "0")}.png`);
    fs.writeFileSync(file, Buffer.from(f.data, "base64"));
    const next = i + 1 < kept.length ? kept[i + 1].slot * step : end - start;
    const dur = Math.max(step, next - f.slot * step);
    list += `file '${file}'\nduration ${dur.toFixed(3)}\n`;
  });
  list += `file '${path.join(dir, `f${String(kept.length - 1).padStart(5, "0")}.png`)}'\n`;
  fs.writeFileSync(path.join(dir, "list.txt"), list);
  const filter =
    `[0:v]split[a][b];[a]palettegen=max_colors=${colors}:stats_mode=full:reserve_transparent=0[p];` +
    `[b][p]paletteuse=dither=none:diff_mode=rectangle`;
  const r = spawnSync(
    "ffmpeg",
    ["-v", "error", "-y", "-f", "concat", "-safe", "0", "-i", path.join(dir, "list.txt"), "-filter_complex", filter, "-loop", "0", out],
    { stdio: "inherit" },
  );
  fs.rmSync(dir, { recursive: true, force: true });
  if (r.status !== 0) throw new Error(`ffmpeg failed for ${out}`);
}

function ease(t) {
  return t < 0.5 ? 2 * t * t : 1 - (-2 * t + 2) ** 2 / 2;
}

function makeController(page) {
  let x = WIDTH * 0.62;
  let y = HEIGHT * 0.55;
  const ctl = {
    page,
    wait: (ms) => page.waitForTimeout(ms),
    async park() {
      await page.mouse.move(x, y);
    },
    /** Glides the pointer to (tx, ty) along an eased path. */
    async glide(tx, ty, ms = 650) {
      const steps = Math.max(8, Math.round(ms / 40));
      const sx = x;
      const sy = y;
      for (let i = 1; i <= steps; i++) {
        const k = ease(i / steps);
        await page.mouse.move(sx + (tx - sx) * k, sy + (ty - sy) * k);
        await page.waitForTimeout(ms / steps);
      }
      x = tx;
      y = ty;
    },
    locate(target) {
      return typeof target === "string" ? page.locator(target).first() : target;
    },
    async center(target) {
      const loc = ctl.locate(target);
      await loc.waitFor({ state: "visible", timeout: 10000 });
      await loc.scrollIntoViewIfNeeded();
      const box = await loc.boundingBox();
      if (!box) throw new Error(`no box for ${target}`);
      return { x: box.x + Math.min(box.width / 2, 60), y: box.y + box.height / 2, box };
    },
    /**
     * Glides to an element, measuring it again on every step: live views move rows around
     * while the pointer travels.
     */
    async reach(target, { ms = 650, dx = 0, dy = 0 } = {}) {
      const loc = ctl.locate(target);
      let c = await ctl.center(loc);
      const steps = Math.max(8, Math.round(ms / 40));
      const sx = x;
      const sy = y;
      for (let i = 1; i <= steps; i++) {
        if (i % 3 === 0 || i === steps) {
          const box = await loc.boundingBox().catch(() => null);
          if (box) c = { x: box.x + Math.min(box.width / 2, 60), y: box.y + box.height / 2, box };
        }
        const k = ease(i / steps);
        x = sx + (c.x + dx - sx) * k;
        y = sy + (c.y + dy - sy) * k;
        await page.mouse.move(x, y);
        await page.waitForTimeout(ms / steps);
      }
      return c;
    },
    /** Moves to an element and rests on it. */
    async hover(target, { ms = 650, rest = 500, dx = 0, dy = 0 } = {}) {
      const c = await ctl.reach(target, { ms, dx, dy });
      await page.waitForTimeout(rest);
      return c;
    },
    /** Moves to an element, clicks it and waits `after` ms. */
    async click(target, { ms = 650, after = 900, dx = 0, dy = 0 } = {}) {
      const c = await ctl.reach(target, { ms, dx, dy });
      await page.waitForTimeout(120);
      const box = await ctl.locate(target).boundingBox().catch(() => null);
      if (box) {
        x = box.x + Math.min(box.width / 2, 60) + dx;
        y = box.y + box.height / 2 + dy;
        await page.mouse.move(x, y);
      }
      await page.mouse.down();
      await page.waitForTimeout(70);
      await page.mouse.up();
      await page.waitForTimeout(after);
      return c;
    },
    /** Scrolls the page under the pointer in small wheel steps. */
    async scroll(dy, ms = 900) {
      const steps = Math.max(6, Math.round(ms / 40));
      for (let i = 0; i < steps; i++) {
        await page.mouse.wheel(0, dy / steps);
        await page.waitForTimeout(ms / steps);
      }
      await page.waitForTimeout(250);
    },
    async type(text, delay = 70) {
      await page.keyboard.type(text, { delay });
    },
    async press(key, after = 400) {
      await page.keyboard.press(key);
      await page.waitForTimeout(after);
    },
  };
  return ctl;
}

/** Parses `--key value` / `--flag` arguments. */
function parseArgs(argv) {
  const args = {};
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (!a.startsWith("--")) continue;
    const key = a.slice(2);
    const next = argv[i + 1];
    if (next === undefined || next.startsWith("--")) args[key] = true;
    else {
      args[key] = next;
      i++;
    }
  }
  return args;
}

module.exports = { recordClip, parseArgs, WIDTH, HEIGHT };
