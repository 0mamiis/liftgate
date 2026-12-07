import type * as React from "react";
import { useEffect, useMemo, useState } from "react";
import { Plus, Trash2, X } from "lucide-react";
import { Note, Select } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import {
  groupFromModel,
  groupShares,
  modelsByInstance,
  normalizeGroup,
  type RoutingApi,
  sharedModels,
  validGroupName,
} from "@/lib/routing";
import type { GraphCatalog, InstanceView, ModelGroup, Op, RouteGraph } from "@/types/routing";
import type { Draft } from "./draft";

/** The group being edited: its name now, the name it was saved under (`null`: new), its members. */
interface Editing {
  name: string;
  original: string | null;
  group: ModelGroup;
}

/**
 * The graph's model groups: several instances' models offered as one model, shared out by
 * weight. Edits go into the draft like every other routing change.
 */
export function ModelGroups({
  api,
  graph,
  draft,
  instances,
}: {
  api: RoutingApi;
  graph: RouteGraph;
  draft: Draft;
  instances: readonly InstanceView[];
}): React.JSX.Element {
  const { m } = useI18n();
  const t = m.routing.modelGroups;
  const [catalog, setCatalog] = useState<GraphCatalog | null>(null);
  const [editing, setEditing] = useState<Editing | null>(null);
  const [error, setError] = useState<string | null>(null);
  const groups = graph.model_groups ?? {};
  const names = Object.keys(groups).sort();

  useEffect(() => {
    let cancelled = false;
    api.catalog(graph.id).then(
      (c) => !cancelled && setCatalog(c),
      () => !cancelled && setCatalog(null),
    );
    return () => {
      cancelled = true;
    };
  }, [api, graph.id, graph.revision]);

  const models = useMemo(() => (catalog ? modelsByInstance(catalog) : {}), [catalog]);
  const shared = useMemo(() => (catalog ? sharedModels(catalog).filter((id) => !(id in groups)) : []), [catalog, groups]);
  const label = (id: string): string => instances.find((i) => i.id === id)?.display_name || id;
  const instanceOptions = instances.map((i) => ({ value: i.id, label: i.display_name ? `${i.display_name} (${i.id})` : i.id }));

  const startFrom = (model: string): void => {
    if (!catalog || !model) return;
    setError(null);
    setEditing({ name: model, original: null, group: groupFromModel(catalog, model) });
  };

  const save = async (): Promise<void> => {
    if (!editing) return;
    const name = editing.name.trim();
    if (!validGroupName(name)) {
      setError(t.badName);
      return;
    }
    const group = normalizeGroup(name, editing.group);
    if (group.members.length === 0) {
      setError(t.noMembers);
      return;
    }
    const ops: Op[] = [];
    if (editing.original !== null && editing.original !== name) {
      ops.push({ op: "remove_model_group", route: graph.id, name: editing.original });
    }
    ops.push({ op: "set_model_group", route: graph.id, name, group });
    if (await draft.edit(ops)) setEditing(null);
  };

  const update = (patch: (group: ModelGroup) => ModelGroup): void =>
    setEditing((e) => (e ? { ...e, group: patch(e.group) } : e));

  return (
    <div className="flex flex-col gap-2 border-t border-line pt-3">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div>
          <h3 className="lg-section-title m-0">{t.title}</h3>
          <p className="m-0 mt-1 max-w-[72ch] text-[12px] text-fg-3">{t.hint}</p>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          {shared.length > 0 && (
            <Select
              value=""
              onChange={startFrom}
              ariaLabel={t.fromShared}
              options={[{ value: "", label: t.fromShared }, ...shared.map((id) => ({ value: id, label: id }))]}
            />
          )}
          <button
            type="button"
            className="lg-btn"
            data-size="sm"
            onClick={() => (setError(null), setEditing({ name: "", original: null, group: { members: [{ instance: instances[0]?.id ?? "", weight: 1 }] } }))}
          >
            <Plus aria-hidden="true" /> {t.add}
          </button>
        </div>
      </div>
      {names.length === 0 && !editing && <p className="m-0 text-[12.5px] text-fg-3">{t.empty}</p>}
      {names.length > 0 && (
        <ul className="m-0 flex list-none flex-col gap-1.5 p-0">
          {names.map((name) => {
            const group = groups[name] ?? { members: [] };
            const shares = groupShares(group);
            return (
              <li key={name} className="flex flex-wrap items-center gap-2 text-[12.5px]">
                <span className="lg-num font-medium text-fg">{name}</span>
                {group.label && <span className="text-fg-2">{group.label}</span>}
                <span className="min-w-0 flex-1 truncate text-fg-3">
                  {group.members
                    .map((member, i) => `${label(member.instance)}${member.model ? ` (${member.model})` : ""} ${shares[i] ?? 0}%`)
                    .join(" · ")}
                </span>
                <button
                  type="button"
                  className="lg-btn"
                  data-size="sm"
                  onClick={() => (setError(null), setEditing({ name, original: name, group: structuredClone(group) }))}
                >
                  {t.edit}
                </button>
                <button
                  type="button"
                  className="lg-btn"
                  data-size="sm"
                  data-variant="ghost"
                  data-icon="true"
                  title={t.remove}
                  onClick={() => void draft.edit([{ op: "remove_model_group", route: graph.id, name }])}
                >
                  <Trash2 aria-hidden="true" />
                </button>
              </li>
            );
          })}
        </ul>
      )}
      {editing && (
        <div className="flex flex-col gap-2 rounded-xl border border-line bg-surface px-3 py-3">
          <div className="grid gap-2 sm:grid-cols-2">
            <label className="flex flex-col gap-1">
              <span className="lg-label">{t.name}</span>
              <input
                className="lg-input lg-num"
                value={editing.name}
                placeholder="claude-opus-5-5"
                onChange={(e) => setEditing({ ...editing, name: e.target.value })}
              />
              <span className="lg-hint">{t.nameHint}</span>
            </label>
            <label className="flex flex-col gap-1">
              <span className="lg-label">{t.label}</span>
              <input
                className="lg-input"
                value={editing.group.label ?? ""}
                onChange={(e) => update((g) => ({ ...g, label: e.target.value }))}
              />
              <span className="lg-hint">{t.labelHint}</span>
            </label>
          </div>
          <div className="lg-table-wrap">
            <table className="lg-table">
              <thead>
                <tr>
                  <th>{t.instance}</th>
                  <th>{t.model}</th>
                  <th>{t.weight}</th>
                  <th>{t.share}</th>
                  <th aria-label={t.remove} />
                </tr>
              </thead>
              <tbody>
                {editing.group.members.map((member, i) => {
                  const shares = groupShares(editing.group);
                  const list = `lg-group-models-${i}`;
                  return (
                    <tr key={i}>
                      <td>
                        <Select
                          value={member.instance}
                          onChange={(v) =>
                            update((g) => ({ ...g, members: g.members.map((x, j) => (j === i ? { ...x, instance: v } : x)) }))
                          }
                          ariaLabel={t.instance}
                          options={instanceOptions}
                        />
                      </td>
                      <td>
                        <input
                          className="lg-input lg-num w-full min-w-40"
                          list={list}
                          value={member.model ?? ""}
                          placeholder={editing.name || t.modelPlaceholder}
                          onChange={(e) =>
                            update((g) => ({
                              ...g,
                              members: g.members.map((x, j) => (j === i ? { ...x, model: e.target.value } : x)),
                            }))
                          }
                        />
                        <datalist id={list}>
                          {(models[member.instance] ?? []).map((id) => (
                            <option key={id} value={id} />
                          ))}
                        </datalist>
                      </td>
                      <td>
                        <input
                          className="lg-input lg-num w-20"
                          type="number"
                          min={0}
                          value={member.weight ?? 1}
                          onChange={(e) =>
                            update((g) => ({
                              ...g,
                              members: g.members.map((x, j) => (j === i ? { ...x, weight: Math.max(0, Number(e.target.value) || 0) } : x)),
                            }))
                          }
                        />
                      </td>
                      <td className="lg-num text-fg-3">{shares[i] ?? 0}%</td>
                      <td>
                        <button
                          type="button"
                          className="lg-btn"
                          data-size="sm"
                          data-variant="ghost"
                          data-icon="true"
                          title={t.removeMember}
                          onClick={() => update((g) => ({ ...g, members: g.members.filter((_, j) => j !== i) }))}
                        >
                          <X aria-hidden="true" />
                        </button>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
          {error && <Note tone="err">{error}</Note>}
          {draft.error && <Note tone="err">{draft.error}</Note>}
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              className="lg-btn"
              data-size="sm"
              onClick={() =>
                update((g) => ({
                  ...g,
                  members: [...g.members, { instance: instances.find((x) => !g.members.some((y) => y.instance === x.id))?.id ?? "", weight: 1 }],
                }))
              }
            >
              <Plus aria-hidden="true" /> {t.addMember}
            </button>
            <span className="flex-1" />
            <button type="button" className="lg-btn" data-size="sm" data-variant="ghost" onClick={() => setEditing(null)}>
              {m.common.cancel}
            </button>
            <button type="button" className="lg-btn" data-size="sm" data-variant="primary" disabled={draft.busy} onClick={() => void save()}>
              {t.save}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
