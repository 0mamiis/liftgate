import type { ProviderReadiness, ProviderTelemetrySummary } from "@/types/telemetry";

export interface ProviderMeta {
  id: string;
  label: string;
  short: string;
  color: string;
}

const KNOWN_PROVIDERS: Readonly<Record<string, ProviderMeta>> = {
  agy: { id: "agy", label: "Antigravity (agy)", short: "agy", color: "#06b6d4" },
  openai: { id: "openai", label: "OpenAI Platform", short: "openai", color: "#10b981" },
  anthropic: { id: "anthropic", label: "Anthropic Platform", short: "anthropic", color: "#d97706" },
  gemini: { id: "gemini", label: "Google Gemini API", short: "gemini", color: "#3b82f6" },
  "codex-app-server": { id: "codex-app-server", label: "Codex App-Server", short: "codex", color: "#14b8a6" },
  "grok-acp": { id: "grok-acp", label: "Grok ACP", short: "grok", color: "#8b5cf6" },
};

const PROVIDER_ORDER = ["agy", "openai", "anthropic", "gemini", "codex-app-server", "grok-acp"];

/** Fallback swatches for custom providers, picked deterministically from the id. */
const CUSTOM_COLORS = ["#64748b", "#e11d48", "#0ea5e9", "#a855f7", "#84cc16", "#f97316"];

function hashIndex(id: string, modulo: number): number {
  let h = 0;
  for (let i = 0; i < id.length; i += 1) h = (h * 31 + id.charCodeAt(i)) >>> 0;
  return h % modulo;
}

export function providerMeta(id: string | null | undefined): ProviderMeta {
  const clean = (id ?? "agy").trim().toLowerCase() || "agy";
  const known = KNOWN_PROVIDERS[clean];
  if (known) return known;
  return {
    id: clean,
    label: clean,
    short: clean,
    color: CUSTOM_COLORS[hashIndex(clean, CUSTOM_COLORS.length)] ?? "#64748b",
  };
}

export function sortProviderIds(ids: readonly string[]): string[] {
  return [...ids].sort((a, b) => {
    const ia = PROVIDER_ORDER.indexOf(a);
    const ib = PROVIDER_ORDER.indexOf(b);
    if (ia !== -1 && ib !== -1) return ia - ib;
    if (ia !== -1) return -1;
    if (ib !== -1) return 1;
    return a.localeCompare(b);
  });
}

/** Readiness reported by the gateway, derived for gateways that predate the `status` field. */
export function providerReadiness(p: ProviderTelemetrySummary): ProviderReadiness {
  if (p.status) return p.status;
  if (!p.enabled) return "disabled";
  return p.auth_configured ? "ready" : "missing_credentials";
}

export function isStatefulProvider(p: ProviderTelemetrySummary): boolean {
  return p.family === "stateful_session";
}
