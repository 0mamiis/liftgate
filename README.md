<p align="center">
  <img src="packaging/icons/app_icon.svg" width="76" alt="Liftgate icon">
</p>

<h1 align="center">Liftgate</h1>

<p align="center">
  <strong>Lift</strong>&nbsp;+&nbsp;<strong>gate</strong>way · <em>Lift any model into every agent.</em>
</p>

<p align="center">
  <a href="https://github.com/acking-you/liftgate/releases/latest"><img alt="CLI release" src="https://img.shields.io/github/v/release/acking-you/liftgate?color=355ACF&label=CLI"></a>
  <a href="https://github.com/acking-you/liftgate/actions/workflows/syntax-check.yml"><img alt="CI" src="https://github.com/acking-you/liftgate/actions/workflows/syntax-check.yml/badge.svg"></a>
  <a href="https://www.rust-lang.org"><img alt="rust 1.100.0" src="https://img.shields.io/badge/rust-1.100.0-355ACF.svg"></a>
  <a href="#license"><img alt="license" src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-355ACF.svg"></a>
</p>

<p align="center">
  <strong>English</strong> · <a href="README.zh-CN.md">中文</a>
</p>

> [!WARNING]
> Liftgate is pre-1.0: flags, endpoints and defaults can change without
> notice. Bug reports and feedback are welcome.

Liftgate is a local, harness-aware gateway between your coding agents and the
models behind them. Keep using Codex CLI, Codex App, Claude Code, Claude
Desktop, OpenCode, Oh My Pi (`omp`), or your own SDK code unchanged: they talk
standard OpenAI Responses or Anthropic Messages to Liftgate, and Liftgate runs
each turn on the provider you pick — Google Antigravity through the official
`agy acp` interface, the OpenAI, Anthropic and Gemini platform APIs, local
`codex app-server` / `grok` agents, or any compatible endpoint — while
reshaping the harness's context for that provider and showing you exactly what
went over the wire.

Run it from the terminal with **`lg`** / **`liftgate`** (CLI + full-screen TUI +
embedded Web observability dashboard).

## See it in action

Every clip below is a real recording, not a mock-up: each harness was launched
with `lg` in a small demo repository, given one task, and routed to Grok 4.7
(`-P grok-acp`) through a local gateway. Sped-up stretches, mostly time spent
waiting on the model, are marked with a speed badge in the top-right corner;
everything else plays in real time.

### `lg` in the terminal

<p align="center">
  <img src="assets/readme/demo/lg-menu.gif" width="100%" alt="Running lg opens the command center menu; lg m -i filters and picks the default model, lg provider lists providers and their readiness, and lg st shows gateway health, the session pool and token metrics.">
</p>

<details>
<summary>More clips: Codex CLI, Claude Code, OpenCode and Oh My Pi sessions, and <code>lg top</code></summary>

One command starts each harness on the gateway. Credentials, the provider
route and the live model catalog exist only inside the launched session, and
your global configs stay untouched when it exits.

<table>
  <tr>
    <td width="50%"><img src="assets/readme/demo/lg-cx.gif" width="100%" alt="lg cx -P grok-acp starts Codex CLI; Codex plans, edits fib.py with functools.lru_cache and runs it."><br><sub><b>Codex CLI</b> · <code>lg cx -P grok-acp</code></sub></td>
    <td width="50%"><img src="assets/readme/demo/lg-cc.gif" width="100%" alt="lg cc -P grok-acp starts Claude Code, which writes unittest tests for fib() and runs them."><br><sub><b>Claude Code</b> · <code>lg cc -P grok-acp</code></sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="assets/readme/demo/lg-oc.gif" width="100%" alt="lg oc -P grok-acp starts OpenCode, which adds a command-line argument to fib.py and runs it with 15."><br><sub><b>OpenCode</b> · <code>lg oc -P grok-acp</code></sub></td>
    <td width="50%"><img src="assets/readme/demo/lg-omp.gif" width="100%" alt="lg omp -P grok-acp starts Oh My Pi, which adds type hints and a docstring to fib() and shows git diff."><br><sub><b>Oh My Pi</b> · <code>lg omp -P grok-acp</code></sub></td>
  </tr>
</table>

`lg top` follows the same traffic live in the terminal: running and recent
turns with their cache hit rate, a per-turn inspector, and the model catalog.

<p align="center">
  <img src="assets/readme/demo/lg-top.gif" width="100%" alt="lg top lists turns from Codex, Claude Code, OpenCode and Oh My Pi with hit rate, tokens and latency, opens a turn inspector, and switches to the models tab.">
</p>

</details>

### Web dashboard: context and traces

The dashboard at `http://127.0.0.1:8787/` (`lg ui`) shows what each harness
sent, what Liftgate changed, and what reached the provider.

