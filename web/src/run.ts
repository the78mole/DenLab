/**
 * The result of a test, without its view.
 *
 * @relation(TST-014, scope=file)
 */
import { brief } from "./quantity";

/** The test that is running, or the last one, `TestRun` in `core/src/player.rs`. */
export interface TestRun {
  /** Counts the tests since the service was started. */
  id: number;
  name: string;
  progress: "running" | "completed" | "aborted";
  step: number;
  steps: number;
  step_name: string;
  /** The other model with which the step is running. */
  variant: string | null;
  /** Longest time in seconds by which a change was too late. */
  delay: number;
  error: string | null;
  /** `null` while it is running. */
  outputs_off: boolean | null;
  verdict: Verdict;
  checks: Check[];
  variants: Variant[];
}

/** What a step has shown with one of its other models. */
export interface Variant {
  step: number;
  name: string;
  must: "pass" | "fail";
  /** Passed if the step does what it must with this model. */
  verdict: Verdict;
  checks: Check[];
}
export type Verdict = "passed" | "failed" | "not_evaluated";

export interface Check {
  step: number;
  mode: "dry_run" | "simulation" | "real";
  signal: string;
  quantity: "voltage" | "current";
  from: number;
  to: number;
  min: number | null;
  max: number | null;
  lowest: number | null;
  highest: number | null;
  verdict: Verdict;
}

export const VERDICTS: Record<Verdict, string> = {
  passed: "Passed",
  failed: "Failed",
  not_evaluated: "Not evaluated",
};

/** What the test has shown, once it is over in the same words as the command line. */
export function outcome({ progress, verdict, checks }: TestRun): string {
  if (progress === "running") return "Test is running";
  if (progress === "aborted") return "Aborted";
  if (verdict !== "not_evaluated") return VERDICTS[verdict];
  return checks.length === 0
    ? "Completed, nothing was expected"
    : "Completed, not everything was evaluated";
}

/** In the same words as the command line. */
export function variantResult(must: Variant["must"], verdict: Verdict): string {
  const [does, other] = must === "fail" ? ["fails", "passes"] : ["passes", "fails"];
  return verdict === "passed"
    ? `it ${does}, as it must`
    : `it ${other}, but it must ${must}`;
}

/** Limits or measured values in words. */
export function range(
  { quantity }: Check,
  min: number | null,
  max: number | null,
): string {
  const show = (value: number) =>
    `${brief(value)} ${quantity === "voltage" ? "V" : "A"}`;
  if (min === null) return max === null ? "" : `at most ${show(max)}`;
  if (max === null) return `at least ${show(min)}`;
  return min === max ? show(min) : `${show(min)} to ${show(max)}`;
}
