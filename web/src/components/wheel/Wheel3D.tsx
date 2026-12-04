import { memo, useEffect, useMemo, useRef, useState } from "react";
import { Box, RotateCcw, Play, ArrowDown, Crosshair } from "lucide-react";
import { useI18n } from "@/lib/i18n";
import type { Address } from "@/types/scheduler";
import {
  layers,
  physicalEvents,
  location,
  pathLabel,
  span,
  type Wheel,
  type Event,
} from "./model";
import { eventStatus, nextCheck } from "./status";
import { home, hue, layout, paint, pick, type Camera } from "./scene";

type Props = {
  wheel: Wheel;
  focus: string;
  setFocus: (id: string) => void;
  name: (key: string) => string;
  timeOf: (ms: number) => string;
};
type Motion = { at: number; events: Event[]; replay: boolean };
const button =
  "rounded-lg border border-white/20 px-2 py-1 text-xs hover:bg-white/10 focus-visible:outline-2";
export const Wheel3D = memo(function Wheel3D({
  wheel,
  focus,
  setFocus,
  name,
  timeOf,
}: Props) {
  const { locale } = useI18n();
  const t = (zh: string, en: string) => (locale === "zh" ? zh : en);
  const rings = useMemo(() => layers(wheel), [wheel]);
  const paths = useMemo(() => physicalEvents(wheel), [wheel]);
  const [camera, setCamera] = useState(home);
  const [width, setWidth] = useState(500);
  const [selected, setSelected] = useState<Address | null>(null);
  const [motion, setMotion] = useState<Motion | null>(null);
  const [filter, setFilter] = useState<Address | null>(null);
  const [gap, setGap] = useState(false);
  const [reduced, setReduced] = useState(
    () => matchMedia("(prefers-reduced-motion: reduce)").matches,
  );
  const canvas = useRef<HTMLCanvasElement>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const drag = useRef<{
    id: number;
    x: number;
    y: number;
    camera: Camera;
    moved: boolean;
  } | null>(null);
  const last = useRef<{ seq: number; cursor: number } | null>(null);
  const sweep = useRef({ at: 0, previous: wheel.cursor });
  const { height, center } = layout(width, rings.length, camera);
  const ring =
    rings[(selected?.[0] ?? 0) - 1] ??
    rings.find((r) => r.count > 0) ??
    rings[0];
  const bin = ring
    ? selected?.[0] === ring.n
      ? selected[1]
      : (ring.bins.keys().next().value ?? ring.cursor)
    : 0;
  const address = useMemo<Address | null>(
    () => (ring ? [ring.n, bin] : null),
    [ring, bin],
  );
  const head = motion?.events.at(-1);

  useEffect(() => {
    const el = viewport.current;
    if (!el) return;
    const observer = new ResizeObserver(() => setWidth(el.clientWidth));
    observer.observe(el);
    const media = matchMedia("(prefers-reduced-motion: reduce)");
    const update = () => setReduced(media.matches);
    media.addEventListener("change", update);
    return () => {
      observer.disconnect();
      media.removeEventListener("change", update);
    };
  }, []);
  useEffect(() => {
    const seq = wheel.events.at(-1)?.seq ?? 0;
    const prev = last.current;
    last.current = { seq, cursor: wheel.cursor };
    const reset = !prev || seq < prev.seq || wheel.cursor < prev.cursor;
    const at = performance.now();
    if (reset || prev.cursor !== wheel.cursor)
      sweep.current = { at, previous: reset ? wheel.cursor : prev.cursor };
    if (reset) {
      setGap(false);
      setFilter(null);
      setMotion(null);
      setSelected(null);
      return;
    }
    if ((wheel.events[0]?.seq ?? 0) > prev.seq + 1) setGap(true);
    const fresh = paths.filter((e) => e.seq > prev.seq);
    if (fresh.length) setMotion({ at, events: fresh, replay: false });
  }, [wheel, paths]);

  useEffect(() => {
    const el = canvas.current,
      ctx = el?.getContext("2d");
    if (!el || !ctx || !width) return;
    const dpr = Math.min(
      devicePixelRatio || 1,
      2,
      Math.sqrt(4_000_000 / (width * height)),
      4096 / height,
    );
    if (
      el.width !== Math.round(width * dpr) ||
      el.height !== Math.round(height * dpr)
    ) {
      el.width = Math.round(width * dpr);
      el.height = Math.round(height * dpr);
    }
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    let frame = 0;
    function draw(now: number) {
      const age = motion ? Math.max(0, now - motion.at) : Infinity;
      const progress = reduced ? 1 : Math.min(1, age / 2000);
      const blend = reduced
        ? 1
        : Math.max(0, Math.min(1, (now - sweep.current.at) / 660));
      const cursors = rings.map((l) => {
        const diff = l.step - Math.floor(sweep.current.previous / l.stride);
        return diff <= l.slots && diff >= 0
          ? l.cursor - diff * (1 - blend) ** 2
          : l.cursor;
      });
      if (ctx)
        paint(ctx, width, {
          layers: rings,
          selected: address,
          camera,
          focus,
          cursors,
          flights:
            motion && (progress < 1 || reduced || motion.replay)
              ? motion.events
              : [],
          progress,
        });
      if (progress < 1 || blend < 1) frame = requestAnimationFrame(draw);
    }
    draw(performance.now());
    return () => cancelAnimationFrame(frame);
  }, [rings, width, height, camera, address, focus, motion, reduced]);
  function select(a: Address, scroll = true) {
    setSelected(a);
    if (scroll && viewport.current)
      viewport.current.scrollTop =
        center(a[0])[1] - viewport.current.clientHeight / 2;
  }
  const focused = wheel.jobs[focus]?.bucket;
  const focusedKey = focused?.join("-");
  useEffect(() => {
    if (focused) {
      select(focused);
      setFilter(null);
    }
  }, [focus, focusedKey]);
  function replay(e: Event) {
    const a = e.to ?? e.from;
    if (a) select(a);
    setMotion({ at: performance.now(), events: [e], replay: true });
  }
  const tick = wheel.config.tick_ms;
  const contents = ring?.bins.get(bin) ?? [];
  const same = (a: Address | undefined, b: Address) =>
    a?.[0] === b[0] && a[1] === b[1];
  const nextVisit = ring
    ? (ring.step +
        ((bin - ring.cursor + ring.slots) % ring.slots || ring.slots)) *
      ring.stride
    : 0;
  const recent = paths
    .filter((e) => !filter || same(e.from, filter) || same(e.to, filter))
    .filter((e) => !focus || e.id === focus)
    .slice()
    .reverse();
  return (
    <section className="overflow-hidden rounded-2xl border border-slate-700 bg-[#0b1425] text-slate-100">
      <header className="flex flex-wrap items-center justify-between gap-2 border-b border-white/10 px-4 py-3">
        <strong className="flex items-center gap-2">
          <Box size={17} />
          {t("分层时间轮", "Layered wheel")}
        </strong>
        <span className="font-mono text-xs text-slate-300">
          {rings.length} {t("层", "levels")} ·{" "}
          {rings.reduce((s, r) => s + r.bins.size, 0)} /{" "}
          {rings.reduce((s, r) => s + r.slots, 0)} {t("槽位占用", "occupied")} ·
          tick {wheel.cursor}
        </span>
      </header>
      <div className="grid lg:grid-cols-[minmax(0,1.5fr)_minmax(300px,1fr)]">
        <div
          className="min-w-0"
          style={{
            background:
              "radial-gradient(ellipse at center, #23375a99, transparent 74%), radial-gradient(#40527b65 1px, transparent 1px) 0 0 / 22px 22px",
          }}
        >
          <div className="flex flex-wrap items-center justify-between gap-2 px-4 pt-3 text-xs text-slate-300">
            <span>
              {t(
                "拖动旋转与俯仰 · 点选槽位",
                "Drag to orbit and tilt · select a bucket",
              )}
            </span>
            <button className={button} onClick={() => setCamera(home)}>
              <RotateCcw className="inline" size={13} />{" "}
              {t("复位视角", "Reset view")}
            </button>
          </div>
          <div ref={viewport} className="max-h-[540px] overflow-auto">
            {rings.length === 0 ? (
              <p className="p-10 text-center">
                {t("尚未分配槽位", "No buckets allocated yet")}
              </p>
            ) : (
              <canvas
                ref={canvas}
                role="img"
                aria-label={t(
                  "分层槽位，可用下方控件选择",
                  "Layered buckets, also selectable in the inspector",
                )}
                className="block w-full cursor-grab touch-none active:cursor-grabbing"
                style={{ height }}
                onPointerDown={(e) => {
                  if (!e.isPrimary || e.button !== 0) return;
                  e.currentTarget.setPointerCapture(e.pointerId);
                  drag.current = {
                    x: e.clientX,
                    y: e.clientY,
                    id: e.pointerId,
                    camera,
                    moved: false,
                  };
                }}
                onLostPointerCapture={() => {
                  drag.current = null;
                }}
                onPointerMove={(e) => {
                  const d = drag.current;
                  if (!d || d.id !== e.pointerId) return;
                  const x = e.clientX - d.x,
                    y = e.clientY - d.y;
                  if (!d.moved && Math.hypot(x, y) < 4) return;
                  d.moved = true;
                  setCamera({
                    yaw: d.camera.yaw + x * 0.009,
                    pitch: Math.max(
                      0.16,
                      Math.min(0.53, d.camera.pitch + y * 0.002),
                    ),
                  });
                }}
                onPointerUp={(e) => {
                  if (drag.current?.id !== e.pointerId || drag.current.moved)
                    return;
                  const rect = e.currentTarget.getBoundingClientRect();
                  const hit = pick(
                    width,
                    [e.clientX - rect.left, e.clientY - rect.top],
                    rings,
                    camera,
                  );
                  if (hit) select(hit, false);
                }}
              />
            )}
          </div>
          <div className="flex flex-wrap justify-center gap-4 px-3 pb-3 text-xs">
            <span className="text-amber-200">━ {t("当前游标", "Cursor")}</span>
            <span className="text-cyan-200">
              ● {t("任务 · 数字为同槽数量", "Tasks · number shows shared slot")}
            </span>
            <span>▣ {t("选中", "Selected")}</span>
          </div>
          {head && (
            <button
              className="w-full border-t border-white/10 px-4 py-2 text-left text-xs break-all"
              onClick={() => setMotion(null)}
            >
              {motion?.replay ? t("回放", "Replay") : t("最新", "Latest")} ·{" "}
              {name(eventStatus(head))} · {head.id} · {pathLabel(head)} ×
            </button>
          )}
        </div>
        <aside className="min-w-0 space-y-3 border-t border-white/10 bg-[#111e33] p-4 lg:border-t-0 lg:border-l">
          {ring && address && (
            <>
              <div className="flex flex-wrap items-center gap-2">
                <Crosshair size={16} />
                <strong>{t("槽位检查", "Bucket inspector")}</strong>
              </div>
              <div className="flex flex-wrap gap-1.5">
                {rings.map((r) => (
                  <button
                    className={button}
                    key={r.n}
                    aria-pressed={r === ring}
                    style={{
                      color: hue(r.n),
                      borderColor: r === ring ? hue(r.n) : undefined,
                    }}
                    onClick={() =>
                      select([r.n, r.bins.keys().next().value ?? r.cursor])
                    }
                  >
                    L{r.n} · {r.slots}
                  </button>
                ))}
              </div>
              <div className="text-xs leading-5 text-slate-300">
                {ring.stride} tick · {span(tick * ring.stride)} /{" "}
                {t("槽", "bucket")} · {span(tick * ring.stride * ring.slots)} /{" "}
                {t("圈", "rotation")} · {t("游标", "Cursor")} #{ring.cursor}
                <br />
                {t("下次推进", "Next step")}{" "}
                {timeOf((ring.step + 1) * ring.stride * tick)} · {ring.count}{" "}
                {t("个任务", "tasks")}
              </div>
              <div className="grid grid-cols-[repeat(16,minmax(0,1fr))] gap-[3px]">
                {Array.from({ length: ring.slots }, (_, i) => (
                  <button
                    tabIndex={-1}
                    key={i}
                    className="h-3 rounded-[2px] hover:brightness-150"
                    aria-label={location([ring.n, i])}
                    title={"#" + i + " · " + (ring.bins.get(i)?.length ?? 0)}
                    style={{
                      background:
                        i === ring.cursor
                          ? "#ffcf70"
                          : ring.bins.has(i)
                            ? hue(ring.n)
                            : "#31425d",
                      outline: i === bin ? "2px solid white" : undefined,
                    }}
                    onClick={() => select([ring.n, i])}
                  />
                ))}
              </div>
              <label className="flex items-center gap-2 text-xs">
                {t("槽位", "Bucket")}
                <select
                  aria-label={t("槽位", "Bucket")}
                  className="min-w-24 rounded-lg border border-white/20 bg-[#111e33] p-1"
                  value={bin}
                  onChange={(e) => select([ring.n, Number(e.target.value)])}
                >
                  {Array.from({ length: ring.slots }, (_, i) => (
                    <option key={i} value={i}>
                      {location([ring.n, i])}
                    </option>
                  ))}
                </select>
                {contents.length
                  ? contents.length + " " + t("个任务", "tasks")
                  : t("空槽", "Empty")}
              </label>
              <div className="flex flex-wrap items-center gap-2 text-xs text-slate-300">
                <span>
                  {t("再过", "Next visit in")}{" "}
                  {span((nextVisit - wheel.cursor) * tick)}
                  {t(" 扫到此槽", "")}
                </span>
                <button
                  className={button}
                  onClick={() => {
                    setFocus("");
                    setFilter(address);
                  }}
                >
                  {t("查看此槽轨迹", "Filter by bucket")}
                </button>
              </div>
              {contents.length > 0 && (
                <div className="max-h-24 overflow-auto">
                  {contents.map((id) => {
                    const job = wheel.jobs[id];
                    if (!job) return null;
                    const due = job.due;
                    const crossing =
                      due == null
                        ? 0
                        : Math.floor(due / (tick * ring.stride)) *
                          tick *
                          ring.stride;
                    return (
                      <button
                        className="block w-full p-1 text-left text-xs break-all hover:bg-white/10"
                        key={id}
                        onClick={() => setFocus(focus === id ? "" : id)}
                      >
                        <strong style={{ color: hue(ring.n) }}>{id}</strong>
                        {due != null && (
                          <span className="block text-slate-300">
                            {crossing !== due &&
                              t("仅换槽 ", "Bucket change ") +
                                timeOf(crossing) +
                                " · "}
                            {id === "auto-update"
                              ? name(nextCheck(job)) + " "
                              : t("到期 ", "Due ")}
                            {timeOf(due)}
                          </span>
                        )}
                      </button>
                    );
                  })}
                </div>
              )}
            </>
          )}
          <div className="border-t border-white/10 pt-3 text-xs">
            <strong>{t("轨迹回放", "Transition replay")}</strong>
            {filter && (
              <button className="ml-2" onClick={() => setFilter(null)}>
                {location(filter)} ×
              </button>
            )}
            {focus && (
              <button className="ml-2 break-all" onClick={() => setFocus("")}>
                {focus} ×
              </button>
            )}
            <p className="mt-1 text-slate-300">
              {t(
                "回放仅叠加轨迹，槽位显示最新快照。",
                "Playback overlays the latest bucket snapshot.",
              )}
            </p>
            {gap && (
              <p className="text-amber-200">
                {t(
                  "部分事件已超出 128 条记录窗口。",
                  "Some events fell outside the 128-event window.",
                )}
              </p>
            )}
            {!recent.length && (
              <p className="mt-2">
                {t("等待入轮或下移", "Waiting for transitions")}
              </p>
            )}
            <div className="mt-2 max-h-40 overflow-auto">
              {recent.map((e) => (
                <button
                  key={e.seq}
                  onClick={() => replay(e)}
                  className="flex w-full items-center gap-2 border-b border-white/10 px-1 py-2 text-left hover:bg-white/10"
                >
                  {e.kind === "cascade" ? (
                    <ArrowDown size={14} />
                  ) : (
                    <Play size={13} />
                  )}
                  <span className="min-w-0 flex-1">
                    <strong className="block truncate">{e.id}</strong>
                    <span className="text-slate-300">
                      {name(eventStatus(e))} · {pathLabel(e)}
                    </span>
                  </span>
                  <time className="text-slate-400">{timeOf(e.at)}</time>
                </button>
              ))}
            </div>
          </div>
        </aside>
      </div>
    </section>
  );
});
