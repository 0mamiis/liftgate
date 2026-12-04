import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Settings2 } from "lucide-react";
import { SchedulerDial } from "@/components/scheduler/Dial";
import { EventList } from "@/components/scheduler/EventList";
import { JobList } from "@/components/scheduler/JobList";
import { SettingsDialog } from "@/components/scheduler/SettingsDialog";
import { button, type Draft, type JobRow } from "@/components/scheduler/shared";
import { markReplaced } from "@/components/wheel/status";
import { useGateway } from "@/hooks/gateway";
import { errorMessage } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import type { Edit, SchedulerReport } from "@/types/scheduler";

const Wheel3D = lazy(() => import("@/components/wheel/Wheel3D").then((m) => ({ default: m.Wheel3D })));

/** A report, when it arrived (`performance.now()`), and the wall clock at gateway time 0. */
type Sample = { report: SchedulerReport; received: number; base: number };

export function SchedulerView() {
  const { client } = useGateway();
  const { m, locale } = useI18n();
  const t = m.scheduler;
  const formatter = useMemo(() => new Intl.DateTimeFormat(locale, { timeStyle: "medium", hour12: false }), [locale]);
  const [sample, setSample] = useState<Sample | null>(null);
  const [error, setError] = useState("");
  const [draft, setDraft] = useState<Draft | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState("");
  const base = sample?.base ?? 0;
  const timeOf = useCallback(
    (ms: number) => (Math.abs(base + ms) <= 8.64e15 ? formatter.format(base + ms) : "—"),
    [formatter, base],
  );
  const [three, setThree] = useState(false);
  const [focus, setFocus] = useState("");
  const [clock, setClock] = useState(0);
  const serial = useRef(0);
  const dialog = useRef<HTMLDialogElement>(null);
  function publish(report: SchedulerReport) {
    const received = performance.now();
    setSample({
      report: {
        ...report,
        wheel: { ...report.wheel, events: markReplaced(report.wheel.events) },
      },
      received,
      base: Date.now() - report.now,
    });
    setClock(received);
    setError("");
  }
  useEffect(() => {
    setSample(null);
    setDraft(null);
    setSaving(false);
    setFocus("");
    let pending = false;
    async function poll() {
      if (document.hidden || pending) return;
      pending = true;
      const version = serial.current;
      try {
        const r = await client.scheduler();
        if (version === serial.current) publish(r);
      } catch (e) {
        if (version === serial.current) setError(errorMessage(e));
      } finally {
        pending = false;
      }
    }
    void poll();
    const timer = window.setInterval(poll, 2500);
    const animation = window.setInterval(() => {
      if (!document.hidden) setClock(performance.now());
    }, 250);
    document.addEventListener("visibilitychange", poll);
    return () => {
      serial.current++;
      clearInterval(timer);
      clearInterval(animation);
      document.removeEventListener("visibilitychange", poll);
    };
  }, [client]);
  function open(d: Draft) {
    setSaveError("");
    setDraft(d);
    dialog.current?.showModal();
  }
  async function save(edit: Edit) {
    setSaving(true);
    const version = ++serial.current;
    try {
      const r = await client.scheduler(edit);
      if (version !== serial.current) return;
      publish(r);
      dialog.current?.close();
    } catch (e) {
      if (version === serial.current) setSaveError(errorMessage(e));
    } finally {
      if (version === serial.current) {
        serial.current++;
        setSaving(false);
      }
    }
  }
  if (!sample) return <div className="lg-page">{error || t.connecting}</div>;
  const { report } = sample;
  const { wheel, now, invalid, warmup, demo } = report;
  const { tick_ms, slots, concurrency } = wheel.config;
  // Advance between polls, but never more than 3.5 s past the last report or while disconnected.
  const time = now + (error ? 0 : Math.min(Math.max(clock - sample.received, 0), 3500));
  const tick = Math.max(wheel.cursor, time / tick_ms);
  const rows: JobRow[] = Object.entries(wheel.jobs).sort((a, b) => (a[1].due ?? Infinity) - (b[1].due ?? Infinity));
  return (
    <main className="lg-page space-y-4">
      <header className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold">{m.shell.views.scheduler}</h1>
          <p className="text-sm text-fg-3">{t.subtitle}</p>
        </div>
        <button
          disabled={invalid || demo}
          className={button}
          onClick={() => open({ type: "wheel", tick_ms, slots, concurrency })}
        >
          <Settings2 size={16} />
          {t.wheelSettings}
        </button>
      </header>
      {error && (
        <p role="alert">
          {t.disconnected} · {error}
        </p>
      )}
      {demo && <p className="text-sm text-fg-3">{t.demo}</p>}
      {invalid && <p role="alert">{t.invalid}</p>}
      {!warmup && <p>LIFTGATE_QUOTA_WARMUP=0</p>}
      <div
        role="group"
        aria-label={t.viewMode}
        className="inline-flex w-fit gap-1 rounded-xl border border-line bg-surface p-1"
      >
        {[false, true].map((mode) => (
          <button
            key={String(mode)}
            aria-pressed={mode === three}
            onClick={() => setThree(mode)}
            className={"rounded-lg px-4 py-1.5 text-sm " + (mode === three ? "bg-line font-semibold" : "text-fg-3")}
          >
            {mode ? t.layered3d : t.simpleDial}
          </button>
        ))}
      </div>
      {three &&
        (wheel.levels === undefined ? (
          <p>{t.needsLevels}</p>
        ) : (
          <Suspense fallback={<p>{t.loadingView}</p>}>
            <Wheel3D key={wheel.geometry_seq ?? 0} wheel={wheel} focus={focus} setFocus={setFocus} timeOf={timeOf} />
          </Suspense>
        ))}
      <div className={three ? "grid gap-4" : "grid gap-4 lg:grid-cols-[minmax(280px,1fr)_minmax(0,2fr)]"}>
        {!three && <SchedulerDial config={wheel.config} rows={rows} focus={focus} time={time} tick={tick} />}
        <JobList
          report={report}
          rows={rows}
          focus={focus}
          setFocus={setFocus}
          three={three}
          time={time}
          timeOf={timeOf}
          onEdit={open}
        />
      </div>
      <EventList events={wheel.events} focus={focus} setFocus={setFocus} timeOf={timeOf} />
      <SettingsDialog
        dialogRef={dialog}
        draft={draft}
        setDraft={setDraft}
        saving={saving}
        error={saveError}
        overrides={wheel.config.overrides}
        onSave={(edit) => void save(edit)}
      />
    </main>
  );
}
