import { test, expect } from "bun:test";
import {
  eventStatus,
  markReplaced,
  nextCheck,
} from "../src/components/wheel/status";
import { demoScheduler } from "../src/dev/scheduler";

test("countdown uses schedule provenance even when base periods are identical", () => {
  const report = demoScheduler(performance.now());
  const j = report.wheel.jobs["auto-update"]!;
  expect(j.completed).toBe(0);
  expect(report.updates?.updated_targets).toBe(0);
  expect(nextCheck(j)).toBe("busyRetry");
  expect(nextCheck({ ...j, retry: false, initial: true })).toBe("firstCheck");
  expect(nextCheck({ ...j, retry: false, running: null })).toBe("regularCheck");
  expect(nextCheck({ ...j, retry: false, queued: true })).toBe(
    "provisionalCheck",
  );
  expect(nextCheck({ ...j, due: null })).toBe("paused");
});
test("busy retries supersede only the outstanding check and cascades never become executions", () => {
  const events = [
    "scheduled",
    "cascade",
    "queued",
    "scheduled",
    "running",
    "deferred_busy",
    "retry",
    "updated",
  ].map((kind, seq) => ({
    id: "auto-update",
    kind,
    seq,
    at: seq,
    jitter: 0,
    due: null,
  }));
  expect(markReplaced(events).map(eventStatus)).toEqual([
    "provisionalCheck",
    "cascade",
    "checkQueued",
    "replacedCheck",
    "idleCheck",
    "deferred_busy",
    "retryReplaces",
    "updated",
  ]);
  expect(eventStatus({ id: "session-cleanup", kind: "running" })).toBe(
    "running",
  );
});
