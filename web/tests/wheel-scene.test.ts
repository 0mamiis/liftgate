import { test, expect } from "bun:test";
import {
  layers,
  physicalEvents,
  type Wheel,
} from "../src/components/wheel/model";
import { layout, pick, home } from "../src/components/wheel/scene";
import { demoScheduler } from "../src/dev/scheduler";

test("uses physical addresses even when deadlines share a logical slot", () => {
  const w = demoScheduler(performance.now()).wheel;
  const rings = layers(w);
  expect(rings.map((l) => l.cursor)).toEqual([17, 62, 0]);
  expect(rings.map((l) => l.count)).toEqual([2, 2, 1]);
  expect(rings[1].bins.get(63)?.length).toBe(2);
  const events = physicalEvents(w);
  expect(events.some((e) => e.kind === "cascade" && e.from && e.to)).toBe(true);
  expect(
    physicalEvents({ ...w, geometry_seq: events.at(-1)!.seq + 1 }),
  ).toHaveLength(0);
});

test("inverse projection picks every slot under rotation, narrow screens and changed geometry", () => {
  for (const slots of [32, 64, 128, 256]) {
    const w: Wheel = {
      cursor: slots * 66 + 7,
      levels: 3,
      config: {
        slots,
        tick_ms: 500,
        defaults: {},
        overrides: {},
        concurrency: 3,
      },
      events: [],
      jobs: {},
    };
    const rings = layers(w);
    expect(rings.map((l) => l.cursor)).toEqual([7, 2, 1]);
    for (const camera of [home, { yaw: 2.8, pitch: 0.45 }]) {
      const view = layout(365, rings.length, camera);
      for (const l of rings)
        for (let i = 0; i < l.slots; i++) {
          const pos = view.project(l.n, (i * 2 * Math.PI) / l.slots, 0.85);
          expect(pick(365, pos, rings, camera)).toEqual([l.n, i]);
        }
    }
  }
});
