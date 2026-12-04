import type { SchedulerReport } from "@/types/scheduler";

// Read-only simulated history. No real account or gateway operations.
export function demoScheduler(start: number): SchedulerReport {
  const now = 280000 + Math.floor(performance.now() - start);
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
      completed: round + (running ? 0 : 1),
      last: running && !round ? null : result,
    };
    for (const kind of ["scheduled", "running", ...(running ? [] : [result])]) {
      events.push({
        seq: events.length,
        id,
        kind: details && kind === "scheduled" ? "retry" : kind,
        details: kind === result ? details : undefined,
        jitter,
        due,
        at: kind === result ? at + 3000 : at,
      });
    }
  }
  events.sort((a, b) => a.at - b.at);
  return report;
}
