import * as React from "react";
import { RotateCcw } from "lucide-react";
import type { ProviderModelEntry, ProviderProfile } from "@/types/telemetry";

/** Mirrors `liftgate_types::provider::harness_context_limits`. */
const LONG_CONTEXT_THRESHOLD = 1_000_000;
const LONG_CONTEXT_WINDOW = 500_000;
const LONG_CONTEXT_COMPACT = 425_000;

/** Raw cell text per model; an empty cell means "use the default". */
export interface LimitDraft {
  window: string;
  compact: string;
  harnessWindow: string;
  harnessCompact: string;
}

export type LimitDrafts = Record<string, LimitDraft>;

/** Built-in limits per lower-cased model id, from the detail's `default_catalog`. */
export type LimitDefaults = ReadonlyMap<string, ProviderModelEntry>;

export interface LimitsMessages {
  limitsHint: string;
  limitsModel: string;
  limitsPublic: string;
  limitsPublicHint: string;
  limitsHarness: string;
  limitsHarnessHint: string;
  limitsWindow: string;
  limitsCompact: string;
  limitsDefault: string;
  limitsAuto: string;
  limitsCustomModel: string;
  limitsSearch: string;
  limitsEditedCount: (n: number) => string;
  limitsEdited: string;
  limitsReset: string;
  limitsNoMatch: string;
  limitsEmpty: string;
  limitsInvalid: (model: string) => string;
}

/** Derived harness `(window, compact)`; 1M+ public windows default to 500K / 425K. */
export function harnessLimits(
  publicWindow: number,
  publicCompact: number,
  windowOverride?: number | null,
  compactOverride?: number | null,
): [number, number] {
  const wo = windowOverride && windowOverride > 0 ? windowOverride : undefined;
  const longContext = publicWindow >= LONG_CONTEXT_THRESHOLD;
  const window =
    wo !== undefined ? (publicWindow > 0 ? Math.min(wo, publicWindow) : wo) : longContext ? LONG_CONTEXT_WINDOW : publicWindow;
  const defaultCompact =
    wo !== undefined
      ? Math.floor((window * 85) / 100)
      : longContext
        ? LONG_CONTEXT_COMPACT
        : publicCompact > 0
          ? publicCompact
          : Math.floor((window * 85) / 100);
  const compact = Math.min(compactOverride && compactOverride > 0 ? compactOverride : defaultCompact, window);
  return [window, compact];
}

/** Parses `500000`, `500_000`, `500k`, `1m`; empty -> `undefined`, garbage -> `NaN`. */
function parseTokens(raw: string): number | undefined {
  const s = raw.trim().toLowerCase().replace(/[_,\s]/g, "");
  if (!s) return undefined;
  const match = /^(\d+(?:\.\d+)?)([km]?)$/.exec(s);
  if (!match) return Number.NaN;
  const scale = match[2] === "m" ? 1_000_000 : match[2] === "k" ? 1_000 : 1;
  const value = Math.round(Number(match[1]) * scale);
  return Number.isSafeInteger(value) && value > 0 ? value : Number.NaN;
}

/** Short form that parses back to the same number (`1m`, `425k`, `1048576`). */
function exactTokens(n: number | null | undefined): string {
  if (!n) return "";
  if (n % 1_000_000 === 0) return `${n / 1_000_000}m`;
  if (n % 1_000 === 0) return `${n / 1_000}k`;
  return String(n);
}

/** Readable approximation for placeholders (`1m`, `425k`, `1048.6k`). */
function shortTokens(n: number): string {
  if (n % 1_000_000 === 0) return `${n / 1_000_000}m`;
  if (n >= 1_000) return `${Number((n / 1_000).toFixed(1))}k`;
  return String(n);
}

const same = (a: string, b: string): boolean => a.toLowerCase() === b.toLowerCase();

/** Default model limits: the built-in entry, or the stored entry for user-added models. */
function baselineOf(entry: ProviderModelEntry, defaults: LimitDefaults): ProviderModelEntry {
  return defaults.get(entry.id.toLowerCase()) ?? entry;
}

