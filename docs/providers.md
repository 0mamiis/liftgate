# Providers

Liftgate started as a way to put Google Antigravity behind standard APIs. Since
0.3.0 the same gateway can route any harness to **any provider**: Antigravity,
the OpenAI, Anthropic and Gemini platform APIs, local CLI agents (`codex
app-server`, `grok`), or any OpenAI-, Anthropic- or Gemini-compatible endpoint
(vLLM, LM Studio, a company proxy). The harness keeps speaking OpenAI Responses
or Anthropic Messages to Liftgate; Liftgate translates, optimizes, and forwards.

[中文](providers.zh-CN.md)

## At a glance

```bash
lg provider                      # list providers, readiness, the default (★)
lg provider login openai         # store an API key (hidden prompt) and test it
lg cx -P openai                  # one Codex session on OpenAI; nothing global changes
lg cc -P anthropic@passthrough   # Claude Code on Anthropic, context forwarded verbatim
lg provider use anthropic        # make it the default for new sessions
lg provider show anthropic       # capabilities, models, base URLs for SDKs
```

The dashboard's **Providers** view (`#/providers`) manages everything
interactively: add, edit, enable/disable, delete or reset providers, store keys
(write-only), pick models from each endpoint's live catalog, test, and change
the default or the optimization policy. `lg top` shows the default provider and
optimization mode in its header.

## Add a second Antigravity login

![Example telemetry showing one request on the selected agy-2 instance.](assets/provider-instance-flow.png)

1. Open **Providers**, select **Antigravity ACP** and click **Add instance**. The gateway assigns an ID such as `agy-2` and selects it. The default provider stays unchanged.
2. On a same-origin loopback dashboard, choose **Open login terminal** and complete Google's sign-in in the official CLI. On a remote or headless gateway, run the displayed `lg provider login agy-2` on the gateway host. Profiles with a custom command, arguments, proxy or state path also use the CLI.
3. Click **Test** to inspect backend connectivity. The CLI owns the login. The gateway does not inspect tokens or identify the Google account from a connectivity check.
4. Route a client with `lg cx -P agy-2`, or select **Make default** for new unpinned requests. Reopen the inspector directly at `#/providers/agy-2`. A moving connection indicates a request currently attributed to that instance.
5. **View instance quota** queries just the selected instance. The official AGY print-mode quota command currently has no isolated profile selector. An isolated AGY instance therefore reports unsupported. Its inspector never substitutes the default account's quota.

## Built-in providers

| Id | Kind | Talks to | Credentials |
| --- | --- | --- | --- |
| `agy` | local CLI session | `agy acp` (Google Antigravity) | `lg agy login` (never read by Liftgate) |
| `openai` | HTTP API | OpenAI `/v1/responses` | `OPENAI_API_KEY` or `lg provider login openai` |
| `anthropic` | HTTP API | Anthropic `/v1/messages` | `ANTHROPIC_API_KEY` or `lg provider login anthropic` |
| `gemini` | HTTP API | Gemini `streamGenerateContent` | `GEMINI_API_KEY` / `GOOGLE_API_KEY` or `lg provider login gemini` |
| `codex-app-server` | local CLI session | `codex app-server` (stdio JSON-RPC) | the Codex CLI's own login, or a stored OpenAI key |
| `grok-acp` | local CLI session | `grok agent stdio` (ACP) | the `grok` CLI's own login, or a stored / exported `XAI_API_KEY` |

**Readiness.** Each provider is `ready`, `missing_credentials` (its key source
resolves to nothing), or `disabled`. `lg provider`, `lg top` and the dashboard
show it; `lg top`'s `p` hotkey and the dashboard's "Make default" only offer
ready providers, and the dashboard warns when the default cannot serve requests.

## Choosing a provider per request

Every request resolves its provider in this order; the first match wins:

1. **Explicit.** A launcher flag (`-P/--provider <spec>`), a `/p/<spec>/…` base
   URL, or an `x-liftgate-provider` header.
2. **Sticky session.** A session keeps the provider it started on, even if the
   default changes meanwhile. Liftgate pins caller session ids (Codex thread
   ids, Claude Code session metadata, OpenCode / Oh My Pi session headers,
   `previous_response_id`, or the first exchange for clients that send none) in
   `~/.liftgate/session-affinity.json` for 7 days.
3. **Default.** The active provider (`lg provider use <id>`).

A `<spec>` is `<provider>`, `<provider>@<mode>` or `@<mode>`, where mode is
`optimized` or `passthrough`. `@passthrough` keeps the provider rule above and
only changes the optimization.

Liftgate never fails over between providers or models: a `429` or quota error
from the chosen provider reaches the client as `429` on the model it asked for.

### Launchers

All launchers take the same two flags, scoped to that one session:

