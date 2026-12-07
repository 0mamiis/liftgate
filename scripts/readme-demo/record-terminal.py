#!/usr/bin/env python3
"""Records the README's terminal clips as asciicast v2 files.

Each scene types its commands into an interactive bash in a pseudo-terminal, one key at a
time, so the clip shows exactly what `lg` prints there. Render a cast to a GIF with
render-cast.cjs. Run against the throwaway gateway of routing-demo.sh, never your own:

    scripts/readme-demo/routing-demo.sh up --no-routes
    python3 scripts/readme-demo/record-terminal.py route --out /tmp/lg-route.cast
    node scripts/readme-demo/render-cast.cjs /tmp/lg-route.cast assets/readme/demo/lg-route.gif

LG names the lg binary (default: lg on PATH); LG_DEMO_ROOT the routing-demo.sh directory.
Python 3.9+ on Linux or macOS (stdlib only).
"""

import argparse
import codecs
import fcntl
import json
import os
import pty
import random
import re
import select
import shutil
import signal
import struct
import sys
import termios
import threading
import time
import urllib.request

COLS = 120
ROWS = 36
PROMPT = r"\[\e[1;38;5;111m\]>\[\e[0m\] "
# The prompt, as it reads with colors stripped, at the end of the output.
PROMPT_RX = r"(?:^|\n)> $"


class Terminal:
    """An interactive bash in a pseudo-terminal whose output is kept as asciicast events."""

    def __init__(self, env, cols=COLS, rows=ROWS):
        self.cols, self.rows = cols, rows
        pid, fd = pty.fork()
        if pid == 0:
            os.execvpe("bash", ["bash", "--noprofile", "--norc", "-i"], env)
        self.pid, self.fd = pid, fd
        fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
        self.decoder = codecs.getincrementaldecoder("utf-8")(errors="replace")
        self.events = []
        self.output = ""
        self.start = time.monotonic()
        self.end = None

    def pump(self, seconds):
        """Keeps reading the terminal for `seconds`."""
        end = time.monotonic() + seconds
        while True:
            left = end - time.monotonic()
            if left <= 0:
                return
            ready, _, _ = select.select([self.fd], [], [], left)
            if not ready:
                continue
            try:
                data = os.read(self.fd, 65536)
            except OSError:
                return
            text = self.decoder.decode(data)
            if text:
                self.events.append([round(time.monotonic() - self.start, 4), "o", text])
                self.output += text
                # Keep only the tail that wait_for searches.
                self.output = self.output[-200_000:]

    def wait_for(self, pattern, timeout=20.0):
        """Reads until the output since the last mark matches `pattern`."""
        rx = re.compile(pattern)
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            if rx.search(strip_ansi(self.output)):
                return
            self.pump(0.1)
        tail = strip_ansi(self.output)[-800:]
        raise TimeoutError(f"no {pattern!r} on the terminal within {timeout}s; it shows:\n{tail}")

    def mark(self):
        self.output = ""

    def send(self, keys):
        os.write(self.fd, keys.encode())

    def type(self, text, cps=30):
        for ch in text:
            self.send(ch)
            self.pump(random.uniform(0.6, 1.4) / cps)

    def run(self, command, wait=2.5, ready=None, timeout=20.0):
        """Types a command, presses Enter and waits for it to finish (or for `ready`)."""
        self.type(command)
        self.pump(0.35)
        self.mark()
        self.send("\r")
        self.wait_for(ready or PROMPT_RX, timeout)
        self.pump(wait)

    def clear(self):
        self.send("\x0c")
        self.pump(0.3)

    def restart_clock(self):
        """Drops everything printed so far: the clip starts here."""
        self.pump(0.3)
        self.events = []
        self.start = time.monotonic()
        # A clean screen with the prompt as the first frame.
        self.events.append([0.0, "o", "\x1b[H\x1b[2J\x1b[1;38;5;111m>\x1b[0m "])

    def close(self):
        try:
            os.kill(self.pid, signal.SIGHUP)
        except ProcessLookupError:
            pass
        os.waitpid(self.pid, 0)

    def save(self, path, title):
        header = {
            "version": 2,
            "width": self.cols,
            "height": self.rows,
            "timestamp": int(time.time()),
            "title": title,
            "env": {"TERM": "xterm-256color", "SHELL": "/bin/bash"},
        }
        with open(path, "w", encoding="utf-8") as f:
            f.write(json.dumps(header) + "\n")
            for event in self.events:
                f.write(json.dumps(event, ensure_ascii=False) + "\n")
            # An empty event where the clip ends, so the last screen is held until then.
            end = self.end if self.end is not None else time.monotonic() - self.start
            f.write(json.dumps([round(end, 4), "o", ""]) + "\n")


ANSI = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07]*(\x07|\x1b\\)|\x1b[()][A-Z0-9]|\x1b[=>]")


def strip_ansi(text):
    return ANSI.sub("", text).replace("\r", "")


def upstream_ctl(port, tag, mode):
    url = f"http://127.0.0.1:{port}/_ctl?tag={tag}&fail={mode}"
    try:
        urllib.request.urlopen(urllib.request.Request(url, method="POST"), timeout=5).read()
    except OSError:
        pass


