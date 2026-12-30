import { createContext, useContext, type Dispatch, type FormEvent, type SetStateAction } from "react";

import { brief, frequency, parse } from "./quantity";
import { generate, type Generate, type Instrument, type Shape, type Signal } from "./service";
import { useOutput } from "./supply";

export const SHAPES: Record<Shape, string> = {
  sine: "Sine",
  square: "Square",
  triangle: "Triangle",
  ramp: "Ramp",
  samples: "Own waveform",
  other: "Unknown",
};

/** Such as "Sine, 1 kHz, amplitude 5 V, offset 1 V". */
export const describe = ({ shape, hertz, peak_volt, offset_volt }: Signal) =>
  `${SHAPES[shape]}, ${frequency(hertz)}, amplitude ${brief(peak_volt)} V` +
  (offset_volt === 0 ? "" : `, offset ${brief(offset_volt)} V`);

/** The same for little space, such as "sine 1 kHz, 5 V peak". */
export const describeBriefly = ({ shape, hertz, peak_volt }: Signal) =>
  `${SHAPES[shape].toLowerCase()} ${frequency(hertz)}, ${brief(peak_volt)} V peak`;

/** What all voltages of a function generator apply to. */
export const loadText = ({ load_ohm }: Instrument["limits"]) =>
  load_ohm === null ? "without a load" : `with a load of ${brief(load_ohm)} Ohm`;

/** One period of an own waveform. */
interface Samples {
  file: string;
  values: number[];
  /** The signal of the instrument after they were set. `null`: not set yet. */
  set: Signal | null;
}

/** What the user has entered but not set yet. `null`: nothing. */
interface Draft {
  shape: Shape | null;
  hertz: string | null;
  peak: string | null;
  offset: string | null;
  /** Empty: continuous. */
  periods: string | null;
  /** Stays after it was set, because the service needs it again with every change. */
  samples: Samples | null;
}
export type SignalDrafts = Record<string, Draft>;
const NOTHING: Draft = {
  shape: null,
  hertz: null,
  peak: null,
  offset: null,
  periods: null,
  samples: null,
};

/** By instrument, so that all views show and check the same entries. */
export const SignalDraftsContext = createContext<
  [SignalDrafts, Dispatch<SetStateAction<SignalDrafts>>]
>([{}, () => {}]);

/** What sets a signal, see `CommandContext`. */
export const GenerateContext =
  createContext<(...args: Parameters<typeof generate>) => Promise<Pick<Instrument, "state">>>(
    generate,
  );

/** Reads a file with one number between -1 and 1 per line, or says what is wrong. */
export function parseSamples(text: string): number[] | string {
  const words = text.split(/[\s,;]+/).filter(Boolean);
  const wrong = words.find((word) => !(Math.abs(Number(word)) <= 1));
  if (wrong !== undefined) {
    return `The file must contain numbers between -1 and 1, but it has "${wrong.slice(0, 20)}".`;
  }
  return words.length < 2 ? "The file needs at least two numbers." : words.map(Number);
}

const sameSignal = (a: Signal | null | undefined, b: Signal) =>
  !!a && (Object.keys(b) as (keyof Signal)[]).every((key) => a[key] === b[key]);

/** Number of periods. `undefined`: not valid. */
function parsePeriods(text: string): number | null | undefined {
  if (text.trim() === "") return null;
  const periods = /^\s*\d+\s*$/.test(text) ? Number(text) : 0;
  return periods > 0 && periods < 2 ** 32 ? periods : undefined;
}

/**
 * Entries and commands for one function generator, the same in every view.
 *
 * @relation(INS-031, scope=function)
 */
export function useGenerator(instrument: Instrument) {
  const { name, state, ratings } = instrument;
  const [drafts, setDrafts] = useContext(SignalDraftsContext);
  const toInstrument = useContext(GenerateContext);
  const draft = drafts[name] ?? NOTHING;
  const change = (update: (now: Draft) => Partial<Draft>) =>
    setDrafts((all) => {
      const now = all[name] ?? NOTHING;
      return { ...all, [name]: { ...now, ...update(now) } };
    });

  const isNew = !!draft.samples && !draft.samples.set;
  // If someone else has set an own waveform, nobody here knows its samples.
  const isOther =
    !isNew &&
    state?.signal?.shape === "samples" &&
    !sameSignal(draft.samples?.set, state.signal);
  const samples = isOther ? null : draft.samples;
  const entered =
    [draft.shape, draft.hertz, draft.peak, draft.offset, draft.periods].some(
      (entry) => entry !== null,
    ) || isNew;
  const output = useOutput(instrument, entered);

  // `undefined`: nobody knows it. `null`: what was entered is not valid.
  const signal = state?.signal;
  const shape = draft.shape ?? signal?.shape;
  const hertz = draft.hertz === null ? signal?.hertz : parse(draft.hertz, "Hz");
  const peak_volt = draft.peak === null ? signal?.peak_volt : parse(draft.peak, "V");
  const offset_volt =
    draft.offset === null ? signal?.offset_volt : parse(draft.offset, "V", true);
  const periods =
    draft.periods === null ? (signal?.periods ?? null) : parsePeriods(draft.periods);

  /** The whole signal, if everything is known and valid. */
  function wanted(): Generate | null {
    if (!shape || shape === "other" || !hertz) return null;
    if (peak_volt == null || offset_volt == null || periods === undefined) return null;
    if (shape === "samples" && !samples) return null;
    const own = shape === "samples" && samples ? { samples: samples.values } : {};
    // So that a value somebody else has just changed does not come back.
    const based = signal && signal.shape !== "other" ? { based_on: signal } : {};
    return { shape, hertz, peak_volt, offset_volt, periods, ...own, ...based };
  }
  const next = wanted();

  function set(event: FormEvent) {
    event.preventDefault();
    if (output.busy || !entered || !state || !next) return;
    void output.runAlone(async () => {
      const answer = await toInstrument(name, next);
      // Keeps what was entered in the meantime.
      change((now) => ({
        shape: now.shape === draft.shape ? null : now.shape,
        hertz: now.hertz === draft.hertz ? null : now.hertz,
        peak: now.peak === draft.peak ? null : now.peak,
        offset: now.offset === draft.offset ? null : now.offset,
        periods: now.periods === draft.periods ? null : now.periods,
        samples:
          now.samples === samples && samples && shape === "samples"
            ? { ...samples, set: answer.state?.signal ?? null }
            : now.samples,
      }));
    });
  }

  return {
    ...output,
    draft,
    signal,
    shape,
    shapes: ratings?.signals?.shapes.length
      ? ratings.signals.shapes
      : (Object.keys(SHAPES) as Shape[]).filter((shape) => shape !== "other"),
    /** Own waveform that the instrument has, if it is known. */
    waveform: samples?.set ? samples.values : undefined,
    samples,
    /** Every change needs the file again. */
    needsFile: shape === "samples" && !samples && entered,
    hertzInvalid: hertz === null || hertz === 0,
    peakInvalid: peak_volt === null,
    offsetInvalid: offset_volt === null,
    periodsInvalid: periods === undefined,
    canSet: !output.busy && entered && !!state && !!next,
    enter: (entries: Partial<Draft>) => change(() => entries),
    enterFile: async (file: File) => {
      const values = parseSamples(await file.text());
      if (typeof values === "string") return values;
      change(() => ({ samples: { file: file.name, values, set: null }, shape: "samples" }));
      return null;
    },
    set,
    discard: () => {
      change(() => NOTHING);
      output.clearError();
    },
  };
}
