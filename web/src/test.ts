/**
 * Test files in the editor, `core/src/test_file.rs`. Values keep their unit,
 * such as `12 V`, because the service writes them in the base unit. Only a
 * frequency and a short time have a prefix.
 */
import { parse, type Unit } from "./quantity";
import { INPUTS, split } from "./layout";
import type { Generate, Setup, Shape, Signal as Waveform } from "./service";

export interface Test {
  name: string;
  steps: Step[];
}

export interface Step {
  name: string;
  duration: string;
  signals: Record<string, Signal>;
  /** Where the step waits for a measured value, in the order of time. */
  wait_until?: Wait[];
  expected?: Expected[];
  /** What an oscilloscope captures. */
  captures?: Record<string, Capture>;
  /**
   * The device under test in a simulation. Empty: nothing is connected.
   * Without it, a simulation does not evaluate the expected values.
   */
  model?: Record<string, Model>;
  /** Other models, with which the step must pass or fail. */
  variants?: Record<string, Variant>;
}

export interface Variant {
  must: "pass" | "fail";
  model: Record<string, Model>;
}

export type Model =
  | { type: "load"; hi: string; lo: string; resistance: string }
  | { type: "amplifier"; signal: string; hi: string; lo: string; gain: number };

export interface Range {
  min?: string;
  max?: string;
}

export interface Expected {
  signal: string;
  from: string;
  to: string;
  voltage?: Range;
  current?: Range;
}

/** The step waits until one of the two is within its range. */
export interface Wait {
  at: string;
  signal: string;
  voltage?: Range;
  current?: Range;
  /** How long without interruption. */
  for?: string;
  timeout: string;
}

/** Starts something together with a signal, `Sync` in `core/src/test_file.rs`. */
export interface Sync {
  signal: string;
  delay?: string;
  max_time_error?: string;
}

export interface Capture {
  /** Missing with `sync`, until `timed` adds it. */
  at?: string;
  sync?: Sync;
  time_per_div: string;
  channels: Record<string, Channel>;
  trigger?: { channel: string; level: string; edge: "rising" | "falling"; timeout: string };
  instrument?: string;
}

export interface Channel {
  hi: string;
  lo: string;
  volt_per_div: string;
  /** Limits by quantity, such as `peak_to_peak`. */
  expected?: Record<string, Range>;
}

export interface Signal {
  type: "dc_supply" | "waveform";
  hi: string;
  lo: string;
  instrument?: string;
  /** The times of the events then count from the start of this signal. */
  sync?: Sync;
  events: Event[];
}

export interface Event {
  at: string;
  voltage?: string;
  current_limit?: string;
  /** This and the next three belong to a waveform. */
  shape?: Shape;
  frequency?: string;
  amplitude?: string;
  offset?: string;
  output?: boolean;
  /** Not stated: step. */
  transition?: "step" | "linear";
}

/** Number of a value that the service has written, such as `0.5 A`. */
export const number = (value: string) => parseFloat(value);
/** The service also rounds to 1e-6. */
export const withUnit = (value: number, unit: Unit) =>
  `${Number(value.toFixed(6))} ${unit}`;

/** What an event sets. Values that are not known are not part of it. */
export const asSettings = (volt?: number | null, ampere?: number | null) => ({
  ...(volt != null && { voltage: withUnit(volt, "V") }),
  ...(ampere != null && { current_limit: withUnit(ampere, "A") }),
});

/** What an event sets to get from one waveform to another. */
export function asWaveform(wanted: Generate, now: Waveform | null) {
  const { shape, hertz, peak_volt, offset_volt } = wanted;
  return {
    ...(shape !== now?.shape && { shape }),
    ...(hertz !== now?.hertz && { frequency: withUnit(hertz, "Hz") }),
    ...(peak_volt !== now?.peak_volt && { amplitude: withUnit(peak_volt, "V") }),
    ...(offset_volt !== (now?.offset_volt ?? 0) && { offset: withUnit(offset_volt, "V") }),
  };
}

export const newTest = (): Test => ({ name: "New test", steps: [newStep()] });
export const newStep = (): Step => ({
  name: "New step",
  duration: "10 s",
  signals: {},
});

