import * as React from "react";
import { useEffect, useMemo, useRef, useState } from "react";
import { CircleAlert, CircleCheck, Play, Star } from "lucide-react";
import { CodeBlock } from "@/components/CodeBlock";
import { CopyButton } from "@/components/CopyButton";
import { Button, Card, EmptyState, Note, Pill, ProviderBadge, Segmented, SwitchRow, type Tone } from "@/components/ui";
import { useGateway } from "@/hooks/gateway";
import { errorMessage } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { isStatefulProvider, providerMeta, providerReadiness, sortProviderIds } from "@/lib/provider";
import type {
  OptimizationMode,
  OptimizationPolicy,
  ProviderProbeFailure,
  ProviderProbeReport,
  ProviderReadiness,
  ProviderTelemetrySummary,
} from "@/types/telemetry";

type Flash = { tone: "ok" | "err"; text: string; undoTo?: string };
type SpillChoice = "auto" | "on" | "off";

const READINESS_TONE: Record<ProviderReadiness, Tone> = {
  ready: "ok",
  missing_credentials: "warn",
  disabled: "neutral",
  unknown: "neutral",
};

function spillChoice(policy: OptimizationPolicy): SpillChoice {
  if (policy.spill_truncation === true) return "on";
  if (policy.spill_truncation === false) return "off";
  return "auto";
}

function KindLine({ p }: { p: ProviderTelemetrySummary }): React.JSX.Element {
  const { m } = useI18n();
  const t = m.providers;
  return (
    <span className="lg-num text-[11.5px] text-fg-3">
      {isStatefulProvider(p) ? t.kind.stateful : t.kind.http} · {p.driver}
    </span>
  );
}

function ProviderCard({
  p,
  origin,
  busy,
  probe,
  onMakeDefault,
  onTest,
}: {
  p: ProviderTelemetrySummary;
  origin: string;
  busy: boolean;
  probe: ProviderProbeReport | ProviderProbeFailure | "running" | undefined;
  onMakeDefault: () => void;
  onTest: () => void;
}): React.JSX.Element {
  const { m } = useI18n();
  const t = m.providers;
  const readiness = providerReadiness(p);
  const meta = providerMeta(p.id);
  const blocked = readiness === "missing_credentials" || readiness === "disabled" ? readiness : null;
  const launch = `lg cx -P ${p.id}`;
  const baseUrl = `${origin}/p/${p.id}/v1`;

  return (
    <section className="lg-card flex min-w-0 flex-col" data-active={p.active || undefined}>
      <header className="lg-card-head">
        <div className="min-w-0">
          <h2 className="lg-card-title flex items-center gap-2">
            <span className="lg-swatch" style={{ background: meta.color }} aria-hidden="true" />
            <span className="truncate">{p.display_name || meta.label}</span>
          </h2>
          <p className="lg-card-sub flex flex-wrap items-center gap-x-2">
            <code className="lg-num">{p.id}</code>
            <KindLine p={p} />
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          {p.active && (
            <Pill tone="accent" icon={<Star className="size-3" />}>
              {t.isDefault}
            </Pill>
          )}
          <Pill tone={READINESS_TONE[readiness]}>{t.status[readiness]}</Pill>
        </div>
      </header>

      <div className="lg-card-body flex flex-1 flex-col gap-3">
        <dl className="m-0 grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1.5 text-[12.5px]">
          <dt className="text-fg-3">{t.models}</dt>
          <dd className="lg-num m-0 truncate text-fg">
            {p.default_model}
            {p.fast_model ? <span className="text-fg-3"> / {p.fast_model}</span> : null}
          </dd>
          <dt className="text-fg-3">{t.endpoint}</dt>
          <dd className="lg-num m-0 truncate text-fg-2" title={p.endpoint ?? undefined}>
            {p.endpoint ?? t.localCli}
          </dd>
          <dt className="text-fg-3">{t.credentials}</dt>
          <dd className="lg-num m-0 truncate text-fg-2">{p.auth_source}</dd>
          <dt className="text-fg-3">{t.largeOutput}</dt>
          <dd className="m-0 text-fg-2">{p.spill_enabled ? t.spillGuard : t.nativeWindow}</dd>
        </dl>

        {readiness === "missing_credentials" && (
          <p className="lg-hint m-0 [overflow-wrap:anywhere]">{t.needsKey(<code>lg provider login {p.id}</code>)}</p>
        )}
        {readiness === "disabled" && (
          <p className="lg-hint m-0 [overflow-wrap:anywhere]">{t.enableHint(<code>lg provider enable {p.id}</code>)}</p>
        )}

        {probe !== undefined && probe !== "running" && (
          <div
            className="lg-num flex items-start gap-1.5 text-[12px]"
            data-tone={probe.ok ? "ok" : "err"}
            role={probe.ok ? undefined : "alert"}
          >
            {probe.ok ? (
              <>
                <CircleCheck className="size-3.5 shrink-0 text-ok" />
                <span className="text-ok-fg">
                  {t.testOk(Math.round(probe.latency_ms), probe.models_discovered ?? null)}
                </span>
              </>
            ) : (
              <>
                <CircleAlert className="size-3.5 shrink-0 text-err" />
                <span className="min-w-0 break-words text-err-fg" title={probe.error}>
                  {t.testFail(probe.kind)} — {probe.error}
                </span>
              </>
            )}
          </div>
        )}

        <div className="mt-auto flex flex-wrap items-center gap-1.5 pt-1">
          {!p.active && (
            <Button
              size="sm"
              variant="primary"
              disabled={busy || blocked !== null}
              title={blocked ? t.setDefaultBlocked[blocked] : undefined}
              onClick={onMakeDefault}
            >
              <Star />
              {t.setDefault}
            </Button>
          )}
          <Button size="sm" disabled={probe === "running" || readiness === "disabled"} onClick={onTest}>
            <Play />
            {probe === "running" ? t.testing : t.test}
          </Button>
          <span className="ml-auto inline-flex items-center gap-1">
            <CopyButton value={launch} title={`${t.copyLaunch}: ${launch}`} />
            <CopyButton value={baseUrl} title={`${t.copyBaseUrl}: ${baseUrl}`} />
          </span>
        </div>
      </div>
    </section>
  );
}

