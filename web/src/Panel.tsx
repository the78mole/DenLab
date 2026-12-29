import { useId } from "react";

import { brief, show } from "./quantity";
import type { Instrument } from "./service";
import { limitsText, useSupply } from "./supply";

export const CONNECTION = {
  connecting: "Connecting",
  connected: "Connected",
  lost: "Connection lost",
  rejected: "Driver rejected",
};
const LAMPS = ["CV", "CC", "OVP", "OCP", "OPP"];

/**
 * Panel of one power supply.
 *
 * @relation(OPS-004, OPS-005, INS-012, INS-018, SAF-014, SAF-015, SAF-017, SAF-018, scope=function)
 */
export function Panel({ instrument }: { instrument: Instrument }) {
  const { name, info, limits, state } = instrument;
  const title = useId();
  const supply = useSupply(instrument);
  const { volt, ampere, busy, error, entered, valid } = supply;

  const output = !supply.switchable
    ? "may be on, DenLab cannot switch it"
    : state
      ? state.output_on
        ? "on"
        : "off"
      : "unknown";
  const lit = [state?.regulation, state?.tripped].filter((lamp) => !!lamp);
  const lamps = [...LAMPS, ...lit.filter((lamp) => !LAMPS.includes(lamp!))];

  return (
    <section className="panel" data-output={supply.switchable ? output : "on"} aria-labelledby={title}>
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

      <form onSubmit={supply.set}>
        <Field
          label="Voltage"
          unit="V"
          entry={volt}
          current={state?.set_volt}
          invalid={supply.voltInvalid}
          fixed={supply.voltFixed}
          hint={supply.voltHint}
          onChange={supply.enterVolt}
        />
        <Field
          label="Current"
          unit="A"
          entry={ampere}
          current={state?.set_ampere}
          invalid={supply.ampereInvalid}
          fixed={supply.ampereFixed}
          hint={supply.ampereHint}
          onChange={supply.enterAmpere}
        />
        <button disabled={busy || !entered || !state || !valid}>Set</button>
        <button type="button" disabled={!entered} onClick={supply.discard}>
          Discard
        </button>
        <p className="limits">Limits: {limitsText(limits)}</p>
      </form>

      {/* Shown before the output is switched on. */}
      {info?.output_stays_on && (
        <p className="note">
          The output stays on if the connection to this instrument is lost.
        </p>
      )}

      <div className="output">
        <p className={supply.switchable ? undefined : "wide"}>
          Output <strong>{output}</strong>
        </p>
        {supply.switchable && (
          <>
          <button
            type="button"
            className="on"
            disabled={!supply.canSwitchOn}
            title={entered ? "Set or discard the entered values first" : undefined}
            onClick={supply.on}
          >
            On
          </button>
          {/* Always possible, also while another command is still running. */}
          <button
            type="button"
            className="off"
            onClick={supply.off}
          >
            Off
          </button>
          {supply.together && (
            <p className="wide">Only switches together with {supply.together}</p>
          )}
          </>
        )}
      </div>

      {state?.controls_locked && (
        <p className="locked">
          DenLab has locked the controls on the instrument.{" "}
          <button
            type="button"
            disabled={busy}
            onClick={supply.release}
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

export function Field(props: {
  label: string;
  unit: string;
  entry: string | null;
  current: number | null | undefined;
  invalid: boolean;
  /** DenLab cannot set it. */
  fixed: boolean;
  hint: string;
  onChange: (entry: string | null) => void;
}) {
  const { label, unit, entry, current, invalid, fixed, hint } = props;
  return (
    <label className="field" data-entered={entry !== null}>
      {label}
      <span>
        <input
          inputMode="decimal"
          autoComplete="off"
          aria-label={`${label} in ${unit}`}
          aria-invalid={invalid}
          value={entry ?? (current == null ? "" : brief(current))}
          placeholder={current === null ? "–" : undefined}
          disabled={fixed || current === undefined}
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
            : hint}
      </small>
    </label>
  );
}