/** Compact limit used when its cell is empty: the default one, or 85% of an edited window. */
function autoCompact(window: number, baseline: ProviderModelEntry): number {
  return window === baseline.context_window_tokens
    ? baseline.auto_compact_token_limit
    : Math.floor((window * 85) / 100);
}

export function limitDraftsFrom(catalog: ProviderModelEntry[], defaults: LimitDefaults): LimitDrafts {
  const out: LimitDrafts = {};
  for (const entry of catalog) {
    const builtin = defaults.get(entry.id.toLowerCase());
    // User-added models have no default to fall back to, so their limits stay visible.
    const window = builtin && entry.context_window_tokens === builtin.context_window_tokens ? "" : exactTokens(entry.context_window_tokens);
    const compact =
      builtin && entry.auto_compact_token_limit === autoCompact(entry.context_window_tokens, builtin)
        ? ""
        : exactTokens(entry.auto_compact_token_limit);
    out[entry.id] = {
      window,
      compact,
      harnessWindow: exactTokens(entry.harness_context_window_tokens),
      harnessCompact: exactTokens(entry.harness_auto_compact_token_limit),
    };
  }
  return out;
}

interface Resolved {
  window: number;
  compact: number;
  harnessWindow?: number;
  harnessCompact?: number;
}

function resolveDraft(entry: ProviderModelEntry, defaults: LimitDefaults, d: LimitDraft): Resolved | null {
  const baseline = baselineOf(entry, defaults);
  const window = parseTokens(d.window) ?? baseline.context_window_tokens;
  if (Number.isNaN(window)) return null;
  const compact = parseTokens(d.compact) ?? autoCompact(window, baseline);
  const harnessWindow = parseTokens(d.harnessWindow);
  const harnessCompact = parseTokens(d.harnessCompact);
  if ([compact, harnessWindow ?? 1, harnessCompact ?? 1].some((v) => Number.isNaN(v))) return null;
  if (compact > window || (harnessWindow !== undefined && harnessWindow > window)) return null;
  const [effectiveHarnessWindow] = harnessLimits(window, compact, harnessWindow);
  if (harnessCompact !== undefined && harnessCompact > effectiveHarnessWindow) return null;
  return { window, compact, harnessWindow, harnessCompact };
}

/** `true` when the row differs from the model's default limits. */
function isEdited(entry: ProviderModelEntry, defaults: LimitDefaults, d: LimitDraft): boolean {
  const r = resolveDraft(entry, defaults, d);
  if (!r) return true;
  const baseline = baselineOf(entry, defaults);
  return (
    r.window !== baseline.context_window_tokens ||
    r.compact !== baseline.auto_compact_token_limit ||
    r.harnessWindow !== undefined ||
    r.harnessCompact !== undefined
  );
}

/** First model whose edited limits are invalid, or `null`. */
export function invalidLimitModel(
  catalog: ProviderModelEntry[],
  defaults: LimitDefaults,
  drafts: LimitDrafts,
): string | null {
  for (const entry of catalog) {
    const d = drafts[entry.id];
    if (d && !resolveDraft(entry, defaults, d)) return entry.id;
  }
  return null;
}

/** Whether an override only touched the limits, so dropping it loses nothing else. */
function onlyLimitsDiffer(a: ProviderModelEntry, b: ProviderModelEntry): boolean {
  return (
    a.display_name === b.display_name &&
    (a.max_output_tokens ?? null) === (b.max_output_tokens ?? null) &&
    (a.supports_reasoning ?? true) === (b.supports_reasoning ?? true) &&
    (a.supports_vision ?? true) === (b.supports_vision ?? true)
  );
}

/**
 * `custom_models` after applying edited limits. Rows back at their default drop the override, so
 * curated catalog updates keep applying; changed rows are written as overrides.
 */
