import type { Address } from "@/types/scheduler";
import type { Layer, Event } from "./model";

const tau = 2 * Math.PI;
export const colors = ["#49e1cb", "#74b4ff", "#c4a3ff", "#ff98c0"];
export const hue = (n: number) => colors[(n - 1) % colors.length] ?? "#49e1cb";
export type Camera = { yaw: number; pitch: number };
export const home: Camera = { yaw: -1.25, pitch: 0.275 };
export type Point = [number, number];
export interface Frame {
  layers: Layer[];
  selected: Address | null;
  focus: string;
  camera: Camera;
  flights: Event[];
  progress: number;
  cursors: number[];
}
// Orthographic projection of stacked annuli. Shared by rendering and picking.
export function layout(width: number, count: number, camera: Camera) {
  const radius = Math.min(width * 0.355, 222);
  const squash = Math.sin(camera.pitch);
  const depth = Math.cos(camera.pitch);
  const rise = (radius * 2 * squash + 28) / depth;
  const height = Math.max(
    282,
    Math.ceil((count - 1) * rise * depth + 2 * radius * squash + 100),
  );
  const center = (n: number): Point => [
    width * 0.51,
    height / 2 + ((count + 1) / 2 - n) * rise * depth,
  ];
  const project = (n: number, theta: number, r = 1, z = 0): Point => {
    const [x, y] = center(n);
    return [
      x + Math.cos(theta + camera.yaw) * r * radius,
      y + Math.sin(theta + camera.yaw) * r * radius * squash - z * depth,
    ];
  };
  return { center, project, radius, height, squash };
}
export function pick(
  width: number,
  [px, py]: Point,
  rings: Layer[],
  camera: Camera,
): Address | null {
  const { center, project, radius, squash } = layout(
    width,
    rings.length,
    camera,
  );
  let closest: Address | null = null,
    dist = 11;
  for (const l of rings)
    for (const index of l.bins.keys()) {
      const [x, y] = project(l.n, (index * tau) / l.slots, 0.85, 18);
      const d = Math.hypot(x - px, y - py);
      if (d < dist) {
        dist = d;
        closest = [l.n, index];
      }
    }
  if (closest) return closest;
  for (const l of rings) {
    const [cx, cy] = center(l.n);
    const x = (px - cx) / radius,
      y = (py - cy) / (radius * squash);
    const r = Math.hypot(x, y);
    if (r >= 0.59 && r <= 1.21) {
      const index = Math.round(
        ((Math.atan2(y, x) - camera.yaw) * l.slots) / tau,
      );
      return [l.n, ((index % l.slots) + l.slots) % l.slots];
    }
  }
  return null;
}