export interface Settings {
  /** `null` before the first event that states it. */
  volt: number | null;
  ampere: number | null;
  on: boolean;
  /** `null` before shape, frequency and amplitude are stated. */
  waveform: Waveform | null;
  /** End of the ramp that is running, in seconds. */
  rampUntil: number | null;
}

type Setting = "voltage" | "current_limit";

/** Value at a time and the end of the ramp that is running. */
function valueAt(events: Event[], setting: Setting, time: number) {
  const stated = events.filter((event) => event[setting] !== undefined);
  const next = stated.findIndex((event) => number(event.at) > time);
  const last = stated[(next < 0 ? stated.length : next) - 1];
  if (!last) return { value: null, until: null };
  const from = number(last.at);
  const old = number(last[setting]!);
  const target = stated[next];
  if (target?.transition !== "linear") return { value: old, until: null };
  const until = number(target.at);
  const part = (time - from) / (until - from);
  return { value: old + part * (number(target[setting]!) - old), until };
}

/**
 * What applies at a time, the same as `Signal::settings` in the service.
 *
 * @relation(TST-030, TST-032, scope=function)
 */
export function settingsAt(signal: Signal | undefined, time: number): Settings {
  const events = signal?.events ?? [];
  const volt = valueAt(events, "voltage", time);
  const ampere = valueAt(events, "current_limit", time);
  const switched = events.filter(
    ({ at, output }) => output !== undefined && number(at) <= time,
  );
  const last = <K extends "shape" | "frequency" | "amplitude" | "offset">(setting: K) =>
    events.findLast((event) => event[setting] !== undefined && number(event.at) <= time)?.[
      setting
    ];
  const [shape, frequency, amplitude] = [last("shape"), last("frequency"), last("amplitude")];
  return {
    waveform:
      shape && frequency && amplitude
        ? {
            shape,
            hertz: parse(frequency, "Hz") ?? 0,
            peak_volt: number(amplitude),
            offset_volt: number(last("offset") ?? "0 V"),
            periods: null,
            sample_count: 0,
          }
        : null,
    volt: volt.value,
    ampere: ampere.value,
    on: switched.at(-1)?.output ?? false,
    rampUntil:
      volt.until === null && ampere.until === null
        ? null
        : Math.max(volt.until ?? 0, ampere.until ?? 0),
  };
}

export const eventAt = (signal: Signal | undefined, time: number) =>
  signal?.events.find(({ at }) => number(at) === time);

/** Whether another value of the event comes before it, so that a ramp can start there. */
export function canRamp(signal: Signal, event: Event): boolean {
  const before = signal.events.slice(0, signal.events.indexOf(event));
  const settings = (["voltage", "current_limit"] as const).filter(
    (setting) => event[setting] !== undefined,
  );
  return (
    settings.length > 0 &&
    settings.every((setting) => before.some((e) => e[setting] !== undefined))
  );
}

/**
 * The signal with new settings from this time on. In a ramp, the new event is
 * a point of the ramp, so that it does not become a step. An event that already
 * steps to a value keeps its transition, which counts for both values.
 *
 * @relation(TST-031, scope=function)
 */
export function change(
  signal: Signal,
  time: number,
  settings: Omit<Event, "at">,
): Signal {
  const old = eventAt(signal, time);
  const inRamp = (["voltage", "current_limit"] as const).some(
    (setting) =>
      settings[setting] !== undefined &&
      valueAt(signal.events, setting, time).until !== null,
  );
  const steps = old?.voltage !== undefined || old?.current_limit !== undefined;
  const event: Event = {
    ...(old ?? { at: withUnit(time, "s") }),
    ...(inRamp && !steps && { transition: "linear" }),
    ...settings,
  };
  const events = [...signal.events.filter((e) => e !== old), event];
  events.sort((a, b) => number(a.at) - number(b.at));
  return { ...signal, events };
}

/** The instrument that provides a signal, the same as in the service. */
export function instrumentOf(
  signal: Pick<Signal, "type" | "hi" | "lo" | "instrument">,
  names: string[],
  setup: Setup,
): string | undefined {
  const connected = providers(signal, names, setup);
  if (signal.instrument !== undefined) {
    return connected.find((name) => name === signal.instrument);
  }
  return connected.length === 1 ? connected[0] : undefined;
}

/** Terminals of the instrument for `hi` and `lo`. */
const TERMINALS = { dc_supply: ["+", "-"], waveform: ["OUT", "GND"] } as const;

