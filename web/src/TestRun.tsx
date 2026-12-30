import { useEffect, useState } from "react";

import { brief } from "./quantity";
import {
  describeSynced,
  measured,
  outcome,
  QUANTITIES,
  range,
  variantResult,
  VERDICTS,
  waitResult,
  type Check,
  type TestRun,
} from "./run";
import { post } from "./service";

const MODES: Record<Check["mode"], string> = {
  dry_run: "Dry run without a model",
  simulation: "Simulation",
  real: "Real instrument",
};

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
          <strong>{outcome(run)}</strong> {name}
          {running && `, step ${run.step} of ${run.steps}: ${run.step_name}`}
          {running && run.variant !== null && `, model ${run.variant}`}
          {running && run.waiting && `, waiting for ${run.waiting}`}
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
      {run.synced.length > 0 && (
        <ul aria-label="Triggers">
          {run.synced.map((synced, i) => (
            <li key={i}>{describeSynced(synced)}</li>
          ))}
        </ul>
      )}
      {run.waits.length > 0 && (
        <ul aria-label="Wait points">
          {run.waits.map((wait, i) => (
            <li key={i} data-verdict={wait.verdict}>
              Step {wait.step}, waiting at {brief(wait.at)} s for {wait.quantity} of{" "}
              {wait.signal} {range(wait, wait.min, wait.max)}
              {wait.hold !== null && ` for ${brief(wait.hold)} s`}:{" "}
              <strong>{VERDICTS[wait.verdict]}</strong>, {waitResult(wait)}
            </li>
          ))}
        </ul>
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
                    {check.signal}
                    {check.capture && ` in the capture ${check.capture}`},{" "}
                    {QUANTITIES[check.quantity]}
                  </td>
                  <td>
                    {brief(check.from)} s
                    {!check.capture && ` to ${brief(check.to)} s`}
                  </td>
                  <td>{range(check, check.min, check.max)}</td>
                  <td>{measured(check)}</td>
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
          {run.variants.map(({ step, name, must, verdict, checks, waits }) => (
            <li key={`${step} ${name}`} data-verdict={verdict}>
              Step {step} with the model {name}:{" "}
              <strong>{VERDICTS[verdict]}</strong>
              {verdict !== "not_evaluated" && `, ${
                checks.some(({ measurements }) => measurements === 0)
                  ? "a measurement is missing"
                  : variantResult(must, verdict)
              }`}
              {waits.map(
                (wait) =>
                  `. Waiting at ${brief(wait.at)} s: ${waitResult(wait)}`,
              )}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
