import * as React from "react";
import { useEffect, useMemo, useState } from "react";
import { CircleAlert, CircleCheck, Play, Save } from "lucide-react";
import { Modal } from "@/components/ui/dialog";
import { Button, Field, Note, Segmented, Select, SwitchRow } from "@/components/ui";
import {
  ModelLimitsEditor,
  applyLimitDrafts,
  invalidLimitModel,
  limitDraftsFrom,
  type LimitDrafts,
} from "@/components/ProviderModelLimits";
import { useGateway } from "@/hooks/gateway";
import { errorMessage } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import type {
  OptimizationPolicy,
  ProviderDriverKind,
  ProviderModelEntry,
  ProviderProbeFailure,
  ProviderProbeReport,
  ProviderProfile,
  ProviderTemplate,
} from "@/types/telemetry";

export type EditorTarget = { kind: "new" } | { kind: "edit"; id: string };

type AuthKind = "none" | "env" | "stored";
type ProxyMode = "inherit" | "direct" | "custom";
type OptChoice = "inherit" | "optimized" | "passthrough";

interface Draft {
  id: string;
  driver: ProviderDriverKind;
  displayName: string;
  endpoint: string;
  command: string;
  authKind: AuthKind;
  envVar: string;
  apiKey: string;
  clearKey: boolean;
  defaultModel: string;
  fastModel: string;
  titleModel: string;
  proxyMode: ProxyMode;
  proxyUrl: string;
  opt: OptChoice;
  nativeSearch: boolean | undefined;
  gatewaySearch: boolean;
  freeform: boolean | undefined;
  enabled: boolean;
}

const HTTP_DRIVERS: ReadonlySet<string> = new Set(["openai_responses", "anthropic_messages", "google_gemini"]);
const ID_PATTERN = /^[a-z0-9][a-z0-9_-]{0,63}$/;
const DRIVER_ORDER = [
  "openai_responses",
  "anthropic_messages",
  "google_gemini",
  "codex_app_server",
  "grok_acp",
  "agy_acp",
] as const;

const OPTIMIZED: OptimizationPolicy = {
  prompt_distillation: true,
  tool_virtualization: true,
  code_mode_enhancements: true,
  strip_billing_noise: true,
  spill_truncation: null,
};
const PASSTHROUGH: OptimizationPolicy = {
  prompt_distillation: false,
  tool_virtualization: false,
  code_mode_enhancements: false,
  strip_billing_noise: false,
  spill_truncation: false,
};

function optChoice(policy: OptimizationPolicy | null | undefined): OptChoice {
  if (!policy) return "inherit";
  return policy.prompt_distillation ? "optimized" : "passthrough";
}

function toDraft(profile: ProviderProfile, isNew: boolean): Draft {
  const auth = profile.auth;
  const boolExtra = (key: string): boolean | undefined =>
    typeof profile[key] === "boolean" ? (profile[key] as boolean) : undefined;
  return {
    id: isNew ? "" : profile.id,
    driver: profile.driver,
    displayName: isNew ? "" : profile.display_name,
    endpoint: profile.endpoint ?? "",
    command: profile.command ?? "",
    authKind: auth.kind,
    envVar: auth.kind === "env" ? auth.var : "",
    apiKey: "",
    clearKey: false,
    defaultModel: profile.default_model,
    fastModel: profile.fast_model ?? "",
    titleModel: profile.title_model ?? "",
    proxyMode: profile.force_direct_proxy ? "direct" : profile.proxy ? "custom" : "inherit",
    proxyUrl: profile.proxy ?? "",
    opt: optChoice(profile.optimization),
    nativeSearch: boolExtra("supports_native_web_search"),
    gatewaySearch: boolExtra("gateway_web_search") ?? false,
    freeform: boolExtra("supports_custom_freeform_tools"),
    enabled: profile.enabled,
  };
}