/** Whether a terminal in a test is the one of an instrument, or in the same net. */
const isJoined = (terminal: string, own: string, names: string[], setup: Setup) =>
  names.includes(split(terminal).part)
    ? terminal === own
    : Object.values(setup.connections).some(
        (net) => net.includes(own) && net.includes(terminal),
      );

function providers(
  { type, hi, lo }: Pick<Signal, "type" | "hi" | "lo">,
  names: string[],
  setup: Setup,
) {
  const [plus, minus] = TERMINALS[type];
  return names.filter(
    (name) =>
      isJoined(hi, `${name}.${plus}`, names, setup) &&
      isJoined(lo, `${name}.${minus}`, names, setup),
  );
}

/** Whether an oscilloscope makes a capture. `names` are those of all instruments. */
export function captures(
  scope: string,
  capture: Capture,
  names: string[],
  setup: Setup,
): boolean {
  if (capture.instrument !== undefined) return capture.instrument === scope;
  const joined = (terminal: string, own: string) =>
    isJoined(terminal, `${scope}.${own}`, names, setup);
  return Object.values(capture.channels).every(
    ({ hi, lo }) =>
      joined(lo, "GND") && INPUTS.some((own) => own !== "GND" && joined(hi, own)),
  );
}

/** A short time that the service has written, such as `500 us`, in seconds. */
export const parseShortTime = (text = "0 s") =>
  text.endsWith("ns") ? number(text) * 1e-9 : (parse(text, "s") ?? 0);

/** When something starts, such as `500 us after input`. */
export const describeSync = ({ signal, delay }: Sync) =>
  parseShortTime(delay) > 0 ? `${delay} after ${signal}` : `with ${signal}`;

/** Time in the step at which a signal is switched on, `null` if that is unknown. */
function startOf(step: Step, name: string, followed = 0): number | null {
  const signal = step.signals[name];
  if (!signal || followed > Object.keys(step.signals).length) return null;
  if (!signal.sync) {
    const event = signal.events.find(({ output }) => output);
    return event ? number(event.at) : null;
  }
  const start = startOf(step, signal.sync.signal, followed + 1);
  return start === null ? null : start + parseShortTime(signal.sync.delay);
}

/** Time in the step from which the times of a signal count. */
const zeroOf = (step: Step, name: string) =>
  step.signals[name]?.sync ? (startOf(step, name) ?? 0) : 0;

const later = (by: number) => (event: Event) => ({
  ...event,
  at: withUnit(number(event.at) + by, "s"),
});

/**
 * The step with the times that the timeline shows, also for what starts together
 * with a signal.
 *
 * @relation(SYN-011, scope=function)
 */
export function timed(step: Step): Step {
  const signals = Object.entries(step.signals).map(([name, signal]) => {
    const events = signal.events.map(later(zeroOf(step, name)));
    return [name, signal.sync ? { ...signal, events } : signal];
  });
  const captures = Object.entries(step.captures ?? {}).map(([name, capture]) => {
    const { at, sync } = capture;
    const start = sync ? (startOf(step, sync.signal) ?? 0) + parseShortTime(sync.delay) : 0;
    return [name, { ...capture, at: at ?? withUnit(start, "s") }];
  });
  return {
    ...step,
    signals: Object.fromEntries(signals),
    ...(step.captures && { captures: Object.fromEntries(captures) }),
  };
}

/** The signal `name` after a change that was made with the times of the timeline. */
export function untimed(step: Step, name: string, update: (signal: Signal) => Signal) {
  const old = step.signals[name]!;
  if (!old.sync) return update(old);
  const zero = zeroOf(step, name);
  const shown = old.events.map(later(zero));
  const own = (event: Event) => {
    // An unchanged time must not be rounded.
    const same = shown.findIndex(({ at }) => at === event.at);
    const at = Math.max(0, number(event.at) - zero);
    return { ...event, at: old.events[same]?.at ?? withUnit(at, "s") };
  };
  const signal = update({ ...old, events: shown });
  return { ...signal, events: signal.events.map(own) };
}

/** Time in the step before which a signal cannot change, as the timeline shows it. */
export const earliest = (step: Step, name: string) =>
  number(withUnit(zeroOf(step, name), "s"));

/**
 * The step in which a signal starts with another one, or at its own time again.
 * It stays where it is on the timeline if it does not start together.
 *
 * @relation(SYN-011, scope=function)
 */
