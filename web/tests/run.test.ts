import { expect, test } from "vitest";

import { outcome, range, variantResult, type Check, type TestRun } from "../src/run";

const CHECK = { quantity: "voltage" } as Check;
const run = (values: Partial<TestRun>) =>
  outcome({ progress: "completed", verdict: "not_evaluated", checks: [], ...values } as TestRun);

// The command line says the same, see `TestRun::outcome` in the service.
/** @relation(TST-014, scope=function) */
test("the outcome in words", () => {
  expect(run({ progress: "running", checks: [CHECK] })).toBe("Test is running");
  expect(run({ progress: "aborted", verdict: "failed" })).toBe("Aborted");
  expect(run({ verdict: "passed", checks: [CHECK] })).toBe("Passed");
  expect(run({ verdict: "failed", checks: [CHECK] })).toBe("Failed");
  expect(run({})).toBe("Completed, nothing was expected");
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
