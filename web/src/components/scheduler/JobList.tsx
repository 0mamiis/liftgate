import { Settings2 } from "lucide-react";
import { location } from "@/components/wheel/model";
import { nextCheck } from "@/components/wheel/status";
import { useGateway } from "@/hooks/gateway";
import { useI18n } from "@/lib/i18n";
import type { SchedulerReport } from "@/types/scheduler";
import { DetailsLine } from "./Details";
import {
  button,
  card,
  countdown,
  type Draft,
  isFailure,
  type Job,
  type JobRow,
  slotColor,
  slotOf,
  timing,
} from "./shared";

/** Saved per-target outcomes that use other names than the scheduler's own codes. */
const TARGET_STATUS: ReadonlyMap<string, string> = new Map([
  ["skipped", "update_skipped"],
  ["not_installed", "missing"],
  ["update_available", "available"],
]);

/** Every scheduled job with its next deadline, interval and last outcome, plus group defaults. */
export function JobList({
  report,
  rows,
  focus,
  setFocus,
  three,
  time,
  timeOf,
  onEdit,
}: {
  report: SchedulerReport;
  rows: readonly JobRow[];
  focus: string;
  setFocus: (id: string) => void;
  /** The layered view is open, so deadlines show their physical bucket. */
  three: boolean;
  time: number;
  timeOf: (ms: number) => string;
  onEdit: (draft: Draft) => void;
}) {
  const { snapshot } = useGateway();
  const { m, locale } = useI18n();
  const t = m.scheduler;
  const { invalid, demo, updates: stats } = report;
  const { config, jobs } = report.wheel;
  const update = snapshot?.auto_update;
  const readOnly = invalid || demo;
  /** What a job is doing now. Auto-update describes itself as idle checks. */
  const state = (id: string, j: Job): string => {
    if (id !== "auto-update")
      return t.term(
        j.running !== null ? "running" : j.queued ? "queued" : j.due === null ? "paused" : j.retry ? "retry" : "scheduled",
      );
    if (j.running !== null)
      return update?.active_target ? t.term("targetCheck") + " · " + update.active_target : t.term("checking");
    if (j.queued) return t.term("checkQueued");
    return j.due === null ? t.term("paused") : t.jobs.waitingCheck;
  };
  return (
    <section className={card}>
      <h2 className="font-semibold">{t.jobs.title(rows.length)}</h2>
      <div className="my-3 flex flex-wrap gap-2">
        {Object.entries(config.defaults)
          .filter(([id]) => id !== "auto-update")
          .map(([id, policy]) => (
            <button
              key={id}
              disabled={readOnly}
              className={button}
              onClick={() => onEdit({ type: "group", id, policy })}
            >
              {t.term(id)} · {t.jobs.groupDefault} {policy.enabled ? timing(policy) : t.term("paused")}
            </button>
          ))}
      </div>
      <div className="max-h-[360px] overflow-auto">
        {rows.map(([id, j]) => (
          <div key={id} className="flex items-center gap-2 border-t border-line py-3">
            <button
              aria-pressed={focus === id}
              onClick={() => setFocus(focus === id ? "" : id)}
              className={"min-w-0 flex-1 rounded-lg p-1 text-left " + (focus === id ? "bg-line" : "")}
            >
              <div className="flex flex-wrap items-center gap-2">
                <span className="size-2 rounded-full" style={{ background: slotColor(j.group) }} />
                <strong className="break-all">{id === "auto-update" ? t.term(id) : id}</strong>
                <span className="text-xs text-fg-3">{state(id, j)}</span>
              </div>
              <div className="mt-1 text-sm tabular-nums">
                {j.due !== null && (
                  <>
                    {id === "auto-update" && (
                      <b className={j.retry ? "text-amber-700 dark:text-amber-300" : ""}>
                        {t.jobs.next} · {t.term(nextCheck(j))} ·{" "}
                      </b>
                    )}
                    {three && j.bucket ? location(j.bucket) : "#" + slotOf(j.due, config)} · {timeOf(j.due)} ·{" "}
                    {countdown(j.due, time)} ({j.delay_secs ?? j.policy.period_secs}s + {j.jitter}s)
                  </>
                )}
              </div>
              <div className="mt-1 text-xs text-fg-3">
                {id === "auto-update" && t.jobs.regularInterval + " · "}
                {config.overrides[id]
                  ? timing(j.policy)
                  : id === "auto-update"
                    ? t.jobs.inheritedInterval + " · " + timing(j.policy)
                    : t.jobs.inherited}{" "}
                {id !== "auto-update" && (
                  <>
                    {" "}
                    · {t.jobs.completed} {j.completed}
                  </>
                )}{" "}
                {j.last && <span className={isFailure(j.last) ? "text-err-fg" : ""}>· {t.term(j.last)}</span>}
              </div>
              {id === "auto-update" && stats && (
                <div className="my-1 flex flex-wrap gap-x-3 text-xs tabular-nums">
                  <span>
                    {t.jobs.sinceStartup} · {t.jobs.attempts} {stats.attempts}
                  </span>
                  <span>
                    {t.jobs.deferred} {stats.deferred}
                  </span>
                  <strong>
                    {t.jobs.targetsUpgraded} {stats.updated_targets}
                  </strong>
                </div>
              )}
              <DetailsLine details={j.details} />
            </button>
            <button
              className={button}
              disabled={readOnly}
              aria-label={t.jobs.edit(id)}
              onClick={() => onEdit({ type: "task", id, policy: j.policy })}
            >
              <Settings2 size={16} />
            </button>
          </div>
        ))}
      </div>
      <p className="mt-2 text-xs text-fg-3">{t.jobs.filterHint}</p>
      {jobs["auto-update"] && (
        <p className="mt-2 text-xs text-fg-3">
          {t.jobs.autoUpdateHint}
          {update?.active_target && " · " + t.term("targetCheck") + " " + update.active_target}
        </p>
      )}
      {!invalid && !jobs["auto-update"] && <p className="mt-2 text-xs text-fg-3">{t.jobs.notRegistered}</p>}
      {update && jobs["auto-update"] && (
        <details className="mt-2 text-xs text-fg-3">
          <summary className="cursor-pointer">{t.jobs.latestByTarget}</summary>
          {update.targets.map((row) => (
            <p className="mt-1" key={row.target}>
              {row.target} · {row.enabled ? t.jobs.targetEnabled : t.jobs.targetDisabled} ·{" "}
              {row.last_check_unix_ms
                ? new Date(row.last_check_unix_ms).toLocaleString(locale) +
                  " · " +
                  t.term(TARGET_STATUS.get(row.last_status) ?? row.last_status)
                : t.jobs.neverChecked}
            </p>
          ))}
        </details>
      )}
    </section>
  );
}
