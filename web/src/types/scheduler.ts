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
export interface SchedulerReport {
  demo?: boolean;
  now: number;
  invalid: boolean;
  warmup: boolean;
  wheel: {
    cursor: number;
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
        queued: boolean;
        running: number | null;
        last: string | null;
        completed: number;
      }
    >;
    events: {
      seq: number;
      at: number;
      id: string;
      kind: string;
      due: number | null;
      jitter: number;
    }[];
  };
}
