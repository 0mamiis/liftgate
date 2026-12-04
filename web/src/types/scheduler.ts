export type Policy = {
  enabled: boolean;
  period_secs: number;
  jitter_secs: number;
};
export type Geometry = { tick_ms: number; slots: number; concurrency: number };
export type Edit =
  | ({ type: "wheel" } & Geometry)
  | { type: "task" | "group"; id: string; policy: Policy }
  | { type: "reset"; id: string };
export type Details = { reason: string | null; targets: [string, string][] };
export type Address = [level: number, bucket: number];
export interface SchedulerReport {
  demo?: boolean;
  now: number;
  invalid: boolean;
  warmup: boolean;
  wheel: {
    cursor: number;
    levels?: number;
    geometry_seq?: number;
    config: Geometry & {
      defaults: Record<string, Policy>;
      overrides: Record<string, Policy>;
    };
    jobs: Record<
      string,
      {
        group: string;
        policy: Policy;
        due: number | null;
        jitter: number;
        bucket?: Address | null;
        queued: boolean;
        retry?: boolean;
        delay_secs?: number;
        running: number | null;
        last: string | null;
        completed: number;
        details?: Details | null;
      }
    >;
    events: {
      from?: Address;
      to?: Address;
      seq: number;
      at: number;
      id: string;
      kind: string;
      details?: Details | null;
      due: number | null;
      jitter: number;
    }[];
  };
}