**Overview.** Turns from every harness stream in while they run. Cache hit
rate per turn and tool activity are charted, recent requests filter by
harness, provider or session, and each row opens the turn's latency, token
mix and tool calls.

<p align="center">
  <img src="assets/readme/demo/web-overview.gif" width="100%" alt="The Overview view shows running turns from four harnesses, the per-turn cache hit-rate chart and tool pulse, harness filter chips, and a turn detail sheet.">
</p>

<details>
<summary>More clips: Full context trace, Tool calls, Cache and usage</summary>

**Full context.** Each captured turn traces the context through three stages:
the raw harness input, Liftgate's provider-specific optimization, and the
final upstream request. The timeline lists every message and tool round trip,
the request structure shows where the tokens go, and **lg rewrites** diffs each
change Liftgate made (for example a distilled system prompt) against the
original.

<p align="center">
  <img src="assets/readme/demo/web-context.gif" width="100%" alt="A captured Oh My Pi turn: the three-stage pipeline shows the system prompt shrinking from 13.0 KB to 772 B and the tools from 11 to 7; the timeline, request structure with diff, lg rewrites and model output tabs follow.">
</p>

**Tool calls.** Every tool call from every harness, with its route (client
round trip or answered by the gateway), duration, and full input and output.
Patches render as diffs and Code Mode scripts with syntax highlighting. The I/O
skyline plots one column per call.

<p align="center">
  <img src="assets/readme/demo/web-tools.gif" width="100%" alt="The Tool calls view: per-harness scorecards, the I/O skyline, the call stream filtered to patches and then CodeMode, and an inspector showing a patch diff and a Python eval script with its output.">
</p>

**Cache and usage.** Low-hit turns are kept with the reason the cache missed
(cold start, partial hit, lost warm session) and the context composition.
Usage and cost break down by day, model and provider.

<p align="center">
  <img src="assets/readme/demo/web-cache-usage.gif" width="100%" alt="The Cache view filters low-hit records by cause and opens one with its routing and context composition; the Usage view shows daily cost, tokens and cache hits, the token mix, and per-provider and per-model totals.">
</p>

</details>

## Works with

<table>
  <tr>
    <td align="center" width="16%"><a href="docs/usage.md#codex-cli"><img src="assets/readme/openai.svg" width="36" alt=""><br><b>Codex CLI &amp; App</b></a><br><sub>OpenAI Responses</sub></td>
    <td align="center" width="16%"><a href="docs/usage.md#claude-code"><img src="assets/readme/claude.svg" width="36" alt=""><br><b>Claude Code &amp; Desktop</b></a><br><sub>Anthropic Messages</sub></td>
    <td align="center" width="16%"><a href="docs/usage.md#opencode"><img src="assets/readme/opencode.svg" width="36" alt=""><br><b>OpenCode</b></a><br><sub><code>lg oc</code> · Code Mode</sub></td>
    <td align="center" width="16%"><a href="docs/usage.md#oh-my-pi-omp"><img src="assets/readme/omp.svg" width="36" alt=""><br><b>Oh My Pi</b></a><br><sub><code>lg omp</code> · Code Mode</sub></td>
    <td align="center" width="18%"><a href="docs/api.md#openai-responses"><img src="assets/readme/openai.svg" width="36" alt=""><br><b>OpenAI SDKs</b></a><br><sub><code>/v1/responses</code></sub></td>
    <td align="center" width="18%"><a href="docs/api.md#anthropic-messages"><img src="assets/readme/anthropic.svg" width="36" alt=""><br><b>Anthropic SDKs</b></a><br><sub><code>/v1/messages</code></sub></td>
  </tr>
</table>

Any other harness that speaks either API connects the same way
([API](docs/api.md)).

## Runs on

| Provider | How Liftgate reaches it | Pick it with |
| --- | --- | --- |
| **Google Antigravity** (default) | official `agy acp` (stdio ACP), warm session pool | `lg agy login` |
| **OpenAI Platform** | `/v1/responses` | `lg cx -P openai` |
| **Anthropic Platform** | `/v1/messages`, cache breakpoints aligned | `lg cc -P anthropic` |
| **Google Gemini API** | `streamGenerateContent` | `lg oc -P gemini` |
| **Codex App-Server** / **Grok** | official `codex app-server` / `grok agent stdio` | `-P codex-app-server`, `-P grok-acp` |
| **Anything compatible** (vLLM, LM Studio, proxies) | your endpoint, your key | `lg provider add my-llm --driver openai --endpoint …` |

Any harness runs on any provider, one session at a time, without touching
global configs ([providers guide](docs/providers.md)).

## Install

