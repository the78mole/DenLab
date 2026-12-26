import { useEffect, useState } from "react";

import { Panel } from "./Panel";
import {
  post,
  useInstruments,
  useServiceInfo,
  type OffResult,
} from "./service";

/**
 * Web UI: a panel for every instrument in the setup.
 *
 * @relation(ARCH-003, OPS-004, scope=function)
 */
export function App() {
  const instruments = useInstruments();
  const service = useServiceInfo(instruments !== null);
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
        <AllOff someOn={!!instruments?.some((i) => i.state?.output_on)} />
      </header>
      <main>
        {instruments === null ? (
          <p className="warning" role="alert">
            No connection to the service. The state of all outputs is unknown.
            Any command of <code>denlab</code>, such as{" "}
            <code>denlab status</code>, starts the service.
          </p>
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