function fromDraft(base: ProviderProfile, d: Draft): ProviderProfile {
  const isHttp = HTTP_DRIVERS.has(d.driver);
  const out: ProviderProfile = {
    ...base,
    id: d.id.trim(),
    driver: d.driver,
    display_name: d.displayName.trim(),
    enabled: d.enabled,
    endpoint: isHttp ? d.endpoint.trim() || null : null,
    command: !isHttp ? d.command.trim() || null : null,
    auth:
      d.authKind === "env"
        ? { kind: "env", var: d.envVar.trim() }
        : d.authKind === "stored"
          ? { kind: "stored" }
          : { kind: "none" },
    proxy: d.proxyMode === "custom" ? d.proxyUrl.trim() || null : null,
    force_direct_proxy: d.proxyMode === "direct",
    default_model: d.defaultModel.trim(),
    fast_model: d.fastModel.trim() || null,
    title_model: d.titleModel.trim() || null,
    optimization: d.opt === "inherit" ? null : d.opt === "optimized" ? OPTIMIZED : PASSTHROUGH,
  };
  if (d.nativeSearch !== undefined) out.supports_native_web_search = d.nativeSearch;
  if (d.gatewaySearch) out.gateway_web_search = true;
  else delete out.gateway_web_search;
  if (d.freeform !== undefined) out.supports_custom_freeform_tools = d.freeform;
  return out;
}

