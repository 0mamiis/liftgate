import type * as React from "react";
import type { Tone } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type { ProviderReadiness, ProviderTelemetrySummary } from "@/types/telemetry";
import { credentialOf } from "./model";

export const READINESS_TONE: Record<ProviderReadiness, Tone> = {
  ready: "ok",
  missing_credentials: "warn",
  disabled: "neutral",
  unknown: "neutral",
};

/** A readable name; built-in display names are long, so the id is kept beside them. */
export const titleOf = (p: Pick<ProviderTelemetrySummary, "id" | "display_name">): string => p.display_name || p.id;

/** How an instance signs in, in words. Environment variable names and unknown sources stay verbatim. */
export function CredentialLabel({ source }: { source: string }): React.ReactNode {
  const { m } = useI18n();
  const credential = credentialOf(source);
  if (credential.kind === "env") return <code className="lg-num">{credential.name}</code>;
  if (credential.kind === "other") return <code className="lg-num">{credential.raw}</code>;
  return m.providers.page.credential[credential.kind];
}