export function applyLimitDrafts(
  base: ProviderProfile,
  catalog: ProviderModelEntry[],
  defaults: LimitDefaults,
  drafts: LimitDrafts,
): ProviderModelEntry[] {
  const custom = [...(base.custom_models ?? [])];
  for (const entry of catalog) {
    const d = drafts[entry.id];
    const r = d ? resolveDraft(entry, defaults, d) : null;
    if (!r) continue;
    const builtin = defaults.get(entry.id.toLowerCase());
    const idx = custom.findIndex((m) => same(m.id, entry.id));
    const existing = idx >= 0 ? custom[idx] : undefined;
    const next: ProviderModelEntry = {
      ...(existing ?? entry),
      context_window_tokens: r.window,
      auto_compact_token_limit: r.compact,
    };
    delete next.harness_context_window_tokens;
    delete next.harness_auto_compact_token_limit;
    if (r.harnessWindow !== undefined) next.harness_context_window_tokens = r.harnessWindow;
    if (r.harnessCompact !== undefined) next.harness_auto_compact_token_limit = r.harnessCompact;
    const atDefault =
      builtin !== undefined &&
      r.window === builtin.context_window_tokens &&
      r.compact === builtin.auto_compact_token_limit &&
      r.harnessWindow === undefined &&
      r.harnessCompact === undefined;
    if (atDefault && builtin) {
      if (existing && onlyLimitsDiffer(existing, builtin)) custom.splice(idx, 1);
      else if (existing) custom[idx] = next;
      continue;
    }
    const changed =
      next.context_window_tokens !== entry.context_window_tokens ||
      next.auto_compact_token_limit !== entry.auto_compact_token_limit ||
      (next.harness_context_window_tokens ?? null) !== (entry.harness_context_window_tokens ?? null) ||
      (next.harness_auto_compact_token_limit ?? null) !== (entry.harness_auto_compact_token_limit ?? null);
    if (existing) custom[idx] = next;
    else if (changed) custom.push(next);
  }
  return custom;
}

const EMPTY_DRAFT: LimitDraft = { window: "", compact: "", harnessWindow: "", harnessCompact: "" };

