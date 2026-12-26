import { useEffect, useState } from "react";

import { Bench } from "./Bench";
import { Panel } from "./Panel";
import {
  post,
  useInstruments,
  useServiceInfo,
  useSetup,
  type OffResult,
} from "./service";

/**
 * Web UI: the setup as a test bench, or a panel for every instrument.
 *
 * @relation(ARCH-003, OPS-004, scope=function)
 */
export function App() {
  const instruments = useInstruments();
  const service = useServiceInfo(instruments !== null);
  const setup = useSetup(instruments !== null);
  const [chosen, setChosen] = useState<"bench" | "panels" | null>(null);
  // The panels are easier to use on a small screen.
  const connected = !!setup && Object.keys(setup.connections).length > 0;
  const view =
    chosen ?? (connected && window.innerWidth >= 900 ? "bench" : "panels");
  return (
    <>
      <header className="top">
        <h1>DenLab</h1>
        {service && (
          <p>
            {service.setup}
            {service.setup_changed &&
              " (changed since the start of the service, restart it to apply)"}
          </p>
        )}
        <div className="views" role="group" aria-label="View">
          {(["bench", "panels"] as const).map((name) => (
            <button
              key={name}
              type="button"
              aria-pressed={view === name}
              onClick={() => setChosen(name)}
            >
              {name === "bench" ? "Test bench" : "Panels"}
            </button>
          ))}
        </div>
        <AllOff someOn={!!instruments?.some((i) => i.state?.output_on)} />
      </header>
      <main className={instruments && setup && view === "bench" ? "bench" : ""}>
        {instruments === null ? (
          <p className="warning" role="alert">
            No connection to the service. The state of all outputs is unknown.
            Any command of <code>denlab</code>, such as{" "}
            <code>denlab status</code>, starts the service.
          </p>
        ) : view === "bench" && setup ? (
          <Bench instruments={instruments} setup={setup} />
        ) : (
          instruments.map((instrument) => (
            <Panel key={instrument.name} instrument={instrument} />
          ))
        )}
      </main>
    </>
  );
}

const DONE = "All outputs are off.";

/** @relation(SAF-004, SAF-006, scope=function) */
function AllOff({ someOn }: { someOn: boolean }) {
  const [message, setMessage] = useState<string | null>(null);
  // Someone has switched an output on again.
  useEffect(() => {
    if (someOn) setMessage((now) => (now === DONE ? null : now));
  }, [someOn]);
  useEffect(() => {
    if (message !== DONE) return;
    const timer = setTimeout(() => setMessage(null), 5000);
    return () => clearTimeout(timer);
  }, [message]);
  async function off() {
    setMessage(null);
    try {
      const { outputs } = await post<{ outputs: OffResult[] }>("all-off");
      const on = outputs.filter((output) => !output.off);
      setMessage(
        on.length === 0
          ? DONE
          : on
              .map(({ name, detail }) => `${name} may still be on: ${detail}`)
              .join("\n"),
      );
    } catch (reason) {
      const { message } = reason as Error;
      setMessage(`Outputs may still be on. ${message}`);
    }
  }
  return (
    <div className="all-off">
      <button type="button" className="off" onClick={off}>
        All Outputs Off
      </button>
      <small>No emergency stop. It does not replace protection in hardware.</small>
      <p role="status">{message}</p>
    </div>
  );
}
