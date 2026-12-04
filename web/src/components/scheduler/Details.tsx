import { useI18n } from "@/lib/i18n";
import type { Details } from "@/types/scheduler";

/** The idle-gate reason and per-target outcomes of a job or event, on a line of their own. */
export function DetailsLine({ details }: { details?: Details | null }) {
  const { m } = useI18n();
  const t = m.scheduler;
  if (!details || (!details.reason && details.targets.length === 0)) return null;
  return (
    <span className="block basis-full break-words text-xs text-fg-3">
      {[
        ...(details.reason ? [t.reason(details.reason)] : []),
        ...details.targets.map(([name, code]) => name + " · " + t.term(code)),
      ].join(" / ")}
    </span>
  );
}
