import { useId, useState } from "react";

import { Field, Head, Locked, Messages, OutputSwitch, Notes } from "./Panel";
import { brief, frequency, FREQUENCY_DIGITS } from "./quantity";
import type { Instrument, Shape, Signal } from "./service";
import { describe, loadText, SHAPES, useGenerator } from "./signal";

/**
 * Panel of one function generator.
 *
 * @relation(OPS-004, OPS-005, INS-029, INS-031, SAF-014, scope=function)
 */
export function SignalPanel({ instrument }: { instrument: Instrument }) {
  const { limits, state } = instrument;
  const title = useId();
  const generator = useGenerator(instrument);
  const { draft, signal, enter } = generator;
  const [fileError, setFileError] = useState<string | null>(null);
  const { samples } = generator;
  const isOwn = generator.shape === "samples";

  return (
    <section
      className="panel"
      data-output={!generator.switchable || state?.output_on ? "on" : "off"}
      aria-labelledby={title}
    >
      <Head instrument={instrument} title={title} />

      <div className="display signal-display">
        <Curve signal={signal} samples={generator.waveform} />
        <div>
          <p>{signal ? describe(signal) : "Unknown signal"}</p>
          {signal && signal.shape !== "other" && (
            <p>
              {brief(signal.offset_volt - signal.peak_volt)} V to{" "}
              {brief(signal.offset_volt + signal.peak_volt)} V {loadText(limits)}
            </p>
          )}
          {signal && (
            <p>
              {signal.periods === null
                ? "Continuous"
                : `${signal.periods} ${signal.periods === 1 ? "period" : "periods"} after switching on`}
            </p>
          )}
        </div>
        <p className="time">
          {state && <>Read {new Date(state.time).toLocaleTimeString()}</>}
        </p>
      </div>

      <Messages instrument={instrument} />

      <form
        onSubmit={(event) => {
          setFileError(null);
          generator.set(event);
        }}
      >
        <ShapeField generator={generator} shapes={generator.shapes} />
        {isOwn && (
          <label className="field wide" data-entered={!!samples && !samples.set}>
            One period of the waveform
            <input
              type="file"
              accept=".csv,.txt,text/*"
              onChange={async (event) => {
                const file = event.target.files?.[0];
                if (file) setFileError(await generator.enterFile(file));
              }}
            />
            <small>
              {samples
                ? `${samples.file}, ${samples.values.length} samples${samples.set ? ", set" : ""}`
                : "Choose a file with one number between -1 and 1 per line. The amplitude scales them."}
            </small>
          </label>
        )}
        <SignalFields generator={generator} hints />
        <OffsetField generator={generator} />
        <Field
          label="Periods"
          unit=""
          entry={draft.periods}
          current={state ? (signal?.periods ?? null) : undefined}
          invalid={generator.periodsInvalid}
          fixed={false}
          hint="Empty: continuous"
          onChange={(periods) => enter({ periods })}
        />
        <button disabled={!generator.canSet}>Set</button>
        <button
          type="button"
          disabled={!generator.entered}
          onClick={() => {
            setFileError(null);
            generator.discard();
          }}
        >
          Discard
        </button>
        <p className="limits">
          Limit: every value of the signal within ±{brief(limits.volt)} V, {loadText(limits)}
        </p>
      </form>

      {(fileError ?? generator.error) && (
        <p className="warning" role="alert">
          {fileError ?? generator.error}
        </p>
      )}

      <Notes instrument={instrument} />
      <OutputSwitch instrument={instrument} output={generator} />
      <Locked instrument={instrument} output={generator} />
    </section>
  );
}

type Generator = ReturnType<typeof useGenerator>;

export function ShapeField(props: { generator: Generator; shapes: Shape[] }) {
  const { generator, shapes } = props;
  const { draft, signal, enter } = generator;
  return (
    <label className="field wide" data-entered={draft.shape !== null}>
      Shape
      <select
        aria-label="Shape"
        value={generator.shape ?? "other"}
        disabled={signal === undefined}
        onChange={(event) => enter({ shape: event.target.value as Shape })}
      >
        {(!generator.shape || !shapes.includes(generator.shape)) && (
          <option value={generator.shape ?? "other"} disabled>
            {SHAPES[generator.shape ?? "other"]}
          </option>
        )}
        {shapes.map((shape) => (
          <option key={shape} value={shape}>
            {SHAPES[shape]}
          </option>
        ))}
      </select>
      <small>
        {draft.shape !== null && signal ? `Now ${SHAPES[signal.shape].toLowerCase()}` : ""}
      </small>
    </label>
  );
}

export function OffsetField({ generator }: { generator: Generator }) {
  const { draft, signal, enter } = generator;
  return (
    <Field
      label="Offset"
      unit="V"
      entry={draft.offset}
      current={signal === undefined ? undefined : (signal?.offset_volt ?? null)}
      invalid={generator.offsetInvalid}
      fixed={false}
      hint=""
      onChange={(offset) => enter({ offset })}
    />
  );
}

/** The two fields that are also on the device of the test bench. */
export function SignalFields(props: {
  generator: Generator;
  /** There is space for them. */
  hints?: boolean;
}) {
  const { hints } = props;
  const { draft, signal, enter, hertzInvalid, peakInvalid } = props.generator;
  const known = signal !== undefined;
  return (
    <>
      <Field
        label="Frequency"
        digits={FREQUENCY_DIGITS}
        unit="Hz"
        entry={draft.hertz}
        current={known ? (signal?.hertz ?? null) : undefined}
        invalid={hertzInvalid}
        fixed={false}
        hint={hints && signal && signal.hertz >= 1000 ? frequency(signal.hertz) : ""}
        onChange={(hertz) => enter({ hertz })}
      />
      <Field
        label="Amplitude"
        unit="V"
        entry={draft.peak}
        current={known ? (signal?.peak_volt ?? null) : undefined}
        invalid={peakInvalid}
        fixed={false}
        hint={hints ? "Peak value" : ""}
        onChange={(peak) => enter({ peak })}
      />
    </>
  );
}

const WIDTH = 120;
const HEIGHT = 48;

/** One period between -1 and 1. */
const PERIODS: Partial<Record<Shape, number[]>> = {
  sine: Array.from({ length: 41 }, (_, i) => Math.sin((i / 40) * 2 * Math.PI)),
  square: [1, 1, -1, -1],
  triangle: [0, 1, 0, -1, 0],
  ramp: [-1, 1],
};
const SQUARE = [0, 0.5, 0.5, 1];

/** Two periods of the signal, as a symbol without a scale. */
export function Curve(props: { signal: Signal | null | undefined; samples?: number[] }) {
  const { signal, samples } = props;
  const all = signal?.shape === "samples" ? samples : signal && PERIODS[signal.shape];
  // More points than the picture is wide would not be seen.
  const step = Math.ceil((all?.length ?? 0) / (2 * WIDTH));
  const values = all?.filter((_, i) => i % step === 0);
  const points = [0, 1].flatMap((period) =>
    (values ?? []).map((value, i) => {
      const at = signal?.shape === "square" ? SQUARE[i]! : i / (values!.length - 1 || 1);
      const x = ((period + at) / 2) * WIDTH;
      return `${x.toFixed(1)},${(HEIGHT / 2 - value * (HEIGHT / 2 - 3)).toFixed(1)}`;
    }),
  );
  return (
    <svg className="curve" viewBox={`0 0 ${WIDTH} ${HEIGHT}`} aria-hidden="true">
      <polyline points={points.join(" ")} />
    </svg>
  );
}
