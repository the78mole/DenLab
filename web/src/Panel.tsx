import { useId, useState, type FormEvent } from "react";

import { brief, parse, show } from "./quantity";
import { command, type Instrument } from "./service";

const CONNECTION = {
  connecting: "Connecting",
  connected: "Connected",
  lost: "Connection lost",
  rejected: "Driver rejected",
};
const LAMPS = ["CV", "CC", "OVP", "OCP", "OPP"];

/**
 * Panel of one power supply.
 *
 * @relation(OPS-004, OPS-005, INS-012, SAF-014, SAF-015, scope=function)
 */
export function Panel({ instrument }: { instrument: Instrument }) {
  const { name, info, limits, state } = instrument;
  const title = useId();
  // What the user has entered but not set yet.
  const [volt, setVolt] = useState<string | null>(null);
  const [ampere, setAmpere] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const entered = volt !== null || ampere !== null;
  const voltValue = volt === null ? undefined : parse(volt, "V");
  const ampereValue = ampere === null ? undefined : parse(ampere, "A");
  const valid = voltValue !== null && ampereValue !== null;

  async function run(action: () => Promise<unknown>) {
    setError(null);
    try {
      await action();
    } catch (reason) {
      setError((reason as Error).message);
    }
  }
  async function change(action: () => Promise<unknown>) {
    setBusy(true);
    await run(action);
    setBusy(false);
  }
  function discard() {
    setVolt(null);
    setAmpere(null);
    setError(null);
  }
  function set(event: FormEvent) {
    event.preventDefault();
    if (busy || !entered || !state || !valid) return;
    void change(async () => {
      await command(name, "set", { volt: voltValue, ampere: ampereValue });
      // Keeps what was entered in the meantime.
      setVolt((now) => (now === volt ? null : now));
      setAmpere((now) => (now === ampere ? null : now));
    });
  }

  const output = state ? (state.output_on ? "on" : "off") : "unknown";
  const lit = [state?.regulation, state?.tripped].filter((lamp) => !!lamp);
  const lamps = [...LAMPS, ...lit.filter((lamp) => !LAMPS.includes(lamp!))];
  const limit = [
    `${brief(limits.volt)} V`,
    limits.ampere !== null && `${brief(limits.ampere)} A`,
    limits.watt !== null && `${brief(limits.watt)} W`,
  ].filter(Boolean);

  return (
    <section className="panel" data-output={output} aria-labelledby={title}>
      <header>
        <h2 id={title}>{name}</h2>
        <p>
          {info
            ? `${info.manufacturer} ${info.model} ${info.serial_number}`.trim()
            : "Unknown instrument"}
        </p>
        <p className="connection" data-connection={instrument.connection}>
          {CONNECTION[instrument.connection]}
        </p>
      </header>

      <div className="display">
        <p className="value">
          <span data-testid="volt">{show(state?.volt, 3)}</span> V
        </p>
        <p className="value">
          <span data-testid="ampere">{show(state?.ampere, 3)}</span> A
        </p>
        <p className="value small">
          <span data-testid="watt">{show(state?.watt, 2)}</span> W
        </p>
        <ul className="lamps" aria-label="Status">
          {lamps.map((lamp) => (
            <li
              key={lamp}
              className={lit.includes(lamp!) ? "lit" : undefined}
              data-protection={lamp !== "CV" && lamp !== "CC"}
              aria-hidden={!lit.includes(lamp!)}
            >
              {lamp}
            </li>
          ))}
        </ul>
        <p className="time">
          {state && (
            <>Measured {new Date(state.time).toLocaleTimeString()}</>
          )}
        </p>
      </div>

      {instrument.error && (
        <p className="warning">
          {instrument.error}
          {state === null && ". The output may still be on."}
        </p>
      )}
      {state?.tripped && (
        <p className="warning">
          {state.tripped} has switched off the output.
        </p>
      )}
      {instrument.warnings.map((warning) => (
        <p className="warning" key={warning}>
          {warning}
        </p>
      ))}

      <form onSubmit={set}>
        <Field
          label="Voltage"
          unit="V"
          entry={volt}
          current={state?.set_volt}
          invalid={voltValue === null}
          onChange={setVolt}
        />
        <Field
          label="Current"
          unit="A"
          entry={ampere}
          current={state?.set_ampere}
          invalid={ampereValue === null}
          onChange={setAmpere}
        />
        <button disabled={busy || !entered || !state || !valid}>Set</button>
        <button type="button" disabled={!entered} onClick={discard}>
          Discard
        </button>
        <p className="limits">Limits: {limit.join(", ")}</p>
      </form>

      {/* Shown before the output is switched on. */}
      {info?.output_stays_on && (
        <p className="note">
          The output stays on if the connection to this instrument is lost.
        </p>
      )}

      <div className="output">
        <p>
          Output <strong>{output}</strong>
        </p>
        <button
          type="button"
          className="on"
          disabled={busy || !state || state.output_on || entered}
          title={entered ? "Set or discard the entered values first" : undefined}
          onClick={() => change(() => command(name, "on"))}
        >
          On
        </button>
        {/* Always possible, also while another command is still running. */}
        <button
          type="button"
          className="off"
          onClick={() => run(() => command(name, "off"))}
        >
          Off
        </button>
      </div>

      {state?.controls_locked && (
        <p className="locked">
          DenLab has locked the controls on the instrument.{" "}
          <button
            type="button"
            disabled={busy}
            onClick={() => change(() => command(name, "release"))}
          >
            Release
          </button>
        </p>
      )}
      {error && (
        <p className="warning" role="alert">
          {error}
        </p>
      )}
    </section>
  );
}

function Field(props: {
  label: string;
  unit: string;
  entry: string | null;
  current: number | null | undefined;
  invalid: boolean;
  onChange: (entry: string | null) => void;
}) {
  const { label, unit, entry, current, invalid } = props;
  return (
    <label className="field" data-entered={entry !== null}>
      {label}
      <span>
        <input
          inputMode="decimal"
          autoComplete="off"
          aria-label={`${label} in ${unit}`}
          aria-invalid={invalid}
          value={entry ?? (current === undefined ? "" : brief(current))}
          disabled={current === undefined}
          onChange={(event) => props.onChange(event.target.value)}
          onKeyDown={(event) => event.key === "Escape" && props.onChange(null)}
        />
        {unit}
      </span>
      <small>
        {invalid
          ? `Not a value in ${unit}`
          : entry !== null && current !== undefined
            ? `Now ${brief(current)} ${unit}`
            : ""}
      </small>
    </label>
  );
}
