import { Activity, Boxes, GitBranch, Plus, Radio, Star } from "lucide-react";
import { useI18n } from "@/lib/i18n";
import { driverLabel } from "@/lib/provider";
import type { ProviderTelemetrySummary, TaskSnapshot } from "@/types/telemetry";
import "./provider-flow.css";

type InstanceNode = Pick<ProviderTelemetrySummary, "id" | "driver" | "enabled" | "active">;

export function ProviderFlow({
  providers,
  tasks,
  selected,
  onSelect,
  onAdd,
  busy,
}: {
  providers: readonly InstanceNode[];
  tasks: ReadonlyArray<Pick<TaskSnapshot, "provider_id">>;
  selected: InstanceNode;
  onSelect: (id: string) => void;
  onAdd: () => void;
  busy: boolean;
}) {
  const { m } = useI18n();
  const t = m.providers;
  const drivers = [...new Set(providers.map((p) => p.driver))];
  const instances = providers.filter((p) => p.driver === selected.driver);
  const counts = new Map<string, number>();
  for (const task of tasks) if (task.provider_id) counts.set(task.provider_id, (counts.get(task.provider_id) ?? 0) + 1);
  const running = instances.reduce((sum, p) => sum + (counts.get(p.id) ?? 0), 0);
  return (
    <section className="lg-card flow" aria-label={t.map}>
      <div className="flow-toolbar" role="group" aria-label={t.drivers}>
        {drivers.map((driver) => (
          <button
            type="button"
            key={driver}
            aria-pressed={driver === selected.driver}
            onClick={() => {
              const p =
                providers.find((p) => p.driver === driver && p.active) ?? providers.find((p) => p.driver === driver);
              if (p) onSelect(p.id);
            }}
          >
            {driverLabel(driver)}
          </button>
        ))}
      </div>
      <div className="flow-canvas">
        <div className="flow-source">
          <Radio aria-hidden="true" />
          <strong>Liftgate</strong>
          <small>{t.gateway}</small>
        </div>
        <span className="flow-edge" data-live={running > 0} aria-hidden="true" />
        <div className="flow-source flow-family">
          <Boxes aria-hidden="true" />
          <strong>{driverLabel(selected.driver)}</strong>
          <small>{t.instancesCount(instances.length)}</small>
        </div>
        <div className="flow-branches" role="group" aria-label={t.instancesCount(instances.length)}>
          {instances.map((p) => (
            <div className="flow-branch" key={p.id}>
              <span className="flow-edge" data-live={!!counts.get(p.id)} aria-hidden="true" />
              <button
                type="button"
                className="flow-instance"
                aria-pressed={p.id === selected.id}
                onClick={() => onSelect(p.id)}
              >
                <span className="flow-name">
                  <GitBranch aria-hidden="true" />
                  <strong>{p.id}</strong>
                </span>
                <span className="flow-tags">
                  {p.active && (
                    <span>
                      <Star aria-hidden="true" />
                      {t.isDefault}
                    </span>
                  )}
                  <span>
                    {!p.enabled ? (
                      t.status.disabled
                    ) : counts.get(p.id) ? (
                      <>
                        <Activity aria-hidden="true" />
                        {t.liveCount(counts.get(p.id) ?? 0)}
                      </>
                    ) : (
                      t.idle
                    )}
                  </span>
                </span>
              </button>
            </div>
          ))}
          <div className="flow-branch">
            <span className="flow-edge" aria-hidden="true" />
            <button type="button" className="flow-instance flow-add" disabled={busy} onClick={onAdd}>
              <Plus aria-hidden="true" />
              {t.addInstance}
            </button>
          </div>
        </div>
      </div>
    </section>
  );
}
