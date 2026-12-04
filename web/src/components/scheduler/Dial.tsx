import { nextCheck } from "@/components/wheel/status";
import { useI18n } from "@/lib/i18n";
import type { Geometry } from "@/types/scheduler";
import { card, countdown, type JobRow, slotColor, slotOf } from "./shared";

/** The wheel as one dial: occupied slots, the moving cursor and the selected job's countdown. */
export function SchedulerDial({
  config,
  rows,
  focus,
  time,
  tick,
}: {
  config: Geometry;
  rows: readonly JobRow[];
  focus: string;
  /** Gateway time of this frame, in ms. */
  time: number;
  /** Cursor position in (fractional) ticks. */
  tick: number;
}) {
  const { m } = useI18n();
  const t = m.scheduler;
  const { tick_ms, slots, concurrency } = config;
  const slot = (due: number) => slotOf(due, config);
  const selected = rows.find(([id]) => id === focus)?.[1] ?? rows[0]?.[1];
  const occupied = new Map<number, JobRow[]>();
  for (const row of rows) {
    const due = row[1].due;
    if (due === null) continue;
    const n = slot(due);
    const list = occupied.get(n) ?? [];
    list.push(row);
    occupied.set(n, list);
  }
  // Percentage of the selected job's full delay still to run.
  const remaining =
    selected?.due != null
      ? Math.max(
          0,
          Math.min(
            100,
            (selected.due - time) /
              (Math.max(1, (selected.delay_secs ?? selected.policy.period_secs) + selected.jitter) * 10),
          ),
        )
      : null;
  return (
    <section className={card}>
      <div className="flex justify-between text-sm">
        <strong>{t.dial.title}</strong>
        <span>
          {slots} × {tick_ms} ms
        </span>
      </div>
      <svg viewBox="-155 -155 310 310" role="img" aria-label={t.dial.aria} className="mx-auto w-full max-w-[340px]">
        <circle r="116" fill="none" stroke="var(--lg-line)" strokeWidth="16" />
        {Array.from({ length: slots }, (_, n) => {
          const list = occupied.get(n);
          const group = list?.find(([id]) => id === focus)?.[1].group ?? list?.[0]?.[1].group;
          return (
            <g key={n} transform={"rotate(" + (360 * n) / slots + ")"}>
              <line x1="0" x2="0" y1="-124" y2={n % (slots / 8) === 0 ? -104 : -114} stroke="var(--lg-fg-4)" />
              {group && (
                <circle
                  cy="-116"
                  r={selected?.due != null && slot(selected.due) === n ? 7 : 4}
                  fill={slotColor(group)}
                  stroke="var(--lg-surface)"
                  strokeWidth="2"
                >
                  <title>{list?.map(([id]) => id).join(", ")}</title>
                </circle>
              )}
            </g>
          );
        })}
        {selected && remaining !== null && (
          <circle
            r="91"
            pathLength="100"
            transform="rotate(-90)"
            fill="none"
            stroke={slotColor(selected.group)}
            strokeWidth="3"
            strokeLinecap="round"
            strokeDasharray={remaining + " 100"}
          />
        )}
        <g
          key={tick_ms + "-" + slots}
          style={{
            transform: "rotate(" + (tick * 360) / slots + "deg)",
            transformOrigin: "0 0",
            transformBox: "view-box",
          }}
          className="motion-safe:transition-transform motion-safe:duration-250 motion-safe:ease-linear"
        >
          <path d="M -6 -138 L 6 -138 L 0 -127 Z" fill="currentColor" />
        </g>
        <text textAnchor="middle" y="-29" fill="currentColor" fontSize="12">
          {selected?.group === "auto-update"
            ? t.term(nextCheck(selected))
            : selected
              ? t.term(selected.group)
              : t.dial.nextExpiry}
        </text>
        <text textAnchor="middle" y="10" fill="currentColor" fontSize="32" className="font-semibold tabular-nums">
          {selected?.due != null ? countdown(selected.due, time) : "—"}
        </text>
        <text textAnchor="middle" y="39" fill="var(--lg-fg-3)" fontSize="13">
          {t.dial.cursor(Math.floor(tick) % slots)}
        </text>
      </svg>
      <div className="text-center text-xs text-fg-3">
        {t.dial.revolution((slots * tick_ms) / 1000)} · {t.dial.revolutionHint}
      </div>
      <div className="mt-4 flex flex-wrap justify-around gap-2 border-t border-line pt-3 text-sm">
        <span>
          {t.term("running")} {rows.filter(([, j]) => j.running !== null).length}/{concurrency}
        </span>
        <span>
          {t.term("queued")} {rows.filter(([, j]) => j.queued).length}
        </span>
        <span>
          {t.term("paused")} {rows.filter(([, j]) => !j.policy.enabled).length}
        </span>
      </div>
    </section>
  );
}