export function ProviderEditor({
  target,
  onClose,
  onSaved,
}: {
  target: EditorTarget | null;
  onClose: () => void;
  onSaved: (id: string) => void;
}): React.JSX.Element {
  const { client } = useGateway();
  const { m } = useI18n();
  const t = m.providers.editor;
  const [templates, setTemplates] = useState<ProviderTemplate[]>([]);
  const [base, setBase] = useState<ProviderProfile | null>(null);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [hasStoredKey, setHasStoredKey] = useState(false);
  const [catalog, setCatalog] = useState<ProviderModelEntry[]>([]);
  const [limitDrafts, setLimitDrafts] = useState<LimitDrafts>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [probe, setProbe] = useState<ProviderProbeReport | ProviderProbeFailure | null>(null);
  const isNew = target?.kind === "new";

  useEffect(() => {
    if (!target) return;
    let cancelled = false;
    setError(null);
    setProbe(null);
    setDraft(null);
    const load = async (): Promise<void> => {
      try {
        if (target.kind === "edit") {
          const detail = await client.providerDetail(target.id);
          if (cancelled) return;
          setBase(detail.profile);
          setDraft(toDraft(detail.profile, false));
          setHasStoredKey(detail.has_stored_key);
          setCatalog(detail.catalog);
          setLimitDrafts(limitDraftsFrom(detail.catalog));
        } else {
          const { templates: list } = await client.providerTemplates();
          if (cancelled) return;
          setTemplates(list);
          const first = list.find((x) => x.driver === "openai_responses") ?? list[0];
          if (first) {
            setBase(first.profile);
            setDraft({ ...toDraft(first.profile, true), authKind: "stored" });
          }
          setHasStoredKey(false);
          setCatalog([]);
          setLimitDrafts({});
        }
      } catch (err) {
        if (!cancelled) setError(errorMessage(err));
      }
    };
    void load();
    return () => {
      cancelled = true;
    };
  }, [target, client]);

  const patch = (p: Partial<Draft>): void => setDraft((prev) => (prev ? { ...prev, ...p } : prev));

  const pickTemplate = (driver: string): void => {
    const tpl = templates.find((x) => x.driver === driver);
    if (!tpl || !draft) return;
    setBase(tpl.profile);
    setDraft({
      ...toDraft(tpl.profile, true),
      id: draft.id,
      displayName: draft.displayName,
      authKind: HTTP_DRIVERS.has(tpl.driver) ? "stored" : "none",
    });
  };

  const validation = useMemo((): string | null => {
    if (!draft) return null;
    if (!ID_PATTERN.test(draft.id.trim())) return t.invalidId;
    if (HTTP_DRIVERS.has(draft.driver) && !draft.endpoint.trim()) return t.needEndpoint;
    if (!draft.defaultModel.trim()) return t.needModel;
    const badLimit = invalidLimitModel(catalog, limitDrafts);
    if (badLimit) return t.limitsInvalid(badLimit);
    return null;
  }, [draft, t, catalog, limitDrafts]);

  const save = async (andTest: boolean): Promise<void> => {
    if (!draft || !base || validation) return;
    setBusy(true);
    setError(null);
    setProbe(null);
    try {
      const profile = fromDraft(base, draft);
      if (catalog.length > 0) profile.custom_models = applyLimitDrafts(base, catalog, limitDrafts);
      const key =
        draft.authKind === "stored" && draft.apiKey.trim()
          ? draft.apiKey.trim()
          : draft.clearKey || draft.authKind !== "stored"
            ? hasStoredKey
              ? ""
              : undefined
            : undefined;
      await client.upsertProvider(profile, key, isNew);
      onSaved(profile.id);
      if (andTest) {
        setProbe(await client.testProvider(profile.id));
        const detail = await client.providerDetail(profile.id).catch(() => null);
        if (detail) {
          setCatalog(detail.catalog);
          setLimitDrafts(limitDraftsFrom(detail.catalog));
          setHasStoredKey(detail.has_stored_key);
        }
      } else {
        onClose();
      }
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const isHttp = draft ? HTTP_DRIVERS.has(draft.driver) : true;
  const modelListId = "lg-provider-models";

  return (
    <Modal
      open={target !== null}
      onOpenChange={(open) => !open && onClose()}
      title={isNew ? t.titleNew : t.titleEdit(target?.kind === "edit" ? target.id : "")}
      description={t.description}
      className="max-w-[640px]"
    >
      {!draft ? (
        error ? (
          <Note tone="err" icon={<CircleAlert />}>
            {error}
          </Note>
        ) : (
          <div className="py-6 text-center text-[12.5px] text-fg-3">…</div>
        )
      ) : (
        <form
          className="mt-4 flex max-h-[70vh] flex-col gap-4 overflow-y-auto pr-1"
          onSubmit={(ev) => {
            ev.preventDefault();
            void save(false);
          }}
        >
          {isNew && (
            <Field label={t.kind} htmlFor="pe-kind">
              <Select
                ariaLabel={t.kind}
                className="w-full"
                value={draft.driver}
                onChange={pickTemplate}
                options={DRIVER_ORDER.filter((d) => templates.some((x) => x.driver === d)).map((d) => ({
                  value: d,
                  label: t.kinds[d] ?? d,
                }))}
              />
            </Field>
          )}
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <Field label={t.id} htmlFor="pe-id" hint={isNew ? t.idHint : undefined}>
              <input
                id="pe-id"
                className="lg-input lg-num w-full"
                value={draft.id}
                disabled={!isNew}
                placeholder="my-llm"
                autoComplete="off"
                onChange={(ev) => patch({ id: ev.target.value.toLowerCase() })}
              />
            </Field>
            <Field label={t.name} htmlFor="pe-name">
              <input
                id="pe-name"
                className="lg-input w-full"
                value={draft.displayName}
                placeholder={base?.display_name}
                onChange={(ev) => patch({ displayName: ev.target.value })}
              />
            </Field>
          </div>

          {isHttp ? (
            <Field label={t.endpoint} htmlFor="pe-endpoint" hint={t.endpointHint}>
              <input
                id="pe-endpoint"
                className="lg-input lg-num w-full"
                value={draft.endpoint}
                placeholder="https://…"
                autoComplete="off"
                onChange={(ev) => patch({ endpoint: ev.target.value })}
              />
            </Field>
          ) : (
            <Field label={t.command} htmlFor="pe-command" hint={t.commandHint}>
              <input
                id="pe-command"
                className="lg-input lg-num w-full"
                value={draft.command}
                placeholder={draft.driver === "grok_acp" ? "grok" : draft.driver === "agy_acp" ? "agy" : "codex"}
                autoComplete="off"
                onChange={(ev) => patch({ command: ev.target.value })}
              />
            </Field>
          )}

          <div className="flex flex-col gap-2">
            <span className="lg-label">{t.auth}</span>
            <Segmented<AuthKind>
              ariaLabel={t.auth}
              value={draft.authKind}
              onChange={(authKind) => patch({ authKind })}
              options={[
                { value: "stored", label: t.authStored },
                { value: "env", label: t.authEnv },
                { value: "none", label: t.authNone },
              ]}
            />
            {draft.authKind === "stored" && (
              <>
                <input
                  type="password"
                  className="lg-input lg-num w-full"
                  value={draft.apiKey}
                  autoComplete="new-password"
                  placeholder={hasStoredKey ? t.apiKeyKeep : t.apiKeyNew}
                  aria-label={t.authStored}
                  onChange={(ev) => patch({ apiKey: ev.target.value, clearKey: false })}
                />
                {hasStoredKey && (
                  <label className="flex items-center gap-2 text-[12px] text-fg-3">
                    <input
                      type="checkbox"
                      checked={draft.clearKey}
                      onChange={(ev) => patch({ clearKey: ev.target.checked, apiKey: "" })}
                    />
                    {t.clearKey}
                  </label>
                )}
              </>
            )}
            {draft.authKind === "env" && (
              <input
                className="lg-input lg-num w-full"
                value={draft.envVar}
                placeholder="OPENAI_API_KEY"
                aria-label={t.envVar}
                autoComplete="off"
                onChange={(ev) => patch({ envVar: ev.target.value })}
              />
            )}
          </div>

          <div className="flex flex-col gap-2">
            <span className="lg-label">{t.models}</span>
            <datalist id={modelListId}>
              {catalog.map((model) => (
                <option key={model.id} value={model.id}>
                  {model.display_name}
                </option>
              ))}
            </datalist>
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
              {(
                [
                  ["defaultModel", t.defaultModel],
                  ["fastModel", t.fastModel],
                  ["titleModel", t.titleModel],
                ] as const
              ).map(([key, label]) => (
                <Field key={key} label={label} htmlFor={`pe-${key}`}>
                  <input
                    id={`pe-${key}`}
                    className="lg-input lg-num w-full"
                    list={modelListId}
                    value={draft[key]}
                    autoComplete="off"
                    onChange={(ev) => patch({ [key]: ev.target.value } as Partial<Draft>)}
                  />
                </Field>
              ))}
            </div>
            <p className="lg-hint m-0">{t.modelsHint(catalog.length)}</p>
            <ModelLimitsEditor
              catalog={catalog}
              drafts={limitDrafts}
              onChange={(id, p) =>
                setLimitDrafts((prev) => {
                  const cur = prev[id];
                  return cur ? { ...prev, [id]: { ...cur, ...p } } : prev;
                })
              }
              t={t}
            />
          </div>

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div className="flex flex-col gap-2">
              <span className="lg-label">{t.proxy}</span>
              <Segmented<ProxyMode>
                ariaLabel={t.proxy}
                value={draft.proxyMode}
                onChange={(proxyMode) => patch({ proxyMode })}
                options={[
                  { value: "inherit", label: t.proxyInherit },
                  { value: "direct", label: t.proxyDirect },
                  { value: "custom", label: t.proxyCustom },
                ]}
              />
              {draft.proxyMode === "custom" && (
                <input
                  className="lg-input lg-num w-full"
                  value={draft.proxyUrl}
                  placeholder="http://127.0.0.1:7890"
                  aria-label={t.proxyCustom}
                  onChange={(ev) => patch({ proxyUrl: ev.target.value })}
                />
              )}
            </div>
            <div className="flex flex-col gap-2">
              <span className="lg-label">{t.optimization}</span>
              <Segmented<OptChoice>
                ariaLabel={t.optimization}
                value={draft.opt}
                onChange={(opt) => patch({ opt })}
                options={[
                  { value: "inherit", label: t.optInherit },
                  { value: "optimized", label: m.providers.optModes.optimized },
                  { value: "passthrough", label: m.providers.optModes.passthrough },
                ]}
              />
            </div>
          </div>

          {isHttp && (
            <div className="flex flex-col gap-2.5">
              <span className="lg-label">{t.capabilities}</span>
              <SwitchRow
                title={t.nativeSearch}
                checked={draft.nativeSearch ?? false}
                onChange={(nativeSearch) => patch({ nativeSearch })}
              />
              <SwitchRow
                title={t.gatewaySearch}
                checked={draft.gatewaySearch}
                onChange={(gatewaySearch) => patch({ gatewaySearch })}
              />
              {draft.driver === "openai_responses" && (
                <SwitchRow
                  title={t.freeform}
                  checked={draft.freeform ?? false}
                  onChange={(freeform) => patch({ freeform })}
                />
              )}
            </div>
          )}

          <SwitchRow title={t.enabled} checked={draft.enabled} onChange={(enabled) => patch({ enabled })} />

          {(validation || error) && (
            <Note tone="err" icon={<CircleAlert />}>
              {error ?? validation}
            </Note>
          )}
          {probe && (
            <Note tone={probe.ok ? "ok" : "err"} icon={probe.ok ? <CircleCheck /> : <CircleAlert />}>
              {probe.ok
                ? m.providers.testOk(Math.round(probe.latency_ms), probe.models_discovered ?? null)
                : `${m.providers.testFail(probe.kind)} — ${probe.error}`}
            </Note>
          )}

          <div className="sticky bottom-0 flex flex-wrap justify-end gap-2 bg-surface pt-2">
            <Button type="button" variant="ghost" onClick={onClose}>
              {t.cancel}
            </Button>
            <Button type="button" disabled={busy || validation !== null} onClick={() => void save(true)}>
              <Play />
              {busy ? t.saving : t.saveAndTest}
            </Button>
            <Button type="submit" variant="primary" disabled={busy || validation !== null}>
              <Save />
              {busy ? t.saving : t.save}
            </Button>
          </div>
        </form>
      )}
    </Modal>
  );
}
