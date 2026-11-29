import * as React from "react";
import type { ProviderModelEntry, ProviderProfile } from "@/types/telemetry";

/** Mirrors `liftgate_types::provider::harness_context_limits`. */
const LONG_CONTEXT_THRESHOLD = 1_000_000;
const LONG_CONTEXT_WINDOW = 500_000;
const LONG_CONTEXT_COMPACT = 425_000;

export interface LimitDraft {
  window: string;
  compact: string;
  harnessWindow: string;
  harnessCompact: string;
}

export type LimitDrafts = Record<string, LimitDraft>;

export interface LimitsMessages {
  limitsTitle: (n: number) => string;
  limitsHint: string;
  limitsModel: string;
  limitsWindow: string;
  limitsCompact: string;
  limitsHarnessWindow: string;
  limitsHarnessCompact: string;
  limitsAuto: string;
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
  return value > 0 ? value : Number.NaN;
}

function fmtTokens(n: number): string {
  return n >= 1_000 ? `${Math.round(n / 1_000)}k` : String(n);
}

export function limitDraftsFrom(catalog: ProviderModelEntry[]): LimitDrafts {
  const out: LimitDrafts = {};
  for (const entry of catalog) {
    out[entry.id] = {
      window: String(entry.context_window_tokens),
      compact: String(entry.auto_compact_token_limit),
      harnessWindow: entry.harness_context_window_tokens ? String(entry.harness_context_window_tokens) : "",
      harnessCompact: entry.harness_auto_compact_token_limit ? String(entry.harness_auto_compact_token_limit) : "",
    };
  }
  return out;
}

interface Parsed {
  window: number;
  compact: number;
  harnessWindow?: number;
  harnessCompact?: number;
}

function parseDraft(entry: ProviderModelEntry, d: LimitDraft): Parsed | null {
  const window = parseTokens(d.window) ?? entry.context_window_tokens;
  const compact = parseTokens(d.compact) ?? entry.auto_compact_token_limit;
  const harnessWindow = parseTokens(d.harnessWindow);
  const harnessCompact = parseTokens(d.harnessCompact);
  const bad = [window, compact, harnessWindow ?? 1, harnessCompact ?? 1].some((v) => Number.isNaN(v));
  if (bad || compact > window) return null;
  return { window, compact, harnessWindow, harnessCompact };
}

/** First model whose edited limits are invalid, or `null`. */
export function invalidLimitModel(catalog: ProviderModelEntry[], drafts: LimitDrafts): string | null {
  for (const entry of catalog) {
    const d = drafts[entry.id];
    if (d && !parseDraft(entry, d)) return entry.id;
  }
  return null;
}

/**
 * `custom_models` after applying edited limits: models whose limits changed (or that were already
 * custom) are written as overrides; untouched catalog models stay out so curated updates still apply.
 */
export function applyLimitDrafts(
  base: ProviderProfile,
  catalog: ProviderModelEntry[],
  drafts: LimitDrafts,
): ProviderModelEntry[] {
  const same = (a: string, b: string): boolean => a.toLowerCase() === b.toLowerCase();
  const custom = [...(base.custom_models ?? [])];
  for (const entry of catalog) {
    const d = drafts[entry.id];
    const parsed = d ? parseDraft(entry, d) : null;
    if (!parsed) continue;
    const next: ProviderModelEntry = {
      ...entry,
      context_window_tokens: parsed.window,
      auto_compact_token_limit: parsed.compact,
    };
    delete next.harness_context_window_tokens;
    delete next.harness_auto_compact_token_limit;
    if (parsed.harnessWindow !== undefined) next.harness_context_window_tokens = parsed.harnessWindow;
    if (parsed.harnessCompact !== undefined) next.harness_auto_compact_token_limit = parsed.harnessCompact;
    const changed =
      next.context_window_tokens !== entry.context_window_tokens ||
      next.auto_compact_token_limit !== entry.auto_compact_token_limit ||
      (next.harness_context_window_tokens ?? null) !== (entry.harness_context_window_tokens ?? null) ||
      (next.harness_auto_compact_token_limit ?? null) !== (entry.harness_auto_compact_token_limit ?? null);
    const idx = custom.findIndex((m) => same(m.id, entry.id));
    if (idx >= 0) custom[idx] = next;
    else if (changed) custom.push(next);
  }
  return custom;
}

export function ModelLimitsEditor({
  catalog,
  drafts,
  onChange,
  t,
}: {
  catalog: ProviderModelEntry[];
  drafts: LimitDrafts;
  onChange: (id: string, patch: Partial<LimitDraft>) => void;
  t: LimitsMessages;
}): React.JSX.Element | null {
  if (catalog.length === 0) return null;
  const cell = "lg-input lg-num w-full min-w-[76px] px-2 py-1 text-[12px]";
  return (
    <details className="flex flex-col gap-2">
      <summary className="lg-label cursor-pointer select-none">{t.limitsTitle(catalog.length)}</summary>
      <p className="lg-hint m-0 mt-2">{t.limitsHint}</p>
      <div className="mt-2 max-h-72 overflow-auto">
        <table className="w-full border-separate border-spacing-x-1 border-spacing-y-1 text-[12px]">
          <thead className="text-left text-fg-3">
            <tr>
              <th className="font-medium">{t.limitsModel}</th>
              <th className="font-medium">{t.limitsWindow}</th>
              <th className="font-medium">{t.limitsCompact}</th>
              <th className="font-medium">{t.limitsHarnessWindow}</th>
              <th className="font-medium">{t.limitsHarnessCompact}</th>
            </tr>
          </thead>
          <tbody>
            {catalog.map((entry) => {
              const d = drafts[entry.id];
              if (!d) return null;
              const window = parseTokens(d.window) ?? entry.context_window_tokens;
              const compact = parseTokens(d.compact) ?? entry.auto_compact_token_limit;
              const [autoWindow, autoCompact] = harnessLimits(
                Number.isNaN(window) ? entry.context_window_tokens : window,
                Number.isNaN(compact) ? entry.auto_compact_token_limit : compact,
                parseTokens(d.harnessWindow) || undefined,
              );
              const invalid = !parseDraft(entry, d);
              return (
                <tr key={entry.id} className={invalid ? "text-err" : undefined}>
                  <td className="lg-num max-w-[180px] truncate" title={entry.display_name}>
                    {entry.id}
                  </td>
                  {(
                    [
                      ["window", undefined],
                      ["compact", undefined],
                      ["harnessWindow", `${t.limitsAuto} ${fmtTokens(autoWindow)}`],
                      ["harnessCompact", `${t.limitsAuto} ${fmtTokens(autoCompact)}`],
                    ] as const
                  ).map(([key, placeholder]) => (
                    <td key={key}>
                      <input
                        className={cell}
                        value={d[key]}
                        placeholder={placeholder}
                        inputMode="numeric"
                        autoComplete="off"
                        aria-label={`${entry.id} ${key}`}
                        onChange={(ev) => onChange(entry.id, { [key]: ev.target.value } as Partial<LimitDraft>)}
                      />
                    </td>
                  ))}
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
    </details>
  );
}
