import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { Activity, Settings2, Timer, RotateCcw } from "lucide-react";
import { useGateway } from "@/hooks/gateway";
import { useI18n } from "@/lib/i18n";
import { errorMessage } from "@/lib/api";
import type { SchedulerReport, Edit, Policy, Details } from "@/types/scheduler";

import {
  eventStatus,
  markReplaced,
  nextCheck,
} from "@/components/wheel/status";
import { location, pathLabel } from "@/components/wheel/model";
const Wheel3D = lazy(() =>
  import("@/components/wheel/Wheel3D").then((m) => ({ default: m.Wheel3D })),
);

const terms: Record<string, [string, string]> = {
  "auto-update": ["自动升级", "Auto-update"],
  retry: ["重试入轮", "Retry scheduled"],
  disabled: ["跳过 · 未启用任何升级目标", "Skipped · no enabled targets"],
  deferred_busy: ["暂缓 · 未满足空闲条件", "Deferred · idle gate closed"],
  updated: ["已实际升级", "Upgrade applied"],
  firstCheck: ["首次空闲检查", "First idle check"],
  regularCheck: ["常规空闲检查", "Regular idle check"],
  provisionalCheck: ["预排常规检查", "Planned check"],
  replacedCheck: [
    "常规检查 · 已被重试替换",
    "Planned check · replaced by retry",
  ],
  busyRetry: ["忙碌重试", "Busy retry"],
  retryReplaces: [
    "忙碌重试入轮 · 替换常规检查",
    "Busy retry replaces planned check",
  ],
  idleCheck: ["开始空闲检查", "Idle check started"],
  checkQueued: ["检查到期 · 排队", "Check due · queued"],
  checking: ["检查空闲条件", "Checking idle gate"],
  targetCheck: ["处理升级目标", "Processing target"],
  up_to_date: ["已是最新版", "Up to date"],
  available: ["发现新版本", "Update available"],
  installer_required: [
    "跳过 · 需用安装程序升级",
    "Skipped · installer required",
  ],
  unsupported_platform: ["跳过 · 平台不支持", "Skipped · unsupported platform"],
  update_skipped: ["已跳过", "Skipped"],
  ledger_failed: ["结果写入失败", "Could not save result"],
  handoff_failed: ["重启交接失败", "Restart handoff failed"],
  cascade: ["跨层下移 · 仅换槽，不执行任务", "Cascade · bucket change only"],
  quota: ["额度刷新", "Quota refresh"],
  "session-cleanup": ["空闲会话清理", "Idle session cleanup"],
  added: ["注册", "Added"],
  removed: ["移除", "Removed"],
  scheduled: ["入轮", "Scheduled"],
  paused: ["暂停", "Paused"],
  queued: ["排队", "Queued"],
  running: ["执行中", "Running"],
  skipped: ["合并重复触发", "Coalesced"],
  cancelled: ["取消", "Cancelled"],
  configured: ["配置更新", "Configured"],
  ok: ["成功", "Succeeded"],
  shared: ["复用结果", "Shared result"],
  missing: ["CLI 未安装", "CLI missing"],
  timeout: ["超时", "Timeout"],
  signed_out: ["未登录", "Signed out"],
  unsupported: ["不支持", "Unsupported"],
  failed: ["失败", "Failed"],
};
const accent = "#0891b2";
const slotColor = (group: string) =>
  group === "quota" ? accent : group === "auto-update" ? "#d97706" : "#a78bfa";
const bad = (status: string | null) =>
  !!status &&
  [
    "ledger_failed",
    "handoff_failed",
    "missing",
    "timeout",
    "signed_out",
    "unsupported",
    "failed",
  ].includes(status);
const card = "rounded-2xl border border-line bg-surface p-4 min-w-0";
const button =
  "inline-flex items-center justify-center gap-2 rounded-lg border border-line-strong px-3 py-1.5 text-sm hover:bg-line disabled:opacity-50";
const input =
  "mt-1 block w-full rounded-lg border border-line-strong bg-surface px-3 py-2 text-fg";
