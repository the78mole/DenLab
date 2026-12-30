import { expect, test } from "vitest";

import { describeSynced, measured, outcome, range, variantResult, waitResult, type Check, type TestRun, type Wait } from "../src/run";

const CHECK = { quantity: "voltage" } as Check;
const run = (values: Partial<TestRun>) =>
  outcome({ progress: "completed", verdict: "not_evaluated", checks: [], waits: [], ...values } as TestRun);

// The command line says the same, see `TestRun::outcome` in the service.
/** @relation(TST-014, scope=function) */
test("the outcome in words", () => {
  expect(run({ progress: "running", checks: [CHECK] })).toBe("Test is running");
  expect(run({ progress: "aborted", verdict: "failed" })).toBe("Aborted");
  expect(run({ verdict: "passed", checks: [CHECK] })).toBe("Passed");
  expect(run({ verdict: "failed", checks: [CHECK] })).toBe("Failed");
  expect(run({})).toBe("Completed, nothing was expected");
  expect(run({ waits: [{} as Wait] })).toBe("Completed, not everything was evaluated");
  expect(run({ checks: [CHECK] })).toBe("Completed, not everything was evaluated");
});

/** @relation(TST-013, scope=function) */
test("the result with another model in words", () => {
  expect(variantResult("fail", "passed")).toBe("it fails, as it must");
  expect(variantResult("fail", "failed")).toBe("it passes, but it must fail");
  expect(variantResult("pass", "passed")).toBe("it passes, as it must");
  expect(variantResult("pass", "failed")).toBe("it fails, but it must pass");
});

test("limits and measured values in words", () => {
  expect(range(CHECK, 1, 2)).toBe("1 V to 2 V");
  expect(range(CHECK, 2, 2)).toBe("2 V");
  expect(range(CHECK, 1, null)).toBe("at least 1 V");
  expect(range({ ...CHECK, quantity: "current" }, null, 0.5)).toBe("at most 0.5 A");
  expect(range(CHECK, null, null)).toBe("");
});

/** @relation(TST-041, scope=function) */
test("what a capture has shown in words", () => {
  const check = { ...CHECK, quantity: "frequency", lowest: 1500, highest: 1500 } as Check;
  expect(measured(check)).toBe("1.5 kHz");
  expect(range({ quantity: "mean" }, -0.5, 0.5)).toBe("-0.5 V to 0.5 V");
  const none = { ...check, lowest: null, highest: null };
  expect(measured({ ...none, problem: null })).toBe("nothing");
  expect(measured({ ...none, problem: "no trigger" })).toBe("nothing (no trigger)");
});

/** @relation(SYN-007, scope=function) */
test("the path of a trigger in words", () => {
  const synced = {
    step: 2,
    started: "capture",
    name: "edge",
    signal: "in",
    delay: 0,
    path: "internal",
    problem: null,
    time_error: 5e-9,
  } as const;
  const path = "trigger inside of the instrument, time error";
  expect(describeSynced(synced)).toBe(`Step 2, capture edge starts with in: ${path} at most 5 ns`);
  expect(describeSynced({ ...synced, delay: 2.5e-4, time_error: null })).toBe(
    `Step 2, capture edge starts 250 us after in: ${path} unknown`,
  );
});

/** @relation(TST-039, scope=function) */
test("what has happened at a wait point in words", () => {
  const wait = (waited: number | null, verdict: string) =>
    waitResult({ quantity: "voltage", waited, last: 3, verdict } as Wait);
  expect(wait(1.24, "passed")).toBe("met after 1.2 s");
  expect(wait(10, "failed")).toBe("not met within 10.0 s, last measured 3 V");
  expect(wait(2, "not_evaluated")).toBe("aborted after 2.0 s, last measured 3 V");
  expect(wait(null, "not_evaluated")).toBe("skipped, dry run without a model");
});
