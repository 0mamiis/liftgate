import type { Address, SchedulerReport } from "@/types/scheduler";

// Read-only simulated history. No real account or gateway operations.
export function demoScheduler(start: number): SchedulerReport {
  const now = 3985000 + Math.floor(performance.now() - start);
  const defaults = {
    "auto-update": { enabled: true, period_secs: 1800, jitter_secs: 30 },
    quota: { enabled: true, period_secs: 300, jitter_secs: 30 },
    "session-cleanup": { enabled: true, period_secs: 60, jitter_secs: 5 },
  };
  const report: SchedulerReport = {
    demo: true,
    invalid: false,
    warmup: true,
    now,
    wheel: {
      config: {
        tick_ms: 1000,
        slots: 64,
        concurrency: 3,
        defaults,
        overrides: {},
      },
      levels: 3,
      cursor: Math.floor(now / 1000),
      jobs: {},
      events: [],
    },
  };
  const { jobs, events } = report.wheel;
  for (const [id, jitter] of [
    ["auto-update", 14],
    ["quota/agy", 14],
    ["quota/codex-app-server", 7],
    ["quota/grok", 25],
    ["session-cleanup", 3],
  ] as const) {
    const group =
      id === "auto-update" || id === "session-cleanup" ? id : "quota";
    const policy = defaults[group];
    const interval =
      ((id === "auto-update" ? 60 : policy.period_secs) + jitter) * 1000;
    const round = Math.floor(now / interval);
    const at = round * interval;
    const due = at + interval;
    const running = now - at < 3000;
    const details =
      id === "auto-update"
        ? { reason: "1 active HTTP turn(s) in flight", targets: [] }
        : undefined;
    const result = details
      ? "deferred_busy"
      : id === "quota/grok"
        ? "signed_out"
        : "ok";
    const attempts = round + (running ? 0 : 1);
    if (details)
      report.updates = { attempts, deferred: attempts, updated_targets: 0 };
    jobs[id] = {
      group,
      retry: !!details,
      delay_secs: details ? 60 : policy.period_secs,
      details,
      policy,
      due,
      jitter,
      running: running ? 1 : null,
      queued: false,
      completed: details ? 0 : attempts,
      last: running && !round ? null : result,
    };
    // Reconstruct the small demonstration timeline with stable event IDs.
    // Live mode consumes addresses from the Rust wheel directly.
    const address = (at: number, due: number): Address => {
      let level = 1,
        stride = 1;
      while (
        Math.floor(at / (stride * 64000)) !== Math.floor(due / (stride * 64000))
      ) {
        stride *= 64;
        level++;
      }
      report.wheel.levels = Math.max(report.wheel.levels ?? 0, level);
      return [level, Math.floor(due / (stride * 1000)) % 64];
    };
    jobs[id].bucket = address(now, due);
    for (let cycle = Math.max(0, round - 20); cycle <= round; cycle++) {
      const start = cycle * interval,
        end = start + interval;
      const push = (kind: string, at: number, from?: Address, to?: Address) => {
        if (at > now) return;
        events.push({
          seq: 0,
          id,
          kind,
          details: kind === result ? details : undefined,
          jitter,
          due: end,
          at,
          from,
          to,
        });
      };
      if (cycle) push("queued", start, address(start - 1, start));
      let bin = address(start, end);
      push(details ? "retry" : "scheduled", start, undefined, bin);
      push("running", start);
      push(result, start + 3000);
      while (bin[0] > 1) {
        const stride = 1000 * 64 ** (bin[0] - 1);
        const step = Math.floor(end / stride) * stride;
        if (step === end || step > now) break;
        const to = address(step, end);
        push("cascade", step, bin, to);
        bin = to;
      }
    }
  }
  events.sort((a, b) => a.at - b.at);
  let previous = 0;
  for (const e of events) {
    e.seq = Math.max(previous + 1, e.at * 32);
    previous = e.seq;
  }
  report.wheel.events = events.slice(-128);
  return report;
}
