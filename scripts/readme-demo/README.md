# README demo recordings

These scripts record the GIFs in [`assets/readme/demo`](../../assets/readme/demo)
that the READMEs show. Every clip is 1280×800, dark theme.

| Clip | What it shows | Source |
| --- | --- | --- |
| `web-overview`, `web-providers`, `web-scheduler`, `web-tools`, `web-context`, `web-cache-usage` (each also `.zh-CN`) | dashboard views | the dashboard's built-in demo data (`?demo`) |
| `web-routing` (also `.zh-CN`) | the Routing view: a fallback stage added, simulated, committed, and a moved request traced | a throwaway gateway with stand-in upstreams and scripted clients |
| `lg-route` | `lg provider`, `lg route add/bind/show`, `lg trace` | the same throwaway gateway |
| `lg-menu` | the `lg` command center, `lg m -i`, `lg session list` | the same throwaway gateway |
| `lg-cx`, `lg-cc`, `lg-oc`, `lg-omp`, `lg-top` | real harness sessions on a Grok plan | recorded by hand, not by these scripts |

## What you need

- Node 20+ with Playwright and its Chromium (`npm i -g playwright && npx playwright install chromium`)
- `ffmpeg` on `PATH`
- Bun, to serve the dashboard's demo data (`web/`)
- For the terminal clips: Python 3.9+ on Linux or macOS, and xterm.js in a
  directory of its own: `npm i --prefix "${TMPDIR:-/tmp}/lg-xterm" @xterm/xterm@5`
- An `lg` build (`cargo build --release --locked`; pass it as `LG=target/release/lg`)

## Dashboard clips from demo data

```bash
(cd web && bun install --frozen-lockfile && bun run dev) &
node scripts/readme-demo/record-dashboard.cjs --base 'http://127.0.0.1:5173/?demo'
node scripts/readme-demo/record-dashboard.cjs --base 'http://127.0.0.1:5173/?demo' --locale zh
```

`--clips overview,tools` records only those; `--out <dir>` writes elsewhere.
The demo banner is hidden; the top bar still says **Demo data**.

## Routing and terminal clips from a throwaway gateway

`routing-demo.sh` starts a gateway with its own `HOME` and state directory on
`127.0.0.1:8799`. Its API instances (`openai`, `openai-team`, `openai-backup`,
`anthropic`, `gemini`) point at `standin-upstream.cjs`, which answers with canned
streams and fails on request, and `traffic.cjs` plays Codex, Claude Code and
OpenCode clients against it. Your own `~/.liftgate`, sign-ins and gateway are
never touched, and no real provider is called.

```bash
export LG=$PWD/target/release/lg
scripts/readme-demo/routing-demo.sh up
node scripts/readme-demo/traffic.cjs --gateway http://127.0.0.1:8799 --seconds 600 &
sleep 25
node scripts/readme-demo/record-dashboard.cjs --base http://127.0.0.1:8799/
scripts/readme-demo/routing-demo.sh up   # fresh state before the other locale
node scripts/readme-demo/record-dashboard.cjs --base http://127.0.0.1:8799/ --locale zh
```

The terminal clips start from a gateway without the Codex graph, since
`lg-route` makes it:

```bash
scripts/readme-demo/routing-demo.sh up --no-routes
sleep 15   # with traffic.cjs still running
mkdir -p /tmp/demo-app   # the menu shows this directory
python3 scripts/readme-demo/record-terminal.py route --workdir /tmp/demo-app --out /tmp/lg-route.cast
python3 scripts/readme-demo/record-terminal.py menu --workdir /tmp/demo-app --out /tmp/lg-menu.cast
node scripts/readme-demo/render-cast.cjs /tmp/lg-route.cast assets/readme/demo/lg-route.gif \
  --xterm "${TMPDIR:-/tmp}/lg-xterm" --title "lg  ·  providers · route graphs · traces"
node scripts/readme-demo/render-cast.cjs /tmp/lg-menu.cast assets/readme/demo/lg-menu.gif \
  --xterm "${TMPDIR:-/tmp}/lg-xterm" --title "lg  ·  command center · model picker · sessions"
scripts/readme-demo/routing-demo.sh down
```

`record-terminal.py` types each command into an interactive bash, one key at a
time, and saves an [asciicast v2](https://docs.asciinema.org/manual/asciicast/v2/)
file; `render-cast.cjs` plays it in xterm.js and encodes the GIF.

## Files

- `lib.cjs`: the shared recorder (DevTools screencast, drawn pointer, eased
  moves, GIF encoding with `ffmpeg`).
- `record-dashboard.cjs`: one scene per dashboard clip.
- `routing-demo.sh`, `standin-upstream.cjs`, `traffic.cjs`: the throwaway gateway,
  its upstream and its clients.
- `record-terminal.py`, `render-cast.cjs`: the terminal clips.

If a scene fails, the recorder saves `<clip>.error.png` next to the output with
the page as it was.
