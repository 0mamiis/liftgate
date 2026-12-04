import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { selectedProvider, providerLoginCommand } from "../src/lib/provider";
import { ProviderFlow } from "../src/components/ProviderFlow";
import { I18nProvider } from "../src/lib/i18n";

const agy = { id: "agy", driver: "agy_acp", active: true, enabled: true };
const work = { ...agy, id: "agy-work", active: false };
const other = { ...work, id: "openai-work", driver: "openai_responses" };
function flow(tasks: { provider_id?: string }[], busy = false) {
  return renderToStaticMarkup(
    <I18nProvider><ProviderFlow providers={[agy, work, other]} selected={work} tasks={tasks}
      onSelect={() => {}} onAdd={() => {}} busy={busy}/></I18nProvider>
  );
}

test("only attributed requests in the selected driver animate its gateway and instance edges", () => {
  expect(flow([{}, { provider_id: other.id }])).not.toContain('data-live="true"');
  const html = flow([{ provider_id: work.id }, { provider_id: work.id }]);
  expect(html.match(/data-live="true"/g)?.length).toBe(2);
  expect(html).toContain("2 requests");
  expect(html).not.toContain(other.id);
});

test("selecting a sibling leaves the default badge on the original and offers one add action", () => {
  const html = flow([], true);
  expect(html).toMatch(/aria-pressed="false"[^>]*>.*?<strong>agy<\/strong>.*?Default/);
  expect(html).toMatch(/aria-pressed="true"[^>]*>[^]*?<strong>agy-work<\/strong>/);
  expect(html).toMatch(/flow-instance flow-add" disabled/);
});

test("a stale instance link cannot select the default login", () => {
  expect(selectedProvider([agy, work], null)).toBe(agy);
  expect(selectedProvider([agy, work], work.id)).toBe(work);
  expect(selectedProvider([agy], work.id)).toBeUndefined();
});

test("Codex key-based profiles are not prompted to clear their key by switching to CLI auth", () => {
  const p = { id: "codex-work", driver: "codex_app_server" };
  for (const auth_source of ["stored:vault", "env:OPENAI_API_KEY"]) {
    expect(providerLoginCommand({ ...p, auth_source })).toBe("lg provider login codex-work");
  }
  expect(providerLoginCommand({ ...p, auth_source: "cli/none" })).toBe("lg provider login codex-work --cli");
});