export function withSync(step: Step, name: string, sync: Sync | null): Step {
  const { sync: _, ...signal } = timed(step).signals[name]!;
  if (!sync) return { ...step, signals: { ...step.signals, [name]: signal } };
  const first = Math.max(0, signal.events.findIndex(({ output }) => output));
  // Its first event switches it on, with all that was stated before.
  const { transition: __, ...start } = Object.assign({}, ...signal.events.slice(0, first + 1));
  const events = [start, ...signal.events.slice(first + 1)].map(later(-number(start.at ?? "0 s")));
  return { ...step, signals: { ...step.signals, [name]: { ...signal, sync, events } } };
}

/**
 * The step in which nothing starts together with `name` any more. Signals stay
 * where the timeline shows them. A capture shows the same time as before if all
 * signals are on by then, otherwise it begins later: without `sync`, a simulated
 * one takes the signals as they are at its beginning.
 */
function withoutSyncs(step: Step, name: string): Step {
  const freed = Object.keys(step.signals)
    .filter((other) => step.signals[other]!.sync?.signal === name)
    .reduce((step, other) => withSync(step, other, null), step);
  const shown = timed(step).captures;
  const captures = Object.entries(step.captures ?? {}).map(([key, capture]) => {
    const { sync, ...rest } = capture;
    if (sync?.signal !== name) return [key, capture];
    // With `sync`, the start is in the middle of the screen of 10 divisions.
    const half = 5 * parseShortTime(capture.time_per_div);
    const middle = number(shown![key]!.at!);
    const starts = Object.keys(step.signals)
      .filter((other) => other !== name)
      .map((other) => startOf(freed, other) ?? 0)
      .filter((start) => start < middle + half);
    const start = Math.max(0, middle - half, ...starts);
    // Rounded up, because a signal can start between two times that are shown.
    const at = Math.ceil(Number((start * 1e6).toFixed(3))) / 1e6;
    return [key, { at: withUnit(at, "s"), ...rest }];
  });
  return { ...freed, ...(step.captures && { captures: Object.fromEntries(captures) }) };
}

/** Whether `name` starts with `other`, perhaps through more signals. */
export function follows(step: Step, name: string, other: string): boolean {
  const seen = new Set<string>();
  for (let now: string | undefined = name; now && !seen.has(now); ) {
    if (now === other) return true;
    seen.add(now);
    now = step.signals[now]?.sync?.signal;
  }
  return false;
}

/** What a capture does, in words. */
export function describeCapture({ channels, time_per_div, trigger, sync }: Capture): string {
  const names = Object.keys(channels).join(", ");
  const start = sync
    ? describeSync(sync)
    : trigger
      ? `when ${trigger.channel} crosses ${trigger.level} ${trigger.edge}`
      : "at once";
  return `${names}, ${time_per_div} per division, starts ${start}`;
}

/** Times of the captures, in their order. */
export const captureTimes = (step: Step): [string, Capture][] =>
  Object.entries(step.captures ?? {}).sort(
    ([, a], [, b]) => number(a.at ?? "0 s") - number(b.at ?? "0 s"),
  );

export function withoutCapture(step: Step, name: string): Step {
  const { [name]: _, ...others } = step.captures ?? {};
  const { captures: __, ...rest } = step;
  return Object.keys(others).length > 0 ? { ...rest, captures: others } : rest;
}

/** Signal of an instrument in a step with its name. */
export function signalOf(
  step: Step,
  instrument: string,
  names: string[],
  setup: Setup,
): [string, Signal] | undefined {
  return Object.entries(step.signals).find(
    ([, signal]) => instrumentOf(signal, names, setup) === instrument,
  );
}

/** A signal without events at the terminals that an instrument is joined to. */
export function newSignal(
  instrument: string,
  names: string[],
  setup: Setup,
  type: Signal["type"] = "dc_supply",
): Signal {
  const terminal = (own: string) =>
    Object.values(setup.connections)
      .find((net) => net.includes(own))
      ?.find((other) => other.startsWith("dut.")) ?? own;
  const [plus, minus] = TERMINALS[type];
  const hi = terminal(`${instrument}.${plus}`);
  const lo = terminal(`${instrument}.${minus}`);
  const several = providers({ type, hi, lo }, names, setup).length > 1;
  return {
    type,
    hi,
    lo,
    ...(several && { instrument }),
    events: [],
  };
}

