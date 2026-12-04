import { Activity } from "lucide-react";
import { pathLabel, type Event } from "@/components/wheel/model";
import { eventStatus } from "@/components/wheel/status";
import { useI18n } from "@/lib/i18n";
import { DetailsLine } from "./Details";
import { button, card, isFailure } from "./shared";

/** The gateway's recent scheduler events, newest first, filtered to the focused job. */
export function EventList({
  events,
  focus,
  setFocus,
  timeOf,
}: {
  events: readonly Event[];
  focus: string;
  setFocus: (id: string) => void;
  timeOf: (ms: number) => string;
}) {
  const { m } = useI18n();
  const t = m.scheduler;
  return (
    <section className={card}>
      <div className="mb-3 flex flex-wrap items-center gap-2">
        <Activity size={17} />
        <h2 className="font-semibold">{t.events.title}</h2>
        <span className="text-xs text-fg-3">{events.length}/128</span>
        {focus && (
          <button className={button} onClick={() => setFocus("")}>
            {focus} ×
          </button>
        )}
      </div>
      <ol className="max-h-80 overflow-auto">
        {events
          .filter((e) => !focus || e.id === focus)
          .reverse()
          .map((e) => (
            <li
              key={e.seq}
              className="flex flex-wrap gap-x-4 gap-y-1 border-t border-line py-2 text-sm tabular-nums"
            >
              <time className="text-fg-3">{timeOf(e.at)}</time>
              <strong className="break-all">{e.id || t.events.wheel}</strong>
              <span className={isFailure(e.kind) ? "text-err-fg" : ""}>{t.term(eventStatus(e))}</span>
              {(e.from || e.to) && <span className="font-mono text-xs text-fg-3">{pathLabel(e)}</span>}
              <DetailsLine details={e.details} />
              {(e.kind === "scheduled" || e.kind === "retry") && e.due !== null && (
                <span className={e.replaced ? "text-fg-4 line-through" : "text-fg-3"}>
                  → {timeOf(e.due)} (+{e.jitter}s)
                </span>
              )}
            </li>
          ))}
      </ol>
    </section>
  );
}
