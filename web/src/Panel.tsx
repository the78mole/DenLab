import { useId } from "react";

import { brief, show } from "./quantity";
import { isUnit, type Instrument } from "./service";
import { direction, heldText, limitLamp, limitsText, useSupply, type Output, type Supply } from "./supply";

export const CONNECTION = {
  connecting: "Connecting",
  connected: "Connected",
  lost: "Connection lost",
  rejected: "Driver rejected",
};
const LAMPS = ["CV", "CC", "OVP", "OCP", "OPP"];
const OF_UNITS = ["Delivers", "Absorbs", "At limit"];

/**
 * Panel of one power supply.
 *
 * @relation(OPS-004, OPS-005, INS-012, INS-018, INS-022, INS-023, SAF-014, SAF-015, SAF-017, SAF-018, scope=function)
 */
export function Panel({ instrument }: { instrument: Instrument }) {
  const { limits, state } = instrument;
  const title = useId();
  const supply = useSupply(instrument);
  const { busy, error, entered, valid } = supply;

  const lit = [state?.regulation, state?.tripped, direction(instrument), limitLamp(instrument)].filter((lamp) => !!lamp);
  const known = isUnit(instrument) ? [...LAMPS, ...OF_UNITS] : LAMPS;
  const lamps = [...known, ...lit.filter((lamp) => !known.includes(lamp!))];

  return (
    <section className="panel" data-output={!supply.switchable || state?.output_on ? "on" : "off"} aria-labelledby={title}>
      <Head instrument={instrument} title={title} />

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
              data-protection={!["CV", "CC", ...OF_UNITS].includes(lamp!)}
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

      <Messages instrument={instrument} />

      <form onSubmit={supply.set}>
        {heldText(instrument) && <p className="limits">{heldText(instrument)}</p>}
        <SetFields instrument={instrument} supply={supply} />
        <button disabled={busy || !entered || !state || !valid}>Set</button>
        <button type="button" disabled={!entered} onClick={supply.discard}>
          Discard
        </button>
        <p className="limits">Limits: {limitsText(limits)}</p>
      </form>

      <Notes instrument={instrument} />
      <OutputSwitch instrument={instrument} output={supply} />
      <Locked instrument={instrument} output={supply} />
      {error && (
        <p className="warning" role="alert">
          {error}
        </p>
      )}
    </section>
  );
}

/**
 * What the output is to hold: a voltage with a limit for the current, or a current with
 * limits for the voltage.
 *
 * @relation(INS-018, INS-023, SAF-027, scope=function)
 */
export function SetFields({ instrument, supply }: { instrument: Instrument; supply: Supply }) {
  const isOn = !!instrument.state?.output_on;
  return (
    <>
      {supply.canHold && (
        <label
          className="field mode"
          data-holds={supply.holds ? "current" : "voltage"}
          data-entered={supply.modeEntered}
        >
          Holds
          <select
            value={supply.holds ? "current" : "voltage"}
            disabled={!instrument.state || isOn || supply.busy}
            onChange={(event) => supply.chooseHolds(event.target.value === "current")}
          >
            <option value="voltage">Voltage</option>
            <option value="current">Current</option>
          </select>
          <small>{isOn ? "Only while off" : ""}</small>
        </label>
      )}
      {!supply.holds && <Field label="Voltage" unit="V" {...supply.volt} />}
      <Field label="Current" unit="A" {...supply.ampere} />
      {supply.holds && (
        <>
          <Field label="Highest voltage" unit="V" {...supply.highest} />
          <Field label="Lowest voltage" unit="V" {...supply.lowest} />
        </>
      )}
    </>
  );
}

/** Name, model and connection of an instrument. */
export function Head({ instrument, title }: { instrument: Instrument; title: string }) {
  const { name, info } = instrument;
  return (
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
  );
}

/** Errors, protections and warnings. */
export function Messages({ instrument }: { instrument: Instrument }) {
  const { state } = instrument;
  return (
    <>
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
    </>
  );
}

export function Notes({ instrument }: { instrument: Instrument }) {
  // Shown before the output is switched on.
  return instrument.notes.map((note) => (
    <p className="note" key={note}>
      {note}
    </p>
  ));
}

/** @relation(SAF-017, SAF-018, scope=function) */
export function OutputSwitch(props: { instrument: Instrument; output: Output }) {
  const { output } = props;
  const { state } = props.instrument;
  const text = !output.switchable
    ? "may be on, DenLab cannot switch it"
    : state
      ? state.output_on
        ? "on"
        : "off"
      : "unknown";
  return (
    <div className="output">
      <p className={output.switchable ? undefined : "wide"}>
        Output <strong>{text}</strong>
      </p>
      {output.switchable && (
        <>
        <button
          type="button"
          className="on"
          disabled={!output.canSwitchOn}
          title={output.entered ? "Set or discard the entered values first" : undefined}
          onClick={output.on}
        >
          On
        </button>
        {/* Always possible, also while another command is still running. */}
        <button
          type="button"
          className="off"
          onClick={output.off}
        >
          Off
        </button>
        {output.together && (
          <p className="wide">Only switches together with {output.together}</p>
        )}
        </>
      )}
    </div>
  );
}

/** @relation(INS-012, scope=function) */
export function Locked({ instrument, output }: { instrument: Instrument; output: Output }) {
  return (
    instrument.state?.controls_locked && (
      <p className="locked">
        DenLab has locked the controls on the instrument.{" "}
        <button
          type="button"
          disabled={output.busy}
          onClick={output.release}
        >
          Release
        </button>
      </p>
    )
  );
}

export function Field(props: {
  /** That the current value is shown with. */
  digits?: number;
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
          aria-label={unit ? `${label} in ${unit}` : label}
          aria-invalid={invalid}
          value={entry ?? (current == null ? "" : brief(current, props.digits))}
          placeholder={current === null ? "–" : undefined}
          disabled={fixed || current === undefined}
          onChange={(event) => props.onChange(event.target.value)}
          onKeyDown={(event) => event.key === "Escape" && props.onChange(null)}
        />
        {unit}
      </span>
      <small>
        {invalid
          ? unit
            ? `Not a value in ${unit}`
            : "Not a number above 0"
          : entry !== null && current !== undefined
            ? `Now ${brief(current, props.digits)} ${unit}`
            : hint}
      </small>
    </label>
  );
}