/**
 * The step with another signal of an instrument. Without events, it is gone
 * together with what the step says about it.
 */
export function withSignal(
  step: Step,
  instrument: string,
  names: string[],
  setup: Setup,
  update: (signal: Signal) => Signal,
  type?: Signal["type"],
): Step {
  const old = signalOf(step, instrument, names, setup);
  let name = old?.[0] ?? instrument;
  if (!old) {
    for (let i = 2; name in step.signals; i++) name = `${instrument} ${i}`;
  }
  const signal = update(old?.[1] ?? newSignal(instrument, names, setup, type));
  if (signal.events.length > 0)
    return { ...step, signals: { ...step.signals, [name]: signal } };
  const alone = withoutSyncs(step, name);
  const { [name]: _, ...signals } = alone.signals;
  const expected = step.expected?.filter((expected) => expected.signal !== name);
  const waits = step.wait_until?.filter((wait) => wait.signal !== name);
  const rest = {
    ...alone,
    signals,
    ...(expected && { expected }),
    ...(waits && { wait_until: waits }),
  };
  const shared = Object.values(signals).some(
    ({ hi, lo }) => hi === signal.hi && lo === signal.lo,
  );
  const without = (models: Models) => {
    let rest = models;
    for (const [amplifier, model] of amplifiers(models))
      if (model.signal === name) rest = withoutModel(rest, amplifier);
    return shared ? rest : withLoad(rest, signal, null);
  };
  return {
    ...rest,
    ...(rest.model && { model: without(rest.model) }),
    ...(rest.variants && {
      variants: Object.fromEntries(
        Object.entries(rest.variants).map(([name, variant]) => [
          name,
          { ...variant, model: without(variant.model) },
        ]),
      ),
    }),
  };
}

type Terminals = Pick<Signal, "hi" | "lo">;
const isLoadAt = (model: Model, { hi, lo }: Terminals) =>
  model.type === "load" && model.hi === hi && model.lo === lo;

export type Models = Record<string, Model>;

type Amplifier = Extract<Model, { type: "amplifier" }>;

export const amplifiers = (models: Models): [string, Amplifier][] =>
  Object.entries(models).flatMap(([name, model]) =>
    model.type === "amplifier" ? [[name, model]] : [],
  );

export function withoutModel(models: Models, name: string): Models {
  const { [name]: _, ...rest } = models;
  return rest;
}

/** The resistance that a model has at a signal, if there is one. */
export function loadOf(models: Models, signal: Terminals): string | undefined {
  const model = Object.values(models).find((model) => isLoadAt(model, signal));
  return model?.type === "load" ? model.resistance : undefined;
}

/**
 * The model with another resistance at a signal, or none with `null`.
 *
 * @relation(TST-011, scope=function)
 */
export function withLoad(
  models: Models,
  signal: Terminals,
  resistance: string | null,
): Models {
  const old = Object.entries(models).find(([, model]) => isLoadAt(model, signal));
  const model = { ...models };
  if (resistance === null) {
    if (old) delete model[old[0]];
    return model;
  }
  let name = old?.[0] ?? "load";
  if (!old) for (let i = 2; name in model; i++) name = `load ${i}`;
  const { hi, lo } = signal;
  model[name] = { type: "load", hi, lo, resistance };
  return model;
}

/**
 * The step with another variant that begins as the model of the step and must
 * fail, so that only the fault has to be entered.
 *
 * @relation(TST-013, scope=function)
 */
export function withNewVariant(step: Step): Step {
  const variants = step.variants ?? {};
  let name = "fault";
  for (let i = 2; name in variants; i++) name = `fault ${i}`;
  const variant: Variant = { must: "fail", model: step.model ?? {} };
  return { ...step, variants: { ...variants, [name]: variant } };
}

/** The step with a variant changed, renamed, or removed with `null`. */
export function withVariant(
  step: Step,
  name: string,
  change: { name?: string; must?: Variant["must"]; model?: Models } | null,
): Step {
  const variants = Object.entries(step.variants ?? {}).flatMap(
    ([old, variant]): [string, Variant][] => {
      if (old !== name) return [[old, variant]];
      if (!change) return [];
      const { name: renamed = old, ...rest } = change;
      return [[renamed, { ...variant, ...rest }]];
    },
  );
  const { variants: _, ...others } = step;
  return variants.length === 0
    ? others
    : { ...others, variants: Object.fromEntries(variants) };
}