Install prebuilt `lg` and `liftgate` binaries (with the Web dashboard embedded
and `SHA256SUMS` verified fail-closed) in one command:

**macOS / Linux / FreeBSD**

```bash
curl -fsSL https://raw.githubusercontent.com/acking-you/liftgate/main/scripts/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://raw.githubusercontent.com/acking-you/liftgate/main/scripts/install.ps1 | iex
```

`LIFTGATE_VERSION=v0.2.5` pins a tag, `LIFTGATE_BIN_DIR` sets the install
directory, and `LIFTGATE_NO_MODIFY_PATH=1` skips updating `PATH`. Once
installed, run `lg upgrade` anytime to update in place.

<details>
<summary>Other CLI install methods (<code>cargo binstall</code>, GitHub Releases, source build)</summary>

```bash
# Prebuilt archive via cargo-binstall
cargo binstall liftgate

# Build from a local checkout (Rust 1.100.0; embeds Web UI automatically when Bun is installed)
cargo install --path crates/liftgate --locked
```

Prebuilt 17-target archives (static `musl` Linux, `glibc` Linux, macOS
ARM64/Intel, Windows x64/ARM64/x86, FreeBSD) are also available directly on the
[latest CLI release](https://github.com/acking-you/liftgate/releases/latest).

</details>

## Quick start

Once **`lg`** (identical to `liftgate`) is installed, install the official
`agy` CLI if needed, sign in, and launch your agent:

```bash
# 1. One-time Antigravity CLI setup & sign-in
lg agy install                          # download & SHA-512-verify official `agy` CLI
lg proxy 7890                           # optional: force proxy into `agy` (`lg proxy off` restores direct default)
lg agy login                            # sign in to Google Antigravity interactively via `agy acp --login`

# 2. Launch agents with zero config pollution (auto-starts background gateway)
lg                                      # interactive command center in your terminal
lg cx                                   # launch Codex CLI in current dir (0 side effects on exit)
lg cx resume                            # browse & resume Codex sessions (`--last`, `--all`, `fork`, `agents`)
lg cxa                                  # launch Codex App across Win/macOS/Linux (isolated profile)
lg cc                                   # launch Claude Code in current dir (0 side effects on exit)
lg cc -r                                # browse & resume Claude sessions (`lg cc resume`, `-c`, `fork`, `agents`)
lg cd                                   # launch Claude Desktop across Win/macOS/Linux (auto-restores on exit)
lg oc                                   # launch OpenCode in current dir (0 side effects on exit)
lg oc -c                                # continue latest OpenCode session (`-s <ID>`, `--full-code-mode`, `run`)
lg omp                                  # launch Oh My Pi (`omp`) in current dir (0 side effects on exit)
lg omp -c                               # continue latest `omp` session (`-r`, `--full-code-mode`, `models`)
```

Bring other providers (optional) — keys go to an owner-only vault, never argv:

```bash
lg provider                             # providers, readiness, the default (★)
lg provider login openai                # store a key (hidden prompt) and test it
lg cx -P openai                         # this Codex session on OpenAI; nothing global changes
lg cc -P anthropic@passthrough          # Claude Code on Anthropic, context forwarded verbatim
lg provider use anthropic               # default for new sessions (running ones stay put)
```

Monitor live traffic, hot-switch models, or sync persistent configs from anywhere:

```bash
lg agy                   # inspect `agy` version, login status, forced proxy & idle auto-update
lg remote 10.0.0.8:8787  # route `lg cx`/`cc`/`oc`/`omp`/`top` to a remote Liftgate host (`lg remote local` resets)
lg top                   # full-screen real-time terminal dashboard (turns, pool, models, logs)
lg m -i                  # interactively filter & hot-switch default Antigravity model
lg up --open             # start background gateway + open embedded Web dashboard
lg st                    # health, PID, session pool, token metrics & active turns
lg cfg -g                # losslessly merge ~/.claude, ~/.codex, ~/.config/opencode & ~/.omp (--uninstall to remove)
lg upgrade               # check GitHub Releases (--check) & self-upgrade `lg` + `liftgate`
lg down                  # gracefully stop the background gateway
```

Running straight from a source checkout via `./run-gateway.{sh,cmd}` works as
well. Full command reference and SDK examples:
[usage guide](docs/usage.md).

## What it does

- **Official interfaces only** — talks to Antigravity only through `agy acp`,
  the Agent Client Protocol the CLI ships for editors, so login, tokens, quota
  and TLS stay inside `agy` ([why ACP](docs/architecture.md#why-acp)); other
  providers are reached through their public APIs with your own keys or their
  official CLIs.
- **Any harness on any provider** — pick a provider per session (`-P`), per
  SDK base URL (`/p/<id>`), or as the default; running sessions stay pinned to
  the provider they started on, and `429`s are never "fixed" by silently
  switching providers or models ([providers](docs/providers.md)).
- **Optimized or verbatim** — by default Liftgate distills bulky harness system
  prompts, folds oversized tool catalogs behind 0-RTT search and heals Code Mode
  scripts for the target provider; `passthrough` forwards the harness context
  untouched so you can compare, and every capture shows raw input → gateway
  optimization → final upstream wire.
- **Built-in `agy` setup, proxy & idle auto-update** — install `agy` with
  `lg agy install` (SHA-512 verified), sign in with `lg agy login`, optionally
  force an outbound proxy into `agy` with `lg proxy <port|url>` (default:
  direct, no proxy), and keep `agy` automatically updated while the gateway is
  idle (`lg agy auto-update`).
- **Two standard APIs** — OpenAI Responses and Anthropic Messages, streamed,
  with tool calls, thinking, images and token counting, on any upstream
  ([API](docs/api.md)).
- **Your agent keeps the tools** — ACP sessions run in an empty directory with
  no host workspace access, so file edits and shell commands stay in Codex,
  Claude Code, OpenCode, or Oh My Pi (`omp`); web search and an SSRF-safe web
  fetch run in the gateway
  ([inference-only sessions](docs/architecture.md#inference-only-sessions)).
- **Warm sessions** — each request's history is matched to a pooled ACP
  session and only the new turn is sent ([session reuse](docs/architecture.md#session-reuse)).
- **Verified context windows** — Codex, Claude Code, OpenCode, and Oh My Pi compact cleanly within
  empirically verified ACP session windows (`500k / 425k` for Gemini, safely
  below Antigravity's `524,288`-token internal compaction threshold) with
  single-turn prompts and zero synthetic replay turns ([context policy](docs/usage.md#context-windows)).
- **Live model catalog** — `/v1/models` and a Codex catalog list every model
  your account can use, so `/model` pickers show Antigravity models
  ([Codex setup](docs/usage.md#codex-cli)).
- **No silent downgrade & Flash fast lanes** — upstream `429` rate limits surface
  immediately on the exact model you asked for without silent fallback, while
  titles, recaps and Auto Mode classifiers use the fastest
  Flash model without touching your main session ([model routing](docs/architecture.md#model-routing)).
- **Web & terminal dashboards** — inspect live turns, evict pooled sessions,
  switch models, providers and optimization, and tail `agy` logs either in the
  browser (`http://127.0.0.1:8787/`, in Chinese or English, with per-model,
  per-provider and per-day usage and USD cost) or right inside your terminal
  with `lg top` ([dashboard](docs/usage.md#dashboard)).

## How it works

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/how-it-works-dark.svg">
  <img src="assets/readme/how-it-works-light.svg" width="100%" alt="Codex CLI, Claude Code and SDKs send stateless HTTP requests to Liftgate, which translates them, reuses a warm session, and streams events back; it talks JSON-RPC over stdio to one agy acp process per session, and only agy holds the credentials for Google Antigravity.">
</picture>

Standard LLM APIs are stateless: every request carries the whole
conversation. Liftgate normalizes each request once, picks the provider
(explicit route → session pin → default), reshapes the context for that
provider, and then either keeps a warm stateful session (`agy acp`,
`codex app-server`, `grok`) and forwards only what is new, or calls the
provider's HTTP API and replays the state it needs (response history, thought
signatures). Every upstream event streams back as OpenAI or Anthropic events.
See [architecture](docs/architecture.md).

## Documentation

| | |
| --- | --- |
| **Use** | [Usage guide](docs/usage.md) · [Providers](docs/providers.md) · [Remote gateway](docs/remote.md) · [Codex CLI](docs/usage.md#codex-cli) · [Claude Code](docs/usage.md#claude-code) · [OpenCode](docs/usage.md#opencode) · [Oh My Pi](docs/usage.md#oh-my-pi-omp) · [Dashboard](docs/usage.md#dashboard) · [Flags](docs/usage.md#flags-and-environment) |
| **Reference** | [API](docs/api.md) · [Architecture](docs/architecture.md) |
| **Project** | [Changelog](CHANGELOG.md) · [Rust standard](docs/2026-11-09-RUST.md) · [AGENTS.md](AGENTS.md) |

All pages: [docs index](docs/README.md).

## Contributing

Build, lint and test commands, architecture rules and the Rust standard every
change follows are in [AGENTS.md](AGENTS.md); note user-visible changes in
[CHANGELOG.md](CHANGELOG.md).

## License

Either [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your
option. The client marks in `assets/readme/` come from Simple Icons (CC0) and
belong to their owners ([notice](assets/readme/NOTICE.txt)).