type Draft = Exclude<Edit, { type: "reset" }>;
type Sample = { report: SchedulerReport; received: number; base: number };

export function SchedulerView() {
  const { client, snapshot } = useGateway();
  const { locale } = useI18n();
  const formatter = useMemo(
    () =>
      new Intl.DateTimeFormat(locale, { timeStyle: "medium", hour12: false }),
    [locale],
  );
  const t = (zh: string, en: string) => (locale === "zh" ? zh : en);
  const label = useCallback(
    (key: string) => terms[key]?.[locale === "zh" ? 0 : 1] ?? key,
    [locale],
  );
  const [sample, setSample] = useState<Sample | null>(null);
  const [error, setError] = useState("");
  const [draft, setDraft] = useState<Draft | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState("");
  const base = sample?.base ?? 0;
  const timeOf = useCallback(
    (ms: number) =>
      Math.abs(base + ms) <= 8.64e15 ? formatter.format(base + ms) : "—",
    [formatter, base],
  );
  const [three, setThree] = useState(false);
  const [focus, setFocus] = useState("");
  const [clock, setClock] = useState(0);
  const serial = useRef(0);
  const dialog = useRef<HTMLDialogElement>(null);
  function publish(report: SchedulerReport) {
    const received = performance.now();
    setSample({
      report: {
        ...report,
        wheel: { ...report.wheel, events: markReplaced(report.wheel.events) },
      },
      received,
      base: Date.now() - report.now,
    });
    setClock(received);
    setError("");
  }
  useEffect(() => {
    setSample(null);
    setDraft(null);
    setSaving(false);
    setFocus("");
    let pending = false;
    async function poll() {
      if (document.hidden || pending) return;
      pending = true;
      const version = serial.current;
      try {
        const r = await client.scheduler();
        if (version === serial.current) publish(r);
      } catch (e) {
        if (version === serial.current) setError(errorMessage(e));
      } finally {
        pending = false;
      }
    }
    void poll();
    const timer = window.setInterval(poll, 2500);
    const animation = window.setInterval(() => {
      if (!document.hidden) setClock(performance.now());
    }, 250);
    document.addEventListener("visibilitychange", poll);
    return () => {
      serial.current++;
      clearInterval(timer);
      clearInterval(animation);
      document.removeEventListener("visibilitychange", poll);
    };
  }, [client]);
  function open(d: Draft) {
    setSaveError("");
    setDraft(d);
    dialog.current?.showModal();
  }
  async function save(edit: Edit) {
    setSaving(true);
    const version = ++serial.current;
    try {
      const r = await client.scheduler(edit);
      if (version !== serial.current) return;
      publish(r);
      dialog.current?.close();
    } catch (e) {
      if (version === serial.current) setSaveError(errorMessage(e));
    } finally {
      if (version === serial.current) {
        serial.current++;
        setSaving(false);
      }
    }
  }
  if (!sample)
    return (
      <div className="lg-page">
        {error || t("正在连接调度台…", "Connecting to scheduler…")}
      </div>
    );
  const { wheel, now, invalid, warmup } = sample.report;
  const { config, jobs, events, cursor } = wheel;
  const { tick_ms, slots, concurrency } = config;
  const time =
    now + (error ? 0 : Math.min(Math.max(clock - sample.received, 0), 3500));
  const tick = Math.max(cursor, time / tick_ms);
  const slot = (due: number) => Math.round(due / tick_ms) % slots;
  const rows = Object.entries(jobs).sort(
    (a, b) => (a[1].due ?? Infinity) - (b[1].due ?? Infinity),
  );
  const countdown = (ms: number) =>
    Math.max(0, Math.ceil((ms - time) / 1000)) + "s";
  const selected = jobs[focus] ?? rows[0]?.[1];
  const timing = (p: Policy) => p.period_secs + "s + 0–" + p.jitter_secs + "s";
  const update = snapshot?.auto_update;
  const stats = sample.report.updates;
  const reason = (raw: string) => {
    if (locale !== "zh") return raw;
    return raw
      .replace("active HTTP turn(s) in flight", "个 HTTP 请求正在执行")
      .replace("active ACP session stream", "ACP 会话正在传输")
      .replace("active / ", "个活跃会话 / ")
      .replace("suspended session(s)", "个挂起会话")
      .replace("session quiet cooldown (", "静默冷却还剩 ")
      .replace("s left)", " 秒")
      .replace("open CLI session", "CLI 会话未关闭")
      .replace("open desktop GUI session", "桌面会话未关闭");
  };
  const details = (d?: Details | null) =>
    d && (d.reason || d.targets.length > 0) ? (
      <span className="block basis-full break-words text-xs text-fg-3">
        {[
          ...(d.reason ? [reason(d.reason)] : []),
          ...d.targets.map(([name, code]) => name + " · " + label(code)),
        ].join(" / ")}
      </span>
    ) : null;
  const occupied = new Map<number, typeof rows>();
  for (const row of rows) {
    const due = row[1].due;
    if (due !== null) {
      const n = slot(due);
      const list = occupied.get(n) ?? [];
      list.push(row);
      occupied.set(n, list);
    }
  }
  return (
    <main className="lg-page space-y-4">
      <header className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold">
            {t("后台调度", "Scheduler")}
          </h1>
          <p className="text-sm text-fg-3">
            {t(
              "网关持续运行。每次到期都会重新抽取延迟并安排下一次执行。",
              "The gateway draws a new delay and schedules the next run at each expiry.",
            )}
          </p>
        </div>
        <button
          disabled={invalid || sample.report.demo}
          className={button}
          onClick={() => open({ type: "wheel", tick_ms, slots, concurrency })}
        >
          <Settings2 size={16} />
          {t("时间轮设置", "Wheel settings")}
        </button>
      </header>
      {error && (
        <p role="alert">
          {t("连接中断，显示上次状态", "Disconnected, showing last snapshot")} ·{" "}
          {error}
        </p>
      )}
      {sample.report.demo && (
        <p className="text-sm text-fg-3">
          {t("演示数据 · 设置只读", "Simulated events · read-only settings")}
        </p>
      )}
      {invalid && (
        <p role="alert">
          {t(
            "请修复 scheduler.json 并重启网关。自动升级、额度预热和设置已停用。",
            "Repair scheduler.json and restart. Upgrades, warming and edits are disabled.",
          )}
        </p>
      )}
      {!warmup && <p>LIFTGATE_QUOTA_WARMUP=0</p>}
      <div
        role="group"
        aria-label={t("时间轮视图", "Wheel view")}
        className="inline-flex w-fit gap-1 rounded-xl border border-line bg-surface p-1"
      >
        {[false, true].map((mode) => (
          <button
            key={String(mode)}
            aria-pressed={mode === three}
            onClick={() => setThree(mode)}
            className={
              "rounded-lg px-4 py-1.5 text-sm " +
              (mode === three ? "bg-line font-semibold" : "text-fg-3")
            }
          >
            {mode ? t("3D 分层", "3D layers") : t("简单轮盘", "Simple dial")}
          </button>
        ))}
      </div>
      {three &&
        (wheel.levels === undefined ? (
          <p>
            {t(
              "请升级网关以查看真实槽位。",
              "Update the gateway for physical bucket data.",
            )}
          </p>
        ) : (
          <Suspense fallback={<p>{t("正在加载视图…", "Loading view…")}</p>}>
            <Wheel3D
              key={wheel.geometry_seq ?? 0}
              wheel={wheel}
              focus={focus}
              setFocus={setFocus}
              name={label}
              timeOf={timeOf}
            />
          </Suspense>
        ))}
      <div
        className={
          three
            ? "grid gap-4"
            : "grid gap-4 lg:grid-cols-[minmax(280px,1fr)_minmax(0,2fr)]"
        }
      >
        {!three && (
          <section className={card}>
            <div className="flex justify-between text-sm">
              <strong>{t("时间轮", "Timing wheel")}</strong>
              <span>
                {slots} × {tick_ms} ms
              </span>
            </div>
            <svg
              viewBox="-155 -155 310 310"
              role="img"
              aria-label={t("时间轮槽位", "Timer slots")}
              className="mx-auto w-full max-w-[340px]"
            >
              <circle
                r="116"
                fill="none"
                stroke="var(--lg-line)"
                strokeWidth="16"
              />
              {Array.from({ length: slots }, (_, n) => {
                const list = occupied.get(n);
                const group =
                  list?.find(([id]) => id === focus)?.[1].group ??
                  list?.[0]?.[1].group;
                return (
                  <g key={n} transform={"rotate(" + (360 * n) / slots + ")"}>
                    <line
                      x1="0"
                      x2="0"
                      y1="-124"
                      y2={n % (slots / 8) === 0 ? -104 : -114}
                      stroke="var(--lg-fg-4)"
                    />
                    {group && (
                      <circle
                        cy="-116"
                        r={
                          selected?.due != null && slot(selected.due) === n
                            ? 7
                            : 4
                        }
                        fill={slotColor(group)}
                        stroke="var(--lg-surface)"
                        strokeWidth="2"
                      >
                        <title>{list?.map(([id]) => id).join(", ")}</title>
                      </circle>
                    )}
                  </g>
                );
              })}
              {selected?.due != null && (
                <circle
                  r="91"
                  pathLength="100"
                  transform="rotate(-90)"
                  fill="none"
                  stroke={slotColor(selected.group)}
                  strokeWidth="3"
                  strokeLinecap="round"
                  strokeDasharray={
                    Math.max(
                      0,
                      Math.min(
                        100,
                        (selected.due - time) /
                          (Math.max(
                            1,
                            (selected.delay_secs ??
                              selected.policy.period_secs) + selected.jitter,
                          ) *
                            10),
                      ),
                    ) + " 100"
                  }
                />
              )}
              <g
                key={tick_ms + "-" + slots}
                style={{
                  transform: "rotate(" + (tick * 360) / slots + "deg)",
                  transformOrigin: "0 0",
                  transformBox: "view-box",
                }}
                className="motion-safe:transition-transform motion-safe:duration-250 motion-safe:ease-linear"
              >
                <path d="M -6 -138 L 6 -138 L 0 -127 Z" fill="currentColor" />
              </g>
              <text
                textAnchor="middle"
                y="-29"
                fill="currentColor"
                fontSize="12"
              >
                {selected?.group === "auto-update"
                  ? label(nextCheck(selected))
                  : selected
                    ? label(selected.group)
                    : t("下次触发", "Next expiry")}
              </text>
              <text
                textAnchor="middle"
                y="10"
                fill="currentColor"
                fontSize="32"
                className="font-semibold tabular-nums"
              >
                {selected?.due != null ? countdown(selected.due) : "—"}
              </text>
              <text
                textAnchor="middle"
                y="39"
                fill="var(--lg-fg-3)"
                fontSize="13"
              >
                {t("当前槽", "Cursor")} #{Math.floor(tick) % slots}
              </text>
            </svg>
            <div className="text-center text-xs text-fg-3">
              {t("每圈", "Revolution")} {(slots * tick_ms) / 1000}s ·{" "}
              {t(
                "同一槽可容纳不同圈的任务",
                "A slot may hold several revolutions",
              )}
            </div>
            <div className="mt-4 flex flex-wrap justify-around gap-2 border-t border-line pt-3 text-sm">
              <span>
                {label("running")}{" "}
                {rows.filter(([, j]) => j.running !== null).length}/
                {concurrency}
              </span>
              <span>
                {label("queued")} {rows.filter(([, j]) => j.queued).length}
              </span>
              <span>
                {label("paused")}{" "}
                {rows.filter(([, j]) => !j.policy.enabled).length}
              </span>
            </div>
          </section>
        )}
        <section className={card}>
          <h2 className="font-semibold">
            {t("任务", "Tasks")} · {rows.length}
          </h2>
          <div className="my-3 flex flex-wrap gap-2">
            {Object.entries(config.defaults)
              .filter(([id]) => id !== "auto-update")
              .map(([id, policy]) => (
                <button
                  key={id}
                  disabled={invalid || sample.report.demo}
                  className={button}
                  onClick={() => open({ type: "group", id, policy })}
                >
                  {label(id)} · {t("默认", "Default")}{" "}
                  {policy.enabled ? timing(policy) : label("paused")}
                </button>
              ))}
          </div>
          <div className="max-h-[360px] overflow-auto">
            {rows.map(([id, j]) => (
              <div
                key={id}
                className="flex items-center gap-2 border-t border-line py-3"
              >
                <button
                  aria-pressed={focus === id}
                  onClick={() => setFocus(focus === id ? "" : id)}
                  className={
                    "min-w-0 flex-1 rounded-lg p-1 text-left " +
                    (focus === id ? "bg-line" : "")
                  }
                >
                  <div className="flex flex-wrap items-center gap-2">
                    <span
                      className="size-2 rounded-full"
                      style={{ background: slotColor(j.group) }}
                    />
                    <strong className="break-all">
                      {id === "auto-update" ? label(id) : id}
                    </strong>
                    <span className="text-xs text-fg-3">
                      {id === "auto-update"
                        ? j.running !== null
                          ? update?.active_target
                            ? label("targetCheck") +
                              " · " +
                              update.active_target
                            : label("checking")
                          : j.queued
                            ? label("checkQueued")
                            : j.due === null
                              ? label("paused")
                              : t("等待检查", "Waiting for check")
                        : label(
                            j.running !== null
                              ? "running"
                              : j.queued
                                ? "queued"
                                : j.due === null
                                  ? "paused"
                                  : j.retry
                                    ? "retry"
                                    : "scheduled",
                          )}
                    </span>
                  </div>
                  <div className="mt-1 text-sm tabular-nums">
                    {j.due !== null && (
                      <>
                        {id === "auto-update" && (
                          <b
                            className={
                              j.retry
                                ? "text-amber-700 dark:text-amber-300"
                                : ""
                            }
                          >
                            {t("下次", "Next")} · {label(nextCheck(j))} ·{" "}
                          </b>
                        )}
                        {three && j.bucket
                          ? location(j.bucket)
                          : "#" + slot(j.due)}{" "}
                        · {timeOf(j.due)} · {countdown(j.due)} (
                        {j.delay_secs ?? j.policy.period_secs}s + {j.jitter}s)
                      </>
                    )}
                  </div>
                  <div className="mt-1 text-xs text-fg-3">
                    {id === "auto-update" &&
                      t("常规周期 · ", "Regular interval · ")}
                    {config.overrides[id]
                      ? timing(j.policy)
                      : id === "auto-update"
                        ? t("继承升级周期", "Inherited interval") +
                          " · " +
                          timing(j.policy)
                        : t("继承默认", "Inherited")}{" "}
                    {id !== "auto-update" && (
                      <>
                        {" "}
                        · {t("完成", "Completed")} {j.completed}
                      </>
                    )}{" "}
                    {j.last && (
                      <span className={bad(j.last) ? "text-err-fg" : ""}>
                        · {label(j.last)}
                      </span>
                    )}
                  </div>
                  {id === "auto-update" && stats && (
                    <div className="my-1 flex flex-wrap gap-x-3 text-xs tabular-nums">
                      <span>
                        {t("本次启动", "Since startup")} ·{" "}
                        {t("调度", "Attempts")} {stats.attempts}
                      </span>
                      <span>
                        {t("忙碌暂缓", "Deferred")} {stats.deferred}
                      </span>
                      <strong>
                        {t("实际升级目标", "Targets upgraded")}{" "}
                        {stats.updated_targets}
                      </strong>
                    </div>
                  )}
                  {details(j.details)}
                </button>
                <button
                  className={button}
                  disabled={invalid || sample.report.demo}
                  aria-label={t("编辑 ", "Edit ") + id}
                  onClick={() => open({ type: "task", id, policy: j.policy })}
                >
                  <Settings2 size={16} />
                </button>
              </div>
            ))}
          </div>
          <p className="mt-2 text-xs text-fg-3">
            {t(
              "点击任务筛选事件。额度预热仅适用于支持官方额度查询的默认 CLI 登录。",
              "Select a task to filter events. Warming requires a supported, default CLI login.",
            )}
          </p>
          {jobs["auto-update"] && (
            <p className="mt-2 text-xs text-fg-3">
              {t(
                "检查先确认零活跃会话且冷却结束。忙碌重试会替换预排的常规检查。只有目标报告已升级才计数。",
                "Checks require zero active sessions and a completed cooldown. Busy retries replace the planned check. Only confirmed upgrades count.",
              )}
              {update?.active_target &&
                " · " + label("targetCheck") + " " + update.active_target}
            </p>
          )}
          {!invalid && !jobs["auto-update"] && (
            <p className="mt-2 text-xs text-fg-3">
              {t(
                "此网关未注册自动升级任务。",
                "Auto-update is not registered on this gateway.",
              )}
            </p>
          )}
          {update && jobs["auto-update"] && (
            <details className="mt-2 text-xs text-fg-3">
              <summary className="cursor-pointer">
                {t(
                  "各升级目标最近结果（重启后保留）",
                  "Latest saved result by target",
                )}
              </summary>
              {update.targets.map((row) => (
                <p className="mt-1" key={row.target}>
                  {row.target} ·{" "}
                  {row.enabled
                    ? t("已启用", "Enabled")
                    : t("已关闭", "Disabled")}{" "}
                  ·{" "}
                  {row.last_check_unix_ms
                    ? new Date(row.last_check_unix_ms).toLocaleString(locale) +
                      " · " +
                      label(
                        (
                          {
                            skipped: "update_skipped",
                            not_installed: "missing",
                            update_available: "available",
                          } as Record<string, string>
                        )[row.last_status] ?? row.last_status,
                      )
                    : t("尚未检查", "Never checked")}
                </p>
              ))}
            </details>
          )}
        </section>
      </div>
      <section className={card}>
        <div className="mb-3 flex flex-wrap items-center gap-2">
          <Activity size={17} />
          <h2 className="font-semibold">{t("最近事件", "Recent events")}</h2>
          <span className="text-xs text-fg-3">{events.length}/128</span>
          {focus && (
            <button className={button} onClick={() => setFocus("")}>
              {focus} ×
            </button>
          )}
        </div>
        <ol className="max-h-80 overflow-auto">
          {events
            .slice()
            .reverse()
            .filter((e) => !focus || e.id === focus)
            .map((e) => (
              <li
                key={e.seq}
                className="flex flex-wrap gap-x-4 gap-y-1 border-t border-line py-2 text-sm tabular-nums"
              >
                <time className="text-fg-3">{timeOf(e.at)}</time>
                <strong className="break-all">
                  {e.id || t("时间轮", "Wheel")}
                </strong>
                <span className={bad(e.kind) ? "text-err-fg" : ""}>
                  {label(eventStatus(e))}
                </span>
                {(e.from || e.to) && (
                  <span className="font-mono text-xs text-fg-3">
                    {pathLabel(e)}
                  </span>
                )}
                {details(e.details)}
                {(e.kind === "scheduled" || e.kind === "retry") &&
                  e.due !== null && (
                    <span
                      className={
                        e.replaced ? "text-fg-4 line-through" : "text-fg-3"
                      }
                    >
                      → {timeOf(e.due)} (+{e.jitter}s)
                    </span>
                  )}
              </li>
            ))}
        </ol>
      </section>
      <dialog
        ref={dialog}
        onClose={() => setDraft(null)}
        onCancel={(e) => {
          if (saving) e.preventDefault();
        }}
        aria-label={t("调度设置", "Scheduling settings")}
        className="m-auto w-[min(92vw,420px)] rounded-2xl border border-line bg-surface p-5 text-fg backdrop:bg-black/40"
      >
        {draft && (
          <form
            className="space-y-4"
            onSubmit={(e) => {
              e.preventDefault();
              void save(draft);
            }}
          >
            <h2 className="flex gap-2 break-all font-semibold">
              <Timer size={20} />
              {draft.type === "wheel"
                ? t("时间轮设置", "Wheel settings")
                : draft.type === "group"
                  ? label(draft.id)
                  : draft.id}
            </h2>
            {draft.type === "wheel" ? (
              <>
                <label className="block">
                  {t("刻度（毫秒）", "Tick (ms)")}
                  <input
                    className={input}
                    type="number"
                    required
                    min={250}
                    max={5000}
                    defaultValue={draft.tick_ms}
                    onChange={(e) =>
                      setDraft({ ...draft, tick_ms: e.target.valueAsNumber })
                    }
                  />
                </label>
                <label className="block">
                  {t("槽数", "Slots")}
                  <select
                    className={input}
                    value={draft.slots}
                    onChange={(e) =>
                      setDraft({ ...draft, slots: Number(e.target.value) })
                    }
                  >
                    {[32, 64, 128, 256].map((n) => (
                      <option key={n}>{n}</option>
                    ))}
                  </select>
                </label>
                <label className="block">
                  {t("最大并发", "Concurrency")}
                  <input
                    className={input}
                    type="number"
                    required
                    min={1}
                    max={8}
                    defaultValue={draft.concurrency}
                    onChange={(e) =>
                      setDraft({
                        ...draft,
                        concurrency: e.target.valueAsNumber,
                      })
                    }
                  />
                </label>
              </>
            ) : (
              <>
                <p className="text-sm text-fg-3">
                  {draft.type === "group"
                    ? t(
                        "适用于当前及未来继承默认值的任务。",
                        "Applies to current and future tasks without overrides.",
                      )
                    : draft.id === "auto-update"
                      ? t(
                          "覆盖原升级周期（至少 300 秒）。恢复继承后跟随升级设置。目标开关和零会话限制保持不变。",
                          "Override the update interval (minimum 300 s). Reset to follow update settings. Target switches and idle checks still apply.",
                        )
                      : t("仅覆盖此任务。", "Override this task only.")}{" "}
                  {t("已开始的任务会继续完成。", "Active work will finish.")}
                </p>
                <label className="flex gap-2">
                  <input
                    type="checkbox"
                    checked={draft.policy.enabled}
                    onChange={(e) =>
                      setDraft({
                        ...draft,
                        policy: { ...draft.policy, enabled: e.target.checked },
                      })
                    }
                  />
                  {t("启用", "Enabled")}
                </label>
                <label className="block">
                  {t("固定周期（秒）", "Period (s)")}
                  <input
                    className={input}
                    type="number"
                    required
                    min={draft.id === "auto-update" ? 300 : 15}
                    max={86400}
                    defaultValue={draft.policy.period_secs}
                    onChange={(e) =>
                      setDraft({
                        ...draft,
                        policy: {
                          ...draft.policy,
                          period_secs: e.target.valueAsNumber,
                        },
                      })
                    }
                  />
                </label>
                <label className="block">
                  {t("随机增加 0 到（秒）", "Random delay from 0 to (s)")}
                  <input
                    className={input}
                    type="number"
                    required
                    min={0}
                    max={Math.min(draft.policy.period_secs || 3600, 3600)}
                    defaultValue={draft.policy.jitter_secs}
                    onChange={(e) =>
                      setDraft({
                        ...draft,
                        policy: {
                          ...draft.policy,
                          jitter_secs: e.target.valueAsNumber,
                        },
                      })
                    }
                  />
                </label>
                {draft.type === "task" && config.overrides[draft.id] && (
                  <button
                    type="button"
                    className={button}
                    disabled={saving}
                    onClick={() => void save({ type: "reset", id: draft.id })}
                  >
                    <RotateCcw size={14} />
                    {t("恢复继承", "Use default")}
                  </button>
                )}
              </>
            )}
            {saveError && <div role="alert">{saveError}</div>}
            <footer className="flex justify-end gap-2">
              <button
                type="button"
                className={button}
                disabled={saving}
                onClick={() => dialog.current?.close()}
              >
                {t("取消", "Cancel")}
              </button>
              <button disabled={saving} className={button}>
                {t("保存", "Save")}
              </button>
            </footer>
          </form>
        )}
      </dialog>
    </main>
  );
}
