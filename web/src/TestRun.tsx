import { useEffect, useState } from "react";

import { brief } from "./quantity";
import { post } from "./service";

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
interface Variant {
  step: number;
  name: string;
  must: "pass" | "fail";
  /** Passed if the step does what it must with this model. */
  verdict: Verdict;
  checks: Check[];
}
type Verdict = "passed" | "failed" | "not_evaluated";

interface Check {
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

const VERDICTS: Record<Verdict, string> = {
  passed: "Passed",
  failed: "Failed",
  not_evaluated: "Not evaluated",
};
const MODES: Record<Check["mode"], string> = {
  dry_run: "Dry run without a model",
  simulation: "Simulation",
  real: "Real instrument",
};

/** What the test has shown, in the same words as the command line. */
function outcome({ progress, verdict, checks }: TestRun): string {
  if (progress === "aborted") return "Aborted";
  if (verdict !== "not_evaluated") return VERDICTS[verdict];
  return checks.length === 0
    ? "Completed, nothing was expected"
    : "Completed, not everything was evaluated";
}

/**
 * Shows in every view that a test is running, and its result until it is
 * closed. The test may also come from the command line.
 *
 * @relation(TST-008, TST-013, TST-014, TST-015, TST-021, scope=function)
 */
export function TestStatus({ run }: { run: TestRun }) {
  const [closed, setClosed] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { id, name, progress, checks, delay } = run;
  const running = progress === "running";
  useEffect(() => {
    // The service counts from the beginning when it is started again.
    if (running) setClosed(null);
    setError(null);
  }, [id, running]);
  if (closed === id && !running) return null;

  async function stop() {
    setError(null);
    try {
      await post(`test/stop?id=${id}`);
    } catch (reason) {
      setError((reason as Error).message);
    }
  }
  return (
    <section
      className="result"
      aria-label="Test result"
      data-outcome={running ? "running" : progress === "aborted" ? "failed" : run.verdict}
    >
      <header>
        <p role="status">
          <strong>{running ? "Test is running" : outcome(run)}</strong> {name}
          {running && `, step ${run.step} of ${run.steps}: ${run.step_name}`}
          {running && run.variant !== null && `, model ${run.variant}`}
        </p>
        {running ? (
          <button type="button" className="off" onClick={stop}>
            Stop test
          </button>
        ) : (
          <button type="button" onClick={() => setClosed(id)}>
            Close result
          </button>
        )}
      </header>
      {/* Stopping a test that has just ended fails, and that does not matter. */}
      {running && error && (
        <p className="warning" role="alert">
          {error}
        </p>
      )}
      {run.error && <p className="warning">{run.error}</p>}
      {run.outputs_off === false && (
        <p className="warning">
          Outputs may still be on. Look at the instruments.
        </p>
      )}
      {/* Smaller ones are normal on a computer. */}
      {delay > 0.1 && (
        <p className="warning">A change came {delay.toFixed(1)} s too late.</p>
      )}
      {!running && (
        <p>
          Report:{" "}
          {(["html", "junit"] as const).map((format) => (
            <a key={format} href={`api/v1/test/${id}/${format}`} download>
              {format === "html" ? "HTML" : "JUnit XML"}
            </a>
          ))}
        </p>
      )}
      {checks.length > 0 && (
        <div className="checks">
          <table>
            <thead>
              <tr>
                <th>Step</th>
                <th>Signal</th>
                <th>Time</th>
                <th>Expected</th>
                <th>Measured</th>
                <th>Result</th>
                <th>Measured in</th>
              </tr>
            </thead>
            <tbody>
              {checks.map((check, i) => (
                <tr key={i} data-verdict={check.verdict}>
                  <td>{check.step}</td>
                  <td>
                    {check.signal}, {check.quantity}
                  </td>
                  <td>
                    {brief(check.from)} s to {brief(check.to)} s
                  </td>
                  <td>{range(check, check.min, check.max)}</td>
                  <td>
                    {check.lowest === null
                      ? "nothing"
                      : range(check, check.lowest, check.highest)}
                  </td>
                  <td>
                    <strong>{VERDICTS[check.verdict]}</strong>
                  </td>
                  <td>{MODES[check.mode]}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      {run.variants.length > 0 && (
        <ul aria-label="Other models">
          {run.variants.map(({ step, name, must, verdict, checks }) => (
            <li key={`${step} ${name}`} data-verdict={verdict}>
              Step {step} with the model {name}:{" "}
              <strong>{VERDICTS[verdict]}</strong>
              {verdict !== "not_evaluated" && `, ${
                checks.some(({ highest }) => highest === null)
                  ? "a measurement is missing"
                  : variantResult(must, verdict)
              }`}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/** In the same words as the command line. */
function variantResult(must: Variant["must"], verdict: Verdict): string {
  const [does, other] = must === "fail" ? ["fails", "passes"] : ["passes", "fails"];
  return verdict === "passed"
    ? `it ${does}, as it must`
    : `it ${other}, but it must ${must}`;
}

function range(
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
