import type { SchedulerReport } from "@/types/scheduler";

// Read-only simulated history. No real account or gateway operations.
export function demoScheduler(start: number): SchedulerReport {
  const now = 280000 + Math.floor(performance.now() - start);
  const defaults = {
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
    ["quota/agy", 14],
    ["quota/codex-app-server", 7],
    ["quota/grok", 25],
    ["session-cleanup", 3],
  ] as const) {
    const group = id === "session-cleanup" ? id : "quota";
    const policy = defaults[group];
    const interval = (policy.period_secs + jitter) * 1000;
    const round = Math.floor(now / interval);
    const at = round * interval;
    const due = at + interval;
    const running = now - at < 3000;
    const result = id === "quota/grok" ? "signed_out" : "ok";
    jobs[id] = {
      group,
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
        kind,
        jitter,
        due,
        at: kind === result ? at + 3000 : at,
      });
    }
  }
  events.sort((a, b) => a.at - b.at);
  return report;
}
