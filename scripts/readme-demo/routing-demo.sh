#!/bin/sh
# Starts a throwaway gateway for recording the README's Routing clip: its own HOME and state
# directory, API instances pointed at the stand-in upstream, and two route graphs. Your own
# ~/.liftgate, sign-ins and gateway are never touched.
#
#   scripts/readme-demo/routing-demo.sh up               # fresh state, gateway on 127.0.0.1:8799
#   scripts/readme-demo/routing-demo.sh up --no-routes   # the same without the route graphs
#   scripts/readme-demo/routing-demo.sh down             # stop it
#
# LG names the lg binary (default: lg on PATH); LG_DEMO_ROOT the scratch directory.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=${LG_DEMO_ROOT:-${TMPDIR:-/tmp}/liftgate-readme-demo}
lg=${LG:-lg}
listen=127.0.0.1:${LG_DEMO_PORT:-8799}
upstream_port=${LG_DEMO_UPSTREAM_PORT:-9911}
up=http://127.0.0.1:$upstream_port

export HOME="$root/home" LIFTGATE_HOME="$root/state"
unset OPENAI_API_KEY ANTHROPIC_API_KEY GEMINI_API_KEY LIFTGATE_URL 2>/dev/null || true

stop() {
	if [ -d "$LIFTGATE_HOME" ]; then "$lg" stop >/dev/null 2>&1 || true; fi
	if [ -f "$root/upstream.pid" ]; then kill "$(cat "$root/upstream.pid")" 2>/dev/null || true; fi
}

case ${1:-up} in
down)
	stop
	exit 0
	;;
up) ;;
*)
	echo "usage: $0 up [--no-routes] | down" >&2
	exit 2
	;;
esac

stop
rm -rf "$root"
mkdir -p "$HOME" "$LIFTGATE_HOME"
node "$here/standin-upstream.cjs" --port "$upstream_port" >"$root/upstream.log" 2>&1 &
echo $! >"$root/upstream.pid"

add() {
	id=$1
	shift
	printf 'sk-demo-%s' "$id" | "$lg" provider add "$id" "$@" --api-key-stdin >/dev/null
}
add openai --endpoint "$up/openai/v1"
add openai-team --driver openai --name "OpenAI (team)" --endpoint "$up/team/v1" -m gpt-6.2-astra --fast-model gpt-6-luna
add openai-backup --driver openai --name "OpenAI (backup)" --endpoint "$up/backup/v1" -m gpt-6.2-astra --fast-model gpt-6-luna
add anthropic --endpoint "$up/anthropic"
add gemini --endpoint "$up/gemini"
"$lg" provider use openai >/dev/null
# No CLI sign-ins here: keep the CLI instances out of the picture.
for id in agy codex-app-server grok-acp; do "$lg" provider disable "$id" >/dev/null; done

"$lg" start --listen "$listen" >/dev/null
# The Codex graph; the terminal clip makes it itself.
if [ "${2:-}" != --no-routes ]; then
	"$lg" route add coding --member openai=70 --member openai-team=30 --commit >/dev/null
	"$lg" route bind codex coding --commit >/dev/null
fi
"$lg" route add review --member anthropic=60 --member gemini=40 --commit >/dev/null
"$lg" route bind claude-code review --commit >/dev/null

echo "gateway  http://$listen/"
echo "env      HOME=$HOME LIFTGATE_HOME=$LIFTGATE_HOME"
echo "traffic  node $here/traffic.cjs --gateway http://$listen --seconds 300"
echo "failures curl -X POST '$up/_ctl?tag=team&fail=quota'"
