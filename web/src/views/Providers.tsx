import * as React from "react";
import { useEffect, useMemo, useRef, useState } from "react";
import { CircleAlert, CircleCheck, Plus } from "lucide-react";
import { type EditorTarget, ProviderEditor, type RemovalAction } from "@/components/ProviderEditor";
import { ProviderInspector } from "@/components/ProviderInspector";
import { ProviderFlow } from "@/components/ProviderFlow";
import { Button, Card, EmptyState, Note } from "@/components/ui";
import { useGateway } from "@/hooks/gateway";
import { errorMessage } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { providerReadiness, selectedProvider, sortProviders } from "@/lib/provider";

const BUILTIN_IDS: ReadonlySet<string> = new Set([
  "agy",
  "openai",
  "anthropic",
  "gemini",
  "codex-app-server",
  "grok-acp",
]);

type Flash = { tone: "ok" | "err"; text: string; undoTo?: string };

export function ProvidersView({
  selectedId,
  select,
}: {
  selectedId: string | null;
  select: (id: string) => void;
}): React.JSX.Element {
  const { client, snapshot, refresh } = useGateway();
  const { m } = useI18n();
  const t = m.providers;
  const [flash, setFlash] = useState<Flash | null>(null);
  const [busy, setBusy] = useState(false);
  const [editor, setEditor] = useState<EditorTarget | null>(null);
  const flashTimer = useRef<number | null>(null);

  const providers = useMemo(() => sortProviders(snapshot?.providers ?? []), [snapshot?.providers]);
  const active = providers.find((p) => p.active) ?? null;
  const selected = selectedProvider(providers, selectedId);
  const addInstance = async () => {
    if (busy || !selected) return;
    setBusy(true);
    try {
      const result = await client.addDriverInstance(selected.driver);
      await refresh();
      select(result.provider_id);
      showFlash({ tone: "ok", text: t.saved(result.provider_id) });
    } catch (e) {
      showFlash({ tone: "err", text: t.failed(errorMessage(e)) });
    } finally {
      setBusy(false);
    }
  };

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

  const mutate = (action: () => Promise<unknown>, success: string): void => {
    if (busy) return;
    setBusy(true);
    action()
      .then(() => {
        refresh();
        showFlash({ tone: "ok", text: success });
      })
      .catch((err: unknown) => showFlash({ tone: "err", text: t.failed(errorMessage(err)) }))
      .finally(() => setBusy(false));
  };

  const usageByProvider = new Map((snapshot?.usage?.by_provider ?? []).map((u) => [u.provider_id, u]));

  if (!snapshot || providers.length === 0) {
    return (
      <Card>
        <EmptyState title={m.shell.views.providers} hint={t.noProviders} />
      </Card>
    );
  }

  if (!selected) {
    const fallback = active ?? providers[0];
    return <Card>
      <EmptyState title={t.instanceUnavailable(selectedId ?? "")} hint={t.selectExisting} />
      {fallback && <Button onClick={() => select(fallback.id)}>{t.viewInstance(fallback.id)}</Button>}
    </Card>;
  }

  const editing = editor?.kind === "edit" ? providers.find((p) => p.id === editor.id) : undefined;
  const editRemoval: RemovalAction | null =
    editing && !editing.active
      ? {
          kind: BUILTIN_IDS.has(editing.id) ? "reset" : "remove",
          onConfirm: () => {
            const id = editing.id;
            setEditor(null);
            mutate(() => client.removeProvider(id), BUILTIN_IDS.has(id) ? t.resetDone(id) : t.removed(id));
          },
        }
      : null;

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

      <div>
        <div className="mb-2 flex flex-wrap items-center justify-between gap-2 px-0.5">
          <div className="min-w-0">
            <h2 className="m-0 text-[13px] font-semibold text-fg">{t.map}</h2>
            <p className="lg-hint m-0">{t.mapHint}</p>
          </div>
          <Button variant="primary" disabled={busy} onClick={() => setEditor({ kind: "new" })}>
            <Plus />
            {t.addProvider}
          </Button>
        </div>
        <ProviderFlow
          providers={providers}
          tasks={snapshot.active_tasks}
          selected={selected}
          onSelect={select}
          onAdd={() => void addInstance()}
          busy={busy}
        />
        <div className="mt-4">
          <ProviderInspector
            key={selected.id + (selected.launch_revision ?? "")}
            p={selected}
            origin={client.origin}
            busy={busy}
            usage={usageByProvider.get(selected.id)}
            onMakeDefault={() => makeDefault(selected.id, active?.id)}
            onEdit={() => setEditor({ kind: "edit", id: selected.id })}
            onToggle={(enabled) => mutate(() => client.setProviderEnabled(selected.id, enabled), t.saved(selected.id))}
          />
        </div>
      </div>

      <ProviderEditor
        target={editor}
        removal={editRemoval}
        onClose={() => setEditor(null)}
        onSaved={(id) => {
          select(id);
          refresh();
          showFlash({ tone: "ok", text: t.saved(id) });
        }}
      />
    </>
  );
}