def codex_turn(gateway):
    """One request from a fresh Codex session, as the scripted clients send them."""
    launch = "%06x" % random.getrandbits(24)
    def tool(name, props):
        return {"type": "function", "name": name, "description": name, "parameters": {"type": "object", "properties": props}}

    body = {
        "model": "gpt-6.2-astra",
        "stream": True,
        "instructions": "You are a coding agent working in this repository.",
        "tools": [tool("exec_command", {"cmd": {"type": "string"}}), tool("update_plan", {"plan": {"type": "array"}})],
        "input": [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Run the suite"}]}],
    }
    req = urllib.request.Request(
        f"{gateway}/l/codex/{launch}/v1/responses",
        data=json.dumps(body).encode(),
        headers={"content-type": "application/json", "originator": "codex_cli_rs"},
        method="POST",
    )
    try:
        urllib.request.urlopen(req, timeout=30).read()
    except OSError:
        pass


def moved_traces(gateway):
    try:
        with urllib.request.urlopen(f"{gateway}/api/traces?limit=200", timeout=5) as r:
            traces = json.load(r)
    except (OSError, ValueError):
        return []
    return [
        t
        for t in traces
        if any(s.get("step") == "attempt" and s.get("outcome") != "ok" for s in t.get("steps", []))
    ]


def scene_route(term, ctx):
    """Instances, a route graph made and bound from the CLI, and a request it moved."""
    term.run("lg provider", wait=3.2)
    term.clear()
    term.run(
        "lg route add coding --member openai=70 --member openai-team=30 --fallback openai-backup --commit",
        wait=2.2,
    )
    term.run("lg route bind codex coding --commit", wait=2.2)

    # openai-team runs out of quota; fresh Codex sessions land on it until one is moved.
    def provoke():
        upstream_ctl(ctx.upstream_port, "team", "quota")
        for _ in range(30):
            if moved_traces(ctx.gateway):
                return
            codex_turn(ctx.gateway)

    worker = threading.Thread(target=provoke, daemon=True)
    worker.start()
    term.clear()
    term.run("lg route show coding", wait=3.8)
    while worker.is_alive():
        term.pump(0.2)
    term.clear()
    term.run("lg trace --route coding --limit 8", wait=3.0)
    moved = moved_traces(ctx.gateway)
    if moved:
        term.run(f"lg trace {moved[0]['id']}", wait=3.2)
    upstream_ctl(ctx.upstream_port, "team", "none")


def scene_menu(term, ctx):
    """The interactive `lg` menu, the model picker and the sessions the gateway keeps."""
    term.mark()
    term.type("lg")
    term.pump(0.35)
    term.send("\r")
    term.wait_for(r"Quick Actions|Esc", 20)
    term.pump(2.2)
    for key in ["\x1b[B"] * 4 + ["\x1b[A"] * 2:
        term.send(key)
        term.pump(0.55)
    term.pump(1.0)
    term.mark()
    term.send("q")
    term.wait_for(PROMPT_RX, 10)
    term.clear()
    term.mark()
    term.type("lg m -i")
    term.pump(0.35)
    term.send("\r")
    term.wait_for(r"Filter", 20)
    term.pump(1.4)
    term.type("luna", cps=8)
    term.pump(1.2)
    for _ in range(4):
        term.send("\x7f")
        term.pump(0.2)
    term.type("gem", cps=8)
    term.pump(1.4)
    term.send("\x1b[B")
    term.pump(0.6)
    term.mark()
    term.send("\x1b")
    term.wait_for(PROMPT_RX, 10)
    term.clear()
    term.run("lg session list --active --limit 8", wait=3.0)


SCENES = {"route": scene_route, "menu": scene_menu}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("scene", choices=sorted(SCENES))
    parser.add_argument("--out", required=True, help="the .cast file to write")
    parser.add_argument("--cols", type=int, default=COLS)
    parser.add_argument("--rows", type=int, default=ROWS)
    parser.add_argument("--workdir", help="the directory the shell starts in (the menu shows it)")
    args = parser.parse_args()

    lg = shutil.which(os.environ.get("LG", "lg"))
    if not lg:
        sys.exit("lg not found: set LG to the lg binary")
    root = os.environ.get("LG_DEMO_ROOT") or os.path.join(os.environ.get("TMPDIR", "/tmp"), "liftgate-readme-demo")
    port = os.environ.get("LG_DEMO_PORT", "8799")

    env = {
        "PATH": os.path.dirname(os.path.abspath(lg)) + os.pathsep + os.environ.get("PATH", ""),
        "HOME": os.path.join(root, "home"),
        "LIFTGATE_HOME": os.path.join(root, "state"),
        "TERM": "xterm-256color",
        "COLORTERM": "truecolor",
        "LANG": os.environ.get("LANG", "C.UTF-8"),
        "PS1": PROMPT,
        "HISTFILE": "/dev/null",
    }
    workdir = args.workdir or os.path.join(root, "home", "demo-app")
    os.makedirs(workdir, exist_ok=True)

    ctx = argparse.Namespace(
        gateway=f"http://127.0.0.1:{port}",
        upstream_port=os.environ.get("LG_DEMO_UPSTREAM_PORT", "9911"),
    )
    term = Terminal(env, args.cols, args.rows)
    try:
        term.pump(0.5)
        term.send(f"cd {workdir} && export PS1='{PROMPT}' && clear\r")
        term.pump(0.8)
        term.restart_clock()
        SCENES[args.scene](term, ctx)
        term.pump(0.6)
        term.end = time.monotonic() - term.start
    finally:
        term.close()
    term.save(args.out, f"lg {args.scene}")
    print(f"wrote {args.out} ({len(term.events)} events, {term.events[-1][0]:.1f}s)")


if __name__ == "__main__":
    main()