```bash
lg cx  -P openai                 # Codex CLI
lg cxa -P anthropic              # Codex App
lg cc  -P anthropic@passthrough  # Claude Code
lg cd  -P openai                 # Claude Desktop
lg oc  --provider gemini         # OpenCode
lg omp -P my-vllm --opt passthrough
lg pi  -P codex-app-server       # Pi
lg dsh -P grok-acp               # DeepSeek Harness
```

`-P` is uppercase on purpose: lowercase `-p` always belongs to the harness
(Codex `--profile`, Claude Code, Oh My Pi and Pi `--print`, OpenCode
`--prompt`, DeepSeek Harness profile flags such as `lg dsh headless -p`).
The launcher fetches the provider's model catalog for the harness's model
picker and points the child at `/p/<spec>`, so global configs stay untouched.

### SDKs and other harnesses

```bash
export OPENAI_BASE_URL=http://127.0.0.1:8787/p/openai/v1      # OpenAI SDKs, Codex-style clients
export ANTHROPIC_BASE_URL=http://127.0.0.1:8787/p/anthropic   # Anthropic SDKs, Claude-style clients
```

Ingress and upstream protocols are independent: a Claude Code session can run
on OpenAI, and a Codex session on Anthropic or Gemini. When they match (OpenAI
Responses → `openai`, Anthropic Messages → `anthropic`) Liftgate uses an
isomorphic fast path.

## Managing providers

```bash
lg provider list|ls                               # table (default when no subcommand)
lg provider show|info <id>                        # details + routing snippets
lg provider add|set <id> [options]                # register or reconfigure
lg provider login|key <id> [--env VAR] [--no-test]
lg provider logout <id>                           # forget the stored key
lg provider use|select <id>                       # default for new sessions
lg provider enable|disable <id>
lg provider test [<id> | --all]
lg provider models [<id>]
lg provider opt [optimized|passthrough] [--prompt-distillation BOOL ...]
lg provider remove|rm <id>                        # custom: delete; built-in: reset
```

Every subcommand accepts `--json`.

**Custom endpoints.** Any OpenAI Responses, Anthropic Messages or Gemini
compatible server works:

```bash
lg provider add my-vllm --driver openai --endpoint http://127.0.0.1:8000/v1 \
  -m qwen3-coder --clear-auth
lg provider add corp --driver anthropic --endpoint https://llm.corp.example \
  -m claude-sonnet-5-5 --api-key-env CORP_LLM_KEY --proxy http://127.0.0.1:7890
```

Models: HTTP providers list the models their endpoint actually serves (discovered
at startup, after edits, and on `test`), so harness pickers stay accurate.

Hosted web search and URL fetch run on the selected provider, never the gateway. Custom endpoints must opt in to native web tools. Restrictions the upstream cannot enforce are rejected instead of silently dropped.

Useful `add` options: `--fast-model` / `--title-model` (auxiliary requests
such as titles and classifiers), `--bin` (executable of a stdio provider),
`--proxy <url|port|direct|inherit>`, `--opt <optimized|passthrough|inherit>`
(per-provider default), and `--use` (also make it the default). Custom
endpoints are treated conservatively: hosted web search and OpenAI freeform
custom tools are only assumed on the official hosts.

**Credentials.** Keys come from an environment variable read at request time
(`--api-key-env VAR`, or `login --env VAR`) or from the owner-only (`0600`)
vault `~/.liftgate/credentials.json` (`login`, or `add --api-key-stdin`). Keys
never travel on a command line: `login` prompts with hidden input on a
terminal and reads standard input when piped:

```bash
printf %s "$OPENAI_API_KEY" | lg provider login openai
```

**Where the state lives.** Profiles, the default provider and the optimization
policy are in `~/.liftgate/providers.json` (unknown keys are preserved; a file
that does not parse is reported, never overwritten). With a local gateway
running, every change is hot-reloaded. Against a remote gateway (`lg remote
…`) the CLI reads through the gateway's API; `use` and `opt` apply remotely,
while profiles and keys must be edited on the gateway host.

**Plan quota.** For subscription providers (`agy`, `codex-app-server`,
`grok-acp`), the dashboard's **Usage** view shows, on its **Plan quota** tab, the plan
allowance that is left in each window (5-hour, weekly, billing period), when it resets, and any
credits. The gateway reads it through each CLI's own official interface and
login: `agy -p /usage --output-format json` (answered locally, no model turn),
`codex app-server` `account/rateLimits/read`, and `grok agent stdio`
`_x.ai/billing`. On-demand answers are cached for a minute. API-key logins have no plan
quota and are not shown. The data is also available from
`GET /api/telemetry/quota` (see the [API reference](api.md)).

The gateway warms eligible quotas at startup and when a new login profile is
registered, even with all dashboards closed. Each expiry schedules the next
read after 300 seconds plus a newly drawn delay from 0 to 30 seconds. Failed
reads use the same schedule. Tick rounding and queueing can delay execution.
Custom commands, arguments and explicit state directories remain on demand.
API-key profiles and isolated AGY instances cannot supply plan quota.

