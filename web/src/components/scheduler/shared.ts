import type { Edit, Geometry, Policy } from "@/types/scheduler";
import type { Wheel } from "@/components/wheel/model";

export type Job = Wheel["jobs"][string];
export type JobRow = [id: string, job: Job];
/** An edit the settings dialog is filling in. Resets are sent without one. */
export type Draft = Exclude<Edit, { type: "reset" }>;

export const card = "rounded-2xl border border-line bg-surface p-4 min-w-0";
export const button =
  "inline-flex items-center justify-center gap-2 rounded-lg border border-line-strong px-3 py-1.5 text-sm hover:bg-line disabled:opacity-50";
export const input = "mt-1 block w-full rounded-lg border border-line-strong bg-surface px-3 py-2 text-fg";

/** Swatch of a job group on the dial and in the job list. */
export const slotColor = (group: string) =>
  group === "quota" ? "#0891b2" : group === "auto-update" ? "#d97706" : "#a78bfa";

const FAILURES: ReadonlySet<string> = new Set([
  "ledger_failed",
  "handoff_failed",
  "missing",
  "timeout",
  "signed_out",
  "unsupported",
  "failed",
]);
/** Outcome codes shown in the error color. */
export const isFailure = (status: string | null) => status !== null && FAILURES.has(status);

export const timing = (p: Policy) => p.period_secs + "s + 0–" + p.jitter_secs + "s";

/** Slot of the single-level dial that a deadline falls into. */
export const slotOf = (due: number, { tick_ms, slots }: Geometry) => Math.round(due / tick_ms) % slots;

/** Whole seconds from `now` until `due`, never negative. */
export const countdown = (due: number, now: number) => Math.max(0, Math.ceil((due - now) / 1000)) + "s";
