import type { Event, Wheel } from "./model";

export function nextCheck(job: Wheel["jobs"][string]) {
  if (job.due === null) return "paused";
  if (job.retry) return "busyRetry";
  if (job.initial) return "firstCheck";
  if (job.running !== null || job.queued) return "provisionalCheck";
  return "regularCheck";
}

// An event describes an earlier deadline. Never classify it from the current job.
export function eventStatus(
  e: Pick<Event, "id" | "kind" | "initial" | "replaced">,
) {
  if (e.id !== "auto-update") return e.kind;
  switch (e.kind) {
    case "scheduled":
      if (e.replaced) return "replacedCheck";
      return e.initial ? "firstCheck" : "provisionalCheck";
    case "retry":
      return "retryReplaces";
    case "running":
      return "idleCheck";
    case "queued":
      return "checkQueued";
    default:
      return e.kind;
  }
}

// A regular timer is renewed before the idle gate is evaluated. Only mark
// an unconsumed renewal followed by its replacement, never a past check.
export function markReplaced(events: Event[]) {
  let pending: Event | undefined;
  const replaced = new Set<number>();
  for (const e of events) {
    if (e.id !== "auto-update") continue;
    if (e.kind === "scheduled") pending = e.initial ? undefined : e;
    if (e.kind === "retry" && pending) replaced.add(pending.seq);
    if (["retry", "queued", "skipped", "removed", "paused"].includes(e.kind))
      pending = undefined;
  }
  return events.map((e) =>
    replaced.has(e.seq) ? { ...e, replaced: true } : e,
  );
}