/** The expected value with another limit, or without it. */
export function withLimit(
  expected: Expected,
  quantity: "voltage" | "current",
  limit: "min" | "max",
  value: string | null,
): Expected {
  const { [limit]: _, ...others } = expected[quantity] ?? {};
  const range = value === null ? others : { ...others, [limit]: value };
  const { [quantity]: __, ...rest } = expected;
  return Object.keys(range).length > 0 ? { ...rest, [quantity]: range } : rest;
}

export const waitAt = (step: Step, time: number) =>
  step.wait_until?.find(({ at }) => number(at) === time);

/**
 * The step with a wait point replaced, or with another one. They stay in the
 * order of time.
 *
 * @relation(TST-039, scope=function)
 */
export function withWait(step: Step, old: Wait | null, by: Wait | null): Step {
  const waits = (step.wait_until ?? []).filter((wait) => wait !== old);
  if (by) waits.push(by);
  waits.sort((a, b) => number(a.at) - number(b.at));
  return { ...step, wait_until: waits };
}

export function describeRange({ min, max }: Range): string {
  if (min && max) return `${min} to ${max}`;
  if (min) return `at least ${min}`;
  return max ? `at most ${max}` : "without limits";
}

/** What a step waits for, in the same words as in the result. */
export function describeWait(wait: Wait): string {
  const range = describeRange(wait.voltage ?? wait.current ?? {});
  return [
    `${wait.current ? "current" : "voltage"} of ${wait.signal} ${range}`,
    wait.for && ` for ${wait.for}`,
    `, no longer than ${wait.timeout}`,
  ]
    .filter(Boolean)
    .join("");
}

/** The test with an empty step at a place. */
export const withNewStep = (test: Test, index: number): Test => ({
  ...test,
  steps: test.steps.toSpliced(index, 0, newStep()),
});

export const withoutStep = (test: Test, index: number): Test => ({
  ...test,
  steps: test.steps.toSpliced(index, 1),
});

/** The signal with a ramp to the event at a time, or with a step. */
export const withTransition = (
  signal: Signal,
  at: string,
  linear: boolean,
): Signal => ({
  ...signal,
  events: signal.events.map((event) => {
    if (event.at !== at) return event;
    const { transition: _, ...rest } = event;
    return linear ? { ...rest, transition: "linear" } : rest;
  }),
});

export const withoutEvent = (signal: Signal, at: string): Signal => ({
  ...signal,
  events: signal.events.filter((event) => event.at !== at),
});

/** Name of a file for a test, with the characters that the service allows. */
export const fileName = (name: string) =>
  name
    .toLowerCase()
    .replaceAll("ä", "ae")
    .replaceAll("ö", "oe")
    .replaceAll("ü", "ue")
    .replaceAll("ß", "ss")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "")
    .slice(0, 100) || "test";

/**
 * Times at which something changes, in their order, and whether one of the
 * events belongs to the chosen instrument.
 */
export function marksOf(
  signals: { name: string; signal: Signal }[],
  chosen: string | null,
): [number, boolean][] {
  const marks = new Map<number, boolean>();
  for (const { name, signal } of signals) {
    for (const { at } of signal.events) {
      const time = number(at);
      marks.set(time, marks.get(time) || name === chosen);
    }
  }
  return [...marks].sort(([a], [b]) => a - b);
}

/** Round times are easier to read, but the last one must be reachable. */
export function roundTime(time: number, duration: number): number {
  if (time >= duration) return duration;
  const grid = 10 ** Math.floor(Math.log10(duration / 100));
  const round = Number((Math.round(time / grid) * grid).toFixed(6));
  return Math.min(duration, round);
}

/** Times for the labels of the timeline, at most about ten. */
export function ticks(duration: number): number[] {
  const rough = duration / 10;
  const decade = 10 ** Math.floor(Math.log10(rough));
  const step = [1, 2, 5, 10].map((f) => f * decade).find((s) => s >= rough)!;
  const count = Math.floor(duration / step + 1e-9);
  return Array.from({ length: count + 1 }, (_, i) =>
    Number((i * step).toFixed(6)),
  );
}
