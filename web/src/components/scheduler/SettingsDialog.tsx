import type * as React from "react";
import { RotateCcw, Timer } from "lucide-react";
import { useI18n } from "@/lib/i18n";
import type { Edit, Geometry, Policy } from "@/types/scheduler";
import { button, type Draft, input } from "./shared";

type PolicyDraft = Extract<Draft, { policy: Policy }>;

/**
 * Modal editor for the wheel geometry, a group default or one task's policy. The caller opens and
 * closes `dialogRef`; closing it in any way drops the draft.
 */
export function SettingsDialog({
  dialogRef,
  draft,
  setDraft,
  saving,
  error,
  overrides,
  onSave,
}: {
  dialogRef: React.RefObject<HTMLDialogElement | null>;
  draft: Draft | null;
  setDraft: (draft: Draft | null) => void;
  saving: boolean;
  error: string;
  overrides: Readonly<Record<string, Policy>>;
  onSave: (edit: Edit) => void;
}) {
  const { m } = useI18n();
  const t = m.scheduler;
  return (
    <dialog
      ref={dialogRef}
      onClose={() => setDraft(null)}
      onCancel={(e) => {
        if (saving) e.preventDefault();
      }}
      aria-label={t.settings.aria}
      className="m-auto w-[min(92vw,420px)] rounded-2xl border border-line bg-surface p-5 text-fg backdrop:bg-black/40"
    >
      {draft && (
        <form
          className="space-y-4"
          onSubmit={(e) => {
            e.preventDefault();
            onSave(draft);
          }}
        >
          <h2 className="flex gap-2 break-all font-semibold">
            <Timer size={20} />
            {draft.type === "wheel" ? t.wheelSettings : draft.type === "group" ? t.term(draft.id) : draft.id}
          </h2>
          {draft.type === "wheel" ? (
            <WheelFields draft={draft} setDraft={setDraft} />
          ) : (
            <>
              <PolicyFields draft={draft} setDraft={setDraft} />
              {draft.type === "task" && overrides[draft.id] && (
                <button
                  type="button"
                  className={button}
                  disabled={saving}
                  onClick={() => onSave({ type: "reset", id: draft.id })}
                >
                  <RotateCcw size={14} />
                  {t.settings.useDefault}
                </button>
              )}
            </>
          )}
          {error && <div role="alert">{error}</div>}
          <footer className="flex justify-end gap-2">
            <button type="button" className={button} disabled={saving} onClick={() => dialogRef.current?.close()}>
              {m.common.cancel}
            </button>
            <button disabled={saving} className={button}>
              {m.common.save}
            </button>
          </footer>
        </form>
      )}
    </dialog>
  );
}

function WheelFields({
  draft,
  setDraft,
}: {
  draft: Geometry & { type: "wheel" };
  setDraft: (draft: Draft) => void;
}) {
  const { m } = useI18n();
  const t = m.scheduler.settings;
  const set = (patch: Partial<Geometry>) => setDraft({ ...draft, ...patch });
  return (
    <>
      <label className="block">
        {t.tick}
        <input
          className={input}
          type="number"
          required
          min={250}
          max={5000}
          defaultValue={draft.tick_ms}
          onChange={(e) => set({ tick_ms: e.target.valueAsNumber })}
        />
      </label>
      <label className="block">
        {t.slots}
        <select className={input} value={draft.slots} onChange={(e) => set({ slots: Number(e.target.value) })}>
          {[32, 64, 128, 256].map((n) => (
            <option key={n}>{n}</option>
          ))}
        </select>
      </label>
      <label className="block">
        {t.concurrency}
        <input
          className={input}
          type="number"
          required
          min={1}
          max={8}
          defaultValue={draft.concurrency}
          onChange={(e) => set({ concurrency: e.target.valueAsNumber })}
        />
      </label>
    </>
  );
}

function PolicyFields({ draft, setDraft }: { draft: PolicyDraft; setDraft: (draft: Draft) => void }) {
  const { m } = useI18n();
  const t = m.scheduler.settings;
  const { policy } = draft;
  const set = (patch: Partial<Policy>) => setDraft({ ...draft, policy: { ...policy, ...patch } });
  return (
    <>
      <p className="text-sm text-fg-3">
        {draft.type === "group" ? t.groupHint : draft.id === "auto-update" ? t.autoUpdateHint : t.taskHint}{" "}
        {t.activeFinishes}
      </p>
      <label className="flex gap-2">
        <input type="checkbox" checked={policy.enabled} onChange={(e) => set({ enabled: e.target.checked })} />
        {t.enabled}
      </label>
      <label className="block">
        {t.period}
        <input
          className={input}
          type="number"
          required
          min={draft.id === "auto-update" ? 300 : 15}
          max={86400}
          defaultValue={policy.period_secs}
          onChange={(e) => set({ period_secs: e.target.valueAsNumber })}
        />
      </label>
      <label className="block">
        {t.jitter}
        <input
          className={input}
          type="number"
          required
          min={0}
          max={Math.min(policy.period_secs || 3600, 3600)}
          defaultValue={policy.jitter_secs}
          onChange={(e) => set({ jitter_secs: e.target.valueAsNumber })}
        />
      </label>
    </>
  );
}
