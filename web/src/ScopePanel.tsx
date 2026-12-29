import { useId } from "react";

import { CONNECTION } from "./Panel";
import type { Instrument } from "./service";

/**
 * Panel of one oscilloscope. It only says whether the instrument is there.
 *
 * @relation(OPS-004, INS-025, scope=function)
 */
export function ScopePanel({ instrument }: { instrument: Instrument }) {
  const { name, info, error, connection } = instrument;
  const title = useId();
  return (
    <section className="panel" aria-labelledby={title}>
      <header>
        <h2 id={title}>{name}</h2>
        <p>
          {info
            ? `${info.manufacturer} ${info.model} ${info.serial_number}`.trim()
            : "Unknown instrument"}
        </p>
        <p className="connection" data-connection={connection}>
          {CONNECTION[connection]}
        </p>
      </header>
      {error && <p className="warning">{error}</p>}
      <p className="note">
        Oscilloscope. Signals are captured on the command line, for example:
      </p>
      <code>
        denlab capture {name} --channel 1 --time "500 us" -o capture.csv
      </code>
    </section>
  );
}