export function paint(c: CanvasRenderingContext2D, w: number, f: Frame) {
  const { layers, camera, selected } = f;
  const {
    height: h,
    center,
    project: p,
    radius: r,
    squash,
  } = layout(w, layers.length, camera);
  c.clearRect(0, 0, w, h);
  const line = (a: Point, b: Point, color: string, weight = 1) => {
    c.beginPath();
    c.moveTo(...a);
    c.lineTo(...b);
    c.strokeStyle = color;
    c.lineWidth = weight;
    c.stroke();
  };
  const dot = (pos: Point, size: number, color: string) => {
    c.fillStyle = color;
    c.beginPath();
    c.arc(...pos, size, 0, tau);
    c.fill();
  };
  const text = (s: string, x: number, y: number, color: string, size = 12) => {
    c.font = "600 " + size + "px ui-monospace, monospace";
    c.fillStyle = color;
    c.textAlign = "center";
    c.textBaseline = "middle";
    c.fillText(s, x, y);
  };
  const glow = (pos: Point, size: number, color: string) => {
    const g = c.createRadialGradient(...pos, 0, ...pos, size);
    g.addColorStop(0, color + "b0");
    g.addColorStop(1, color + "00");
    c.fillStyle = g;
    c.fillRect(pos[0] - size, pos[1] - size, 2 * size, 2 * size);
  };
  c.setLineDash([3, 6]);
  line([w * 0.51, 25], [w * 0.51, h - 25], "#799abd75");
  c.setLineDash([]);
  for (const l of layers) {
    const { n, slots, cursor } = l;
    const [x, y] = center(n);
    const color = hue(n);
    const ellipse = (
      scale: number,
      z: number,
      fill: string | CanvasGradient | null,
      stroke: string,
    ) => {
      c.beginPath();
      c.ellipse(x, y + z, r * scale, r * scale * squash, 0, 0, tau);
      if (fill) {
        c.fillStyle = fill;
        c.fill();
      }
      c.strokeStyle = stroke;
      c.lineWidth = 1;
      c.stroke();
    };
    const side = c.createLinearGradient(x - r, 0, x + r, 0);
    side.addColorStop(0, "#101c31");
    side.addColorStop(0.28, color + "72");
    side.addColorStop(0.8, "#172541");
    side.addColorStop(1, color + "60");
    ellipse(1, 10, "#0c1529", color + "99");
    c.fillStyle = side;
    c.fillRect(x - r, y, 2 * r, 10);
    ellipse(1, 9, side, color + "52");
    ellipse(1, 0, "#16263f", color + "cc");
    ellipse(0.71, 0, "#0d1930", color + "80");
    ellipse(0.57, 0, null, color + "36");
    const unit = tau / slots;
    for (let i = 0; i < slots; i++) {
      const bin = l.bins.get(i),
        active = selected?.[0] === n && selected[1] === i;
      const theta = unit * i;
      const fill = active
        ? "#ffffff"
        : bin
          ? color
          : cursor === i
            ? "#ffcf70"
            : i % 8 === 0
              ? color + "45"
              : color + "18";
      const a = theta - unit * 0.465,
        b = theta + unit * 0.465;
      c.beginPath();
      c.moveTo(...p(n, a, 0.73));
      c.lineTo(...p(n, a, 0.985));
      c.lineTo(...p(n, b, 0.985));
      c.lineTo(...p(n, b, 0.73));
      c.closePath();
      c.fillStyle = fill;
      c.fill();
      if (Math.sin(theta + camera.yaw) > 0)
        line(p(n, a), p(n, a, 1, -9), "#0a192d90");
    }
    const angle = (f.cursors[n - 1] ?? cursor) * unit;
    line(p(n, angle, 0.22), p(n, angle, 1.09), "#ffcf70", 2);
    glow(p(n, angle, 1.09), 13, "#ffcf70");
    dot(p(n, angle, 1.09), 3, "#ffdf93");
    text("#" + cursor, x, y, "#ffe0a4", w > 480 ? 15 : 12);
    line([x - r - 17, y], [x - r - 3, y], color);
    text("L" + n, x - r - 34, y, color, 14);
    text("×" + l.count, x + r + 24, y, color);
    for (const [i, bin] of l.bins) {
      const a = p(n, i * unit, 0.85),
        b = p(n, i * unit, 0.85, 18);
      const focused = bin.includes(f.focus);
      line(a, b, color, 2);
      glow(b, focused ? 22 : 13, color);
      dot(b, bin.length > 1 ? 9 : 5, focused ? "white" : color);
      if (bin.length > 1)
        text(bin.length > 99 ? "+" : String(bin.length), ...b, "#081527", 10);
      else dot(b, 2, "white");
    }
  }
  // A flight is a recorded transition, independently of current occupancy.
  const endpoint = (a: Address) =>
    p(a[0], (a[1] * tau) / (layers[a[0] - 1]?.slots ?? 64), 0.85, 6);
  const count = f.flights.length;
  for (let i = 0; i < count; i++) {
    const e = f.flights[i];
    if (!e) continue;
    const phase =
      count === 1 ? f.progress : (f.progress - (i / (count - 1)) * 0.56) / 0.44;
    if (phase < 0 || phase > 1) continue;
    const addr = e.to ?? e.from;
    if (!addr) continue;
    const a: Point = e.from
      ? endpoint(e.from)
      : [w * 0.87, Math.max(16, center(addr[0])[1] - r * squash - 38)];
    const b: Point = e.to
      ? endpoint(e.to)
      : [w * 0.89, center(addr[0])[1] + r * squash + 30];
    const control: Point = [
      (a[0] + b[0]) / 2 + (e.from && e.to ? r * 0.38 : 0),
      Math.max(5, Math.min(a[1], b[1]) - 48),
    ];
    const u = Math.min(1, phase * 1.25),
      v = 1 - u;
    const xy = (idx: 0 | 1) =>
      v * v * a[idx] + 2 * v * u * control[idx] + u * u * b[idx];
    const point: Point = [xy(0), xy(1)];
    c.beginPath();
    c.moveTo(...a);
    c.quadraticCurveTo(...control, ...b);
    c.strokeStyle = "#f8fafccc";
    c.lineWidth = 1.5;
    c.stroke();
    glow(point, 20, hue(addr[0]));
    dot(point, 5, "white");
    if (u === 1) {
      c.beginPath();
      c.arc(...b, 5 + 60 * (phase - 0.8), 0, tau);
      c.stroke();
    }
  }
}
