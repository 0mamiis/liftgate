import { useSyncExternalStore } from "react";
import { type GatewayClient, errorMessage } from "@/lib/api";
import type { ProbeEvent, ProbeSpec } from "@/types/telemetry";

export type ProbeStatus = "running" | "done" | "failed" | "cancelled";

/** One probe turn. Runs outlive the view that started them while the page stays open. */
export interface ProbeRun {
  id: string;
  spec: ProbeSpec;
  status: ProbeStatus;
  startedAt: number;
  /** When the first answer or reasoning text arrived. */
  firstTokenAt: number | null;
  finishedAt: number | null;
  /** The gateway task of this turn (its response id), once the stream names it. */
  taskId: string | null;
  /** The answer so far; only its last part when `clipped`. */
  text: string;
  clipped: boolean;
  thinkingChars: number;
  error: string | null;
}

/** The simplest exchange there is: a greeting, answered in a few tokens. */
export const SIMPLE_PROMPT = "hi";

/** Finished runs kept besides the running ones. */
const KEEP_FINISHED = 40;
/** Answer characters kept per run; the gateway's task records the turn itself. */
const MAX_TEXT_CHARS = 64 * 1024;
/** Streaming text redraws at most this often. */
const EMIT_MS = 50;

let runs: readonly ProbeRun[] = [];
const listeners = new Set<() => void>();
const controllers = new Map<string, AbortController>();
let emitTimer: ReturnType<typeof setTimeout> | null = null;
let counter = 0;

function flush(): void {
  emitTimer = null;
  for (const listener of listeners) listener();
}

function emit(now: boolean): void {
  if (now) {
    if (emitTimer !== null) clearTimeout(emitTimer);
    flush();
  } else if (emitTimer === null) {
    emitTimer = setTimeout(flush, EMIT_MS);
  }
}

function update(id: string, change: (run: ProbeRun) => ProbeRun, now: boolean): void {
  let changed = false;
  runs = runs.map((run) => {
    if (run.id !== id) return run;
    const next = change(run);
    if (next !== run) changed = true;
    return next;
  });
  if (changed) emit(now);
}

/** `run` after `event`; a run that has ended takes no more events. */
export function applyProbeEvent(run: ProbeRun, event: ProbeEvent, at: number): ProbeRun {
  if (run.status !== "running") return run;
  switch (event.kind) {
    case "task":
      return run.taskId === event.taskId ? run : { ...run, taskId: event.taskId };
    case "text": {
      const joined = run.text + event.delta;
      const clipped = run.clipped || joined.length > MAX_TEXT_CHARS;
      const text = joined.length > MAX_TEXT_CHARS ? joined.slice(joined.length - MAX_TEXT_CHARS) : joined;
      return { ...run, text, clipped, firstTokenAt: run.firstTokenAt ?? at };
    }
    case "thinking":
      return { ...run, thinkingChars: run.thinkingChars + event.chars, firstTokenAt: run.firstTokenAt ?? at };
    case "done":
      return { ...run, status: "done", finishedAt: at };
    case "error":
      return { ...run, status: "failed", error: event.message, finishedAt: at };
  }
}

/** Starts a probe turn; it runs until it ends, fails or `stopProbe` stops it. */
export function startProbe(client: GatewayClient, spec: ProbeSpec): string {
  counter += 1;
  const id = `probe-${Date.now().toString(36)}-${counter}`;
  const controller = new AbortController();
  controllers.set(id, controller);
  const run: ProbeRun = {
    id,
    spec,
    status: "running",
    startedAt: Date.now(),
    firstTokenAt: null,
    finishedAt: null,
    taskId: null,
    text: "",
    clipped: false,
    thinkingChars: 0,
    error: null,
  };
  const keep = new Set(
    runs
      .filter((r) => r.status !== "running")
      .slice(0, KEEP_FINISHED - 1)
      .map((r) => r.id),
  );
  runs = [run, ...runs.filter((r) => r.status === "running" || keep.has(r.id))];
  emit(true);
  client
    .streamProbe(spec, controller.signal, (event) =>
      update(id, (r) => applyProbeEvent(r, event, Date.now()), event.kind !== "text" && event.kind !== "thinking"),
    )
    .then(
      () =>
        update(
          id,
          (r) =>
            r.status === "running"
              ? { ...r, status: "failed", error: "the stream ended before the turn finished", finishedAt: Date.now() }
              : r,
          true,
        ),
      (err: unknown) =>
        update(
          id,
          (r) =>
            r.status !== "running"
              ? r
              : controller.signal.aborted
                ? { ...r, status: "cancelled", finishedAt: Date.now() }
                : { ...r, status: "failed", error: errorMessage(err), finishedAt: Date.now() },
          true,
        ),
    )
    .finally(() => controllers.delete(id));
  return id;
}

/** Stops a running probe; the gateway cancels its turn. */
export function stopProbe(id: string): void {
  controllers.get(id)?.abort();
}

/** Forgets a finished probe. */
export function dismissProbe(id: string): void {
  const before = runs.length;
  runs = runs.filter((r) => r.id !== id || r.status === "running");
  if (runs.length !== before) emit(true);
}

/** Every run, newest first. */
export function probeRuns(): readonly ProbeRun[] {
  return runs;
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function useProbeRuns(): readonly ProbeRun[] {
  return useSyncExternalStore(subscribe, probeRuns, probeRuns);
}

/** The newest run for an instance, and for one of its models when `model` is given. */
export function latestProbe(list: readonly ProbeRun[], providerId: string, model?: string): ProbeRun | undefined {
  return list.find((r) => r.spec.providerId === providerId && (model === undefined || r.spec.model === model));
}