export function ProvidersView(): React.JSX.Element {
  const { client, snapshot, refresh } = useGateway();
  const { m } = useI18n();
  const t = m.providers;
  const [flash, setFlash] = useState<Flash | null>(null);
  const [busy, setBusy] = useState(false);
  const [probes, setProbes] = useState<Record<string, ProviderProbeReport | ProviderProbeFailure | "running">>({});
  const flashTimer = useRef<number | null>(null);

  const providers = useMemo(() => {
    const list = snapshot?.providers ?? [];
    const order = sortProviderIds(list.map((p) => p.id));
    return [...list].sort((a, b) => order.indexOf(a.id) - order.indexOf(b.id));
  }, [snapshot?.providers]);
  const active = providers.find((p) => p.active) ?? null;
  const optMode: OptimizationMode = snapshot?.optimization_mode ?? "optimized";
  const policy = snapshot?.optimization_policy;
  const origin = client.origin;

  useEffect(
    () => () => {
      if (flashTimer.current !== null) window.clearTimeout(flashTimer.current);
    },
    [],
  );

  const showFlash = (next: Flash): void => {
    setFlash(next);
    if (flashTimer.current !== null) window.clearTimeout(flashTimer.current);
    flashTimer.current = window.setTimeout(() => setFlash(null), next.undoTo ? 9000 : 5000);
  };

  const makeDefault = (id: string, undoTo?: string): void => {
    if (busy) return;
    setBusy(true);
    client
      .setActiveProvider(id)
      .then(() => {
        refresh();
        showFlash({ tone: "ok", text: t.switched(id), undoTo });
      })
      .catch((err: unknown) => showFlash({ tone: "err", text: t.failed(errorMessage(err)) }))
      .finally(() => setBusy(false));
  };

  const applyOptimization = (update: Parameters<typeof client.setOptimizationPolicy>[0], label: string): void => {
    if (busy) return;
    setBusy(true);
    client
      .setOptimizationPolicy(update)
      .then(() => {
        refresh();
        showFlash({ tone: "ok", text: t.optApplied(label) });
      })
      .catch((err: unknown) => showFlash({ tone: "err", text: t.failed(errorMessage(err)) }))
      .finally(() => setBusy(false));
  };

  const togglePolicy = (patch: Partial<OptimizationPolicy>): void => {
    if (!policy) return;
    const next = { ...policy, ...patch };
    applyOptimization({ policy: next }, t.optModes.custom);
  };

  const runTest = (id: string): void => {
    setProbes((prev) => ({ ...prev, [id]: "running" }));
    client
      .testProvider(id)
      .then((result) => setProbes((prev) => ({ ...prev, [id]: result })))
      .catch((err: unknown) =>
        setProbes((prev) => ({
          ...prev,
          [id]: { ok: false, provider_id: id, kind: "gateway_error", error: errorMessage(err) },
        })),
      );
  };

  if (!snapshot || providers.length === 0) {
    return (
      <Card>
        <EmptyState title={m.shell.views.providers} hint={t.noProviders} />
      </Card>
    );
  }

  const sdkProvider = active?.id ?? "agy";
  const sdkSnippet = `# OpenAI SDK / Codex-compatible clients
export OPENAI_BASE_URL="${origin}/p/${sdkProvider}/v1"
# Anthropic SDK / Claude-compatible clients
export ANTHROPIC_BASE_URL="${origin}/p/${sdkProvider}"

# Launchers: one session on a provider, nothing global changes
lg cx -P openai
lg cc -P anthropic@passthrough
lg oc --provider gemini --opt passthrough`;

  return (
    <>
      {flash && (
        <Note tone={flash.tone} icon={flash.tone === "ok" ? <CircleCheck /> : <CircleAlert />}>
          <span className="inline-flex flex-wrap items-center gap-2">
            {flash.text}
            {flash.undoTo && (
              <Button size="sm" variant="ghost" disabled={busy} onClick={() => makeDefault(flash.undoTo ?? "agy")}>
                {t.undo}
              </Button>
            )}
          </span>
        </Note>
      )}

      {active && providerReadiness(active) !== "ready" && (
        <Note tone="warn" icon={<CircleAlert />}>
          <span className="[overflow-wrap:anywhere]">
            {t.defaultNotReady(
            active.id,
            <code>
              {providerReadiness(active) === "disabled"
                ? `lg provider enable ${active.id}`
                : `lg provider login ${active.id}`}
              </code>,
            )}
          </span>
        </Note>
      )}

      <div className="grid grid-cols-1 gap-4 xl:grid-cols-[minmax(0,1fr)_minmax(0,1.25fr)]">
        <Card className="min-w-0" title={t.routingTitle} sub={t.routingSub}>
          <div className="flex flex-col gap-4">
            <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-line bg-surface-2/40 px-3 py-2.5">
              <div className="min-w-0">
                <div className="text-[11.5px] text-fg-3">{t.defaultLabel}</div>
                <ProviderBadge id={active?.id} className="text-[14px] font-semibold text-fg" />
              </div>
              {active && (
                <div className="min-w-0 text-right">
                  <div className="text-[11.5px] text-fg-3">{t.defaultModel}</div>
                  <div className="lg-num truncate text-[13px] text-fg">{active.default_model}</div>
                </div>
              )}
            </div>
            <ol className="m-0 flex list-none flex-col gap-2 p-0 text-[12.5px] text-fg-2 [overflow-wrap:anywhere]">
              {t.routingSteps.map((step, idx) => (
                <li key={idx} className="flex gap-2.5">
                  <span className="lg-num flex size-5 shrink-0 items-center justify-center rounded-full bg-surface-2 text-[11px] text-fg-3">
                    {idx + 1}
                  </span>
                  <span className="min-w-0">{step(<code>-P &lt;id&gt;</code>)}</span>
                </li>
              ))}
            </ol>
          </div>
        </Card>

        <Card
          className="min-w-0"
          title={t.optTitle}
          sub={t.optSub}
          actions={
            <Segmented<OptimizationMode>
              ariaLabel={t.optTitle}
              value={optMode}
              onChange={(mode) => {
                if (mode === optMode || mode === "custom") return;
                applyOptimization({ mode }, t.optModes[mode]);
              }}
              options={[
                { value: "optimized", label: t.optModes.optimized },
                { value: "passthrough", label: t.optModes.passthrough },
                ...(optMode === "custom" ? [{ value: "custom" as const, label: t.optModes.custom }] : []),
              ]}
            />
          }
        >
          <p className="lg-hint m-0 mb-3">{t.optModeHint[optMode]}</p>
          {policy && (
            <div className="grid grid-cols-1 gap-x-8 gap-y-3 md:grid-cols-2">
              <SwitchRow
                title={t.optSwitches.prompt}
                hint={t.optSwitches.promptHint}
                checked={policy.prompt_distillation}
                disabled={busy}
                onChange={(v) => togglePolicy({ prompt_distillation: v })}
              />
              <SwitchRow
                title={t.optSwitches.tools}
                hint={t.optSwitches.toolsHint}
                checked={policy.tool_virtualization}
                disabled={busy}
                onChange={(v) => togglePolicy({ tool_virtualization: v })}
              />
              <SwitchRow
                title={t.optSwitches.codeMode}
                hint={t.optSwitches.codeModeHint}
                checked={policy.code_mode_enhancements}
                disabled={busy}
                onChange={(v) => togglePolicy({ code_mode_enhancements: v })}
              />
              <SwitchRow
                title={t.optSwitches.billing}
                hint={t.optSwitches.billingHint}
                checked={policy.strip_billing_noise}
                disabled={busy}
                onChange={(v) => togglePolicy({ strip_billing_noise: v })}
              />
              <div className="flex flex-wrap items-start justify-between gap-x-4 gap-y-2 md:col-span-2">
                <div className="min-w-0">
                  <div className="text-[12.5px] font-medium text-fg">{t.optSwitches.spill}</div>
                  <p className="lg-hint m-0 mt-0.5">{t.optSwitches.spillHint}</p>
                </div>
                <Segmented<SpillChoice>
                  ariaLabel={t.optSwitches.spill}
                  value={spillChoice(policy)}
                  onChange={(choice) =>
                    togglePolicy({ spill_truncation: choice === "auto" ? null : choice === "on" })
                  }
                  options={[
                    { value: "auto", label: t.optSwitches.spillAuto },
                    { value: "on", label: t.optSwitches.spillOn },
                    { value: "off", label: t.optSwitches.spillOff },
                  ]}
                />
              </div>
            </div>
          )}
          <p className="lg-hint m-0 mt-3 [overflow-wrap:anywhere]">
            {t.optOverride(<code>lg cx --opt passthrough</code>)} · <code>/p/&lt;id&gt;@passthrough</code>
          </p>
        </Card>
      </div>

      <div>
        <div className="mb-2 flex flex-wrap items-baseline justify-between gap-2 px-0.5">
          <h2 className="m-0 text-[13px] font-semibold text-fg">{t.providersTitle(providers.length)}</h2>
          <p className="lg-hint m-0">{t.providersSub}</p>
        </div>
        <div className="grid grid-cols-1 gap-4 md:grid-cols-2 2xl:grid-cols-3">
          {providers.map((p) => (
            <ProviderCard
              key={p.id}
              p={p}
              origin={origin}
              busy={busy}
              probe={probes[p.id]}
              onMakeDefault={() => makeDefault(p.id, active?.id)}
              onTest={() => runTest(p.id)}
            />
          ))}
        </div>
      </div>

      <Card className="min-w-0" title={t.sdkTitle} sub={t.sdkSub}>
        <CodeBlock code={sdkSnippet} language="sh" maxHeight={null} />
      </Card>
    </>
  );
}
