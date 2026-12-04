import type { Address, SchedulerReport } from "@/types/scheduler";
export type Wheel = SchedulerReport["wheel"];
export type Event = Wheel["events"][number];
export type Layer = {
  n: number;
  slots: number;
  stride: number;
  step: number;
  cursor: number;
  bins: Map<number, string[]>;
  count: number;
};
export function layers(w: Wheel): Layer[] {
  const rings: Layer[] = [];
  let stride = 1;
  for (let n = 1; n <= Math.min(11, w.levels ?? 0); n++) {
    const slots = n === 1 ? w.config.slots : 64;
    const step = Math.floor(w.cursor / stride);
    rings.push({
      n,
      slots,
      stride,
      step,
      cursor: step % slots,
      bins: new Map(),
      count: 0,
    });
    stride *= slots;
  }
  for (const [id, j] of Object.entries(w.jobs)) {
    if (!j.bucket) continue;
    const [n, b] = j.bucket,
      r = rings[n - 1];
    if (!r || b < 0 || b >= r.slots) continue;
    const bin = r.bins.get(b) ?? [];
    bin.push(id);
    r.bins.set(b, bin);
    r.count++;
  }
  return rings;
}
export function physicalEvents(w: Wheel): Event[] {
  const valid = (a: Address | undefined) =>
    !a ||
    (a[0] >= 1 &&
      a[0] <= (w.levels ?? 0) &&
      a[1] >= 0 &&
      a[1] < (a[0] === 1 ? w.config.slots : 64));
  return w.events.filter(
    (e) =>
      e.seq >= (w.geometry_seq ?? 0) &&
      (e.from || e.to) &&
      valid(e.from) &&
      valid(e.to),
  );
}
export const location = (a: Address) => "L" + a[0] + " · #" + a[1];
export function pathLabel(e: Event) {
  if (e.from && e.to) return location(e.from) + " → " + location(e.to);
  if (e.from) return location(e.from) + " ↗";
  if (e.to) return "↘ " + location(e.to);
  return "";
}
export function span(ms: number) {
  if (ms < 1000) return ms + " ms";
  if (ms < 120000) return ms / 1000 + " s";
  if (ms < 3600000) return +(ms / 60000).toFixed(2) + " min";
  if (ms < 86400000) return +(ms / 3600000).toFixed(2) + " h";
  return +(ms / 86400000).toPrecision(4) + " d";
}
