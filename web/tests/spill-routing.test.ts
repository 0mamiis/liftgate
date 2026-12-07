import { expect, test } from "bun:test";
import { EMPTY_FILTER, filterToolCalls } from "../src/lib/toolcalls";
import type { ToolCallRecord } from "../src/types/telemetry";

test("a request's spill link selects the receiving turn, not another call that mentions its ID", () => {
  const record = (task_id: string, result_task_id: string, session_id: string) =>
    ({ task_id, result_task_id, session_id, output_spilled: true, output_preview: "resp_B", wire_tool_name: "read" }) as ToolCallRecord;
  const wanted = record("resp_A", "resp_B", "one");
  const other = record("resp_B", "resp_B2", "two");
  const select = (resultTask: string) => filterToolCalls([other, wanted], { ...EMPTY_FILTER, spilledOnly: true, resultTask });
  expect(select("resp_B")).toEqual([wanted]);
  expect(select("missing")).toEqual([]);
});
