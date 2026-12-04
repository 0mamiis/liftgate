import * as React from "react";
import { useState } from "react";
import { CircleAlert, CircleCheck, Gauge, LogIn, Pencil, Play, Star } from "lucide-react";
import { CopyButton } from "@/components/CopyButton";
import { InstanceQuota } from "@/components/QuotaPanel";
import { Button, Pill, Switch, type Tone } from "@/components/ui";
import { useGateway } from "@/hooks/gateway";
import { errorMessage } from "@/lib/api";
import { formatNumber, formatUsd } from "@/lib/format";
import { useI18n } from "@/lib/i18n";
import { driverLabel, isStatefulProvider, providerMeta, providerReadiness } from "@/lib/provider";
import type {
  ProviderProbeFailure,
  ProviderProbeReport,
  ProviderReadiness,
  ProviderTelemetrySummary,
  ProviderUsage,
} from "@/types/telemetry";

const READINESS_TONE: Record<ProviderReadiness, Tone> = {
  ready: "ok",
  missing_credentials: "warn",
  disabled: "neutral",
  unknown: "neutral",
};

function KindLine({ p }: { p: ProviderTelemetrySummary }): React.JSX.Element {
  const { m } = useI18n();
  const t = m.providers;
  return (
    <span className="text-[11.5px] text-fg-3" title={p.driver}>
      {driverLabel(p.driver)} · {isStatefulProvider(p) ? t.kind.stateful : t.kind.http}
    </span>
  );
}

export function ProviderInspector({
  p,
  origin,
  busy,
  usage,
  onMakeDefault,
  onEdit,
  onToggle,
}: {
  p: ProviderTelemetrySummary;
  origin: string;
  busy: boolean;
  usage: ProviderUsage | undefined;
  onMakeDefault: () => void;
  onEdit: () => void;
  onToggle: (enabled: boolean) => void;
}): React.JSX.Element {
  const { m } = useI18n();
  const t = m.providers;
  const readiness = providerReadiness(p);
  const meta = providerMeta(p.id);
  const blocked = readiness === "missing_credentials" || readiness === "disabled" ? readiness : null;
  const launch = `lg cx -P ${p.id}`;
  const baseUrl = `${origin}/p/${p.id}/v1`;
  const loginCmd =
    p.driver === "agy_acp"
      ? `lg provider login ${p.id}`
      : p.driver === "codex_app_server"
        ? `lg provider login ${p.id} --cli`
        : null;
  const local =
    origin === window.location.origin &&
    window.location.protocol === "http:" &&
    /^(localhost|127(?:\.\d+){3}|\[::1\])$/.test(window.location.hostname);
  const { client } = useGateway();
  const [loginState, setLoginState] = useState<"idle" | "opening" | "opened" | "failed">("idle");
  const [loginError, setLoginError] = useState("");
  const [quota, setQuota] = useState(false);
  const [probe, setProbe] = useState<ProviderProbeReport | ProviderProbeFailure | "running">();
  const onTest = async () => {
    setProbe("running");
    try {
      setProbe(await client.testProvider(p.id));
    } catch (e) {
      setProbe({ ok: false, provider_id: p.id, kind: "gateway_error", error: errorMessage(e) });
    }
  };
  const cliAuth = isStatefulProvider(p) && !p.auth_source.startsWith("env:") && !p.auth_source.startsWith("stored:");
  const login = async () => {
    setProbe(undefined);
    setLoginState("opening");
    try {
      await client.openInstanceLogin(p.id);
      setLoginState("opened");
    } catch (e) {
      setLoginError(errorMessage(e));
      setLoginState("failed");
    }
  };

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
          <Pill tone={cliAuth && readiness === "ready" ? "neutral" : READINESS_TONE[readiness]}>
            {cliAuth && readiness === "ready" ? t.cliAuth : t.status[readiness]}
          </Pill>
          <Switch
            checked={p.enabled}
            disabled={busy || (p.active && p.enabled)}
            label={t.enabledLabel}
            onChange={onToggle}
          />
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
          {p.data_dir && (
            <>
              <dt className="text-fg-3">{t.profileDir}</dt>
              <dd className="lg-num m-0 truncate text-fg-2" title={p.data_dir}>
                {p.data_dir}
              </dd>
            </>
          )}
        </dl>

        {loginCmd && (
          <div className="rounded-lg border border-line p-3">
            <div className="flex flex-wrap items-center gap-2">
              {p.driver === "agy_acp" && local && (
                <Button
                  size="sm"
                  variant="primary"
                  disabled={loginState === "opening" || probe === "running"}
                  onClick={() => void login()}
                >
                  <LogIn />
                  {t.login}
                </Button>
              )}
              <code className="text-xs">{loginCmd}</code>
              <CopyButton value={loginCmd} title={loginCmd} />
            </div>
            <p className="lg-hint mt-2" role="status">
              {loginState === "opened"
                ? t.opened
                : loginState === "failed"
                  ? loginError + " · " + t.loginHelp
                  : t.loginHelp}
            </p>
          </div>
        )}
        {!loginCmd && readiness === "missing_credentials" && (
          <p className="lg-hint">{t.needsKey(<code>{`lg provider login ${p.id}`}</code>)}</p>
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
              disabled={busy || blocked !== null}
              title={blocked ? t.setDefaultBlocked[blocked] : undefined}
              onClick={onMakeDefault}
            >
              <Star />
              {t.setDefault}
            </Button>
          )}
          <Button
            size="sm"
            variant="ghost"
            disabled={loginState === "opening" || probe === "running" || readiness === "disabled"}
            onClick={onTest}
          >
            <Play />
            {probe === "running" ? t.testing : t.test}
          </Button>
          <Button size="sm" variant="ghost" disabled={busy} onClick={onEdit}>
            <Pencil />
            {t.edit}
          </Button>
          {isStatefulProvider(p) && (
            <Button size="sm" variant="ghost" aria-expanded={quota} onClick={() => setQuota(!quota)}>
              <Gauge />
              {t.quotaAction}
            </Button>
          )}
          <span className="ml-auto inline-flex items-center gap-1">
            {usage && usage.calls > 0 && (
              <span className="lg-num mr-1 text-[11.5px] text-fg-3">
                {t.usageLine(formatNumber(usage.calls), formatUsd(usage.cost_usd))}
              </span>
            )}
            <CopyButton value={launch} title={`${t.copyLaunch}: ${launch}`} />
            <CopyButton value={baseUrl} title={`${t.copyBaseUrl}: ${baseUrl}`} />
          </span>
        </div>
        {quota && <InstanceQuota provider={p} />}
      </div>
    </section>
  );
}