Open **Scheduler** to inspect slots, upcoming runs, outcomes and the latest
128 events. Change the quota group default or override an individual task.
Overrides follow the task ID across restarts and re-registration. Pausing
stops future runs and lets active work finish. Idle session cleanup and auto-update share this wheel.

The simple dial remains the default. Switch to **3D layers** to orbit and
tilt the physical rings. Select a bucket or task marker, or choose a level
and bucket with the controls. L1 is the finest ring. Bucket indices start at
zero. Gold pointers show cursors and numbered markers indicate shared slots.
Filter by bucket and replay recorded insertions, cascades and expirations
over the current snapshot. Playback never runs jobs. A resize starts a new
window of replayable paths.

Edit **Auto-update** to change its period (300–86400 seconds), maximum random
delay or enabled state. It inherits the fleet interval (normally 30 minutes)
and adds 0–30 seconds by default. Startup and busy retries default to 45 and
60 seconds respectively, each plus jitter capped at that base delay. Resetting
the task restores inheritance. No wheel setting enables a disabled target.
Active requests, sessions, clients and the quiet cooldown prevent upgrades.
Countdowns distinguish startup, regular idle checks and busy retries.
Cascades change buckets without running the task. A busy retry replaces the
planned check. Attempts, deferrals and confirmed target upgrades are counted
separately since startup. A sweep can upgrade zero or several targets.
Events show skip reasons, target outcomes and retry times. Expand the saved
results to inspect each target's last recorded outcome after a gateway restart.

Visible quota panels check the shared cache every 30 seconds and when the tab
becomes visible. These checks never start a CLI. Manual refresh remains
available. Only on-demand profiles refresh after completed turns and window
resets. Set `LIFTGATE_QUOTA_WARMUP=0` before starting the gateway to disable
unattended quota probes. Only scheduling settings persist in `scheduler.json`.
Quota answers and event history stay in memory.

## Optimization modes

Liftgate rewrites harness traffic before forwarding it. The policy has five
switches:

| Switch | Optimized | Effect |
| --- | --- | --- |
| Prompt distillation | on | replaces 15–45 KB built-in harness prompts with compact contracts; project rules, environment and runtime signals stay |
| Tool virtualization | on | folds tool catalogs over the provider's budget into namespace hubs with gateway-local (0-RTT) search |
| Code Mode enhancements | on | heals Code Mode scripts (template literals, V4A patches) and steers batched orchestration |
| Strip billing noise | on | drops billing headers and terminal control noise |
| Media retention | on | forwards only the 10 most recent images (and other media) of a conversation; older ones become a one-line note |
| Spill | per provider | writes oversized tool output to `~/.liftgate/spills/` and keeps head and tail in context; automatic only where the provider has a per-turn limit (`agy`) |

`passthrough` turns everything off and forwards the harness context verbatim
while still recording telemetry, which makes it easy to compare a harness's
raw behaviour with the optimized one. Any other combination shows as `custom`.

Set the global policy with `lg provider opt …`, the dashboard, or `O` in
`lg top`; a provider can carry its own default (`add --opt`); a session can
override both (`--opt`, `/p/<id>@<mode>`, or the `x-liftgate-optimization`
header). Changes never affect sessions already running.

## How providers differ under the hood

| | Stateful sessions (`agy`, `codex-app-server`, `grok-acp`) | HTTP APIs (`openai`, `anthropic`, `gemini`, custom) |
| --- | --- | --- |
| Process | one supervised child per session (process group / Job Object), in an isolated empty directory | none; pure-Rust HTTP/1.1, or `curl` reading its config (and the key) from stdin for HTTPS |
| Reuse | warm session pool; only the new turn is sent | `previous_response_id` history is restored from `~/.liftgate/continuations.json` |
| Tools | `agy`/`grok`: loopback MCP (`mcp_lg_*`); `codex`: dynamic tools | native API tools, unprefixed |
| Gateway-local tools | tool-catalog search and spill reads answered without a model round-trip | same, as automatic 0-RTT continuation steps on one open client stream |
| Caching | session KV | implicit prefix caching; Anthropic `cache_control` breakpoints aligned automatically |
| Reasoning replay | in-session | Gemini thought signatures and Anthropic signed thinking replayed on tool continuations |

Each request records a three-stage summary — raw harness input, gateway
optimization, final upstream wire — shown on full-context captures in the
dashboard, and usage and cost are broken down per provider.

## Troubleshooting

| Symptom | Fix |
| --- | --- |
| `401` / `missing_api_key` | `lg provider login <id>`, or export the variable from `lg provider show <id>` before `lg start` |
| `provider_disabled` | `lg provider enable <id>` |
| `lg cc -p …` became a provider | it does not anymore: `-p` passes through; use `-P` for providers |
| new sessions still use the old provider | expected for running sessions (sticky); start a new session |
| `providers.json is not valid provider state` | fix the JSON, or move the file away to start from defaults |
| a stdio provider fails to start | `lg provider test <id>` checks the executable; set it with `lg provider add <id> --bin <path>` |