export function ModelLimitsEditor({
  catalog,
  defaults,
  drafts,
  onChange,
  t,
}: {
  catalog: ProviderModelEntry[];
  defaults: LimitDefaults;
  drafts: LimitDrafts;
  onChange: (id: string, patch: Partial<LimitDraft>) => void;
  t: LimitsMessages;
}): React.JSX.Element {
  const [query, setQuery] = React.useState("");
  const q = query.trim().toLowerCase();
  const rows = q
    ? catalog.filter((entry) => entry.id.toLowerCase().includes(q) || entry.display_name.toLowerCase().includes(q))
    : catalog;
  const editedCount = catalog.filter((entry) => {
    const d = drafts[entry.id];
    return d !== undefined && isEdited(entry, defaults, d);
  }).length;
  const cell = "lg-input lg-num w-full min-w-[64px] px-2 py-1 text-[12px]";
  const group = "px-1 pb-0.5 text-center text-[11px] font-medium text-fg-3";
  const sub = "px-1 text-left text-[11px] font-normal text-fg-4";

  if (catalog.length === 0) return <p className="lg-hint m-0">{t.limitsEmpty}</p>;
  return (
    <div className="flex flex-col gap-2">
      <div className="flex min-h-7 flex-wrap items-center gap-2">
        {catalog.length > 6 && (
          <input
            className="lg-input min-w-0 flex-1 px-2 py-1 text-[12px]"
            value={query}
            placeholder={t.limitsSearch}
            aria-label={t.limitsSearch}
            autoComplete="off"
            onChange={(ev) => setQuery(ev.target.value)}
          />
        )}
        {editedCount > 0 && (
          <span className="lg-num ml-auto text-[12px] text-accent-fg">{t.limitsEditedCount(editedCount)}</span>
        )}
      </div>
      <div className="max-h-[42vh] overflow-auto rounded-lg border border-line">
        <table className="w-full border-separate border-spacing-x-1 border-spacing-y-1 text-[12px]">
          <thead className="sticky top-0 z-10 bg-surface">
            <tr>
              <th rowSpan={2} className="px-1 text-left align-bottom text-[11px] font-medium text-fg-3">
                {t.limitsModel}
              </th>
              <th colSpan={2} className={group} title={t.limitsPublicHint}>
                {t.limitsPublic}
              </th>
              <th colSpan={2} className={group} title={t.limitsHarnessHint}>
                {t.limitsHarness}
              </th>
              <th rowSpan={2} aria-label={t.limitsReset} />
            </tr>
            <tr>
              <th className={sub}>{t.limitsWindow}</th>
              <th className={sub}>{t.limitsCompact}</th>
              <th className={sub}>{t.limitsWindow}</th>
              <th className={sub}>{t.limitsCompact}</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((entry) => {
              const d = drafts[entry.id];
              if (!d) return null;
              const baseline = baselineOf(entry, defaults);
              const builtin = defaults.has(entry.id.toLowerCase());
              const parsedWindow = parseTokens(d.window);
              const window =
                parsedWindow === undefined || Number.isNaN(parsedWindow) ? baseline.context_window_tokens : parsedWindow;
              const parsedCompact = parseTokens(d.compact);
              const compact =
                parsedCompact === undefined || Number.isNaN(parsedCompact) ? autoCompact(window, baseline) : parsedCompact;
              const [autoWindow, autoHarnessCompact] = harnessLimits(
                window,
                compact,
                parseTokens(d.harnessWindow) || undefined,
              );
              const invalid = !resolveDraft(entry, defaults, d);
              const edited = isEdited(entry, defaults, d);
              const placeholders = {
                window: `${t.limitsDefault} ${shortTokens(baseline.context_window_tokens)}`,
                compact: `${t.limitsAuto} ${shortTokens(autoCompact(window, baseline))}`,
                harnessWindow: `${t.limitsAuto} ${shortTokens(autoWindow)}`,
                harnessCompact: `${t.limitsAuto} ${shortTokens(autoHarnessCompact)}`,
              } as const;
              return (
                <tr key={entry.id} className={invalid ? "text-err" : undefined}>
                  <td className="lg-num max-w-[200px] truncate px-1" title={entry.display_name || entry.id}>
                    {edited && (
                      <span className="mr-1 text-accent-fg" title={t.limitsEdited} aria-label={t.limitsEdited}>
                        ●
                      </span>
                    )}
                    {entry.id}
                    {!builtin && defaults.size > 0 && (
                      <span className="ml-1.5 font-sans text-[11px] text-fg-4">{t.limitsCustomModel}</span>
                    )}
                  </td>
                  {(["window", "compact", "harnessWindow", "harnessCompact"] as const).map((key) => (
                    <td key={key}>
                      <input
                        className={cell}
                        value={d[key]}
                        placeholder={placeholders[key]}
                        autoComplete="off"
                        aria-label={`${entry.id} ${key}`}
                        aria-invalid={invalid || undefined}
                        onChange={(ev) => onChange(entry.id, { [key]: ev.target.value } as Partial<LimitDraft>)}
                      />
                    </td>
                  ))}
                  <td className="w-7">
                    {builtin && edited && (
                      <button
                        type="button"
                        className="lg-btn"
                        data-size="sm"
                        data-variant="ghost"
                        data-icon="true"
                        title={t.limitsReset}
                        aria-label={`${t.limitsReset} ${entry.id}`}
                        onClick={() => onChange(entry.id, EMPTY_DRAFT)}
                      >
                        <RotateCcw />
                      </button>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
        {rows.length === 0 && <p className="lg-hint m-0 px-3 py-3 text-center">{t.limitsNoMatch}</p>}
      </div>
      <p className="lg-hint m-0">{t.limitsHint}</p>
    </div>
  );
}
