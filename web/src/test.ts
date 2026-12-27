/**
 * Test files in the editor, `core/src/test_file.rs`. Values keep their unit,
 * such as `12 V`, because the service writes them all in the base unit.
 */
import type { Unit } from "./quantity";
import type { Setup } from "./service";

export interface Test {
  name: string;
  steps: Step[];
}

export interface Step {
  name: string;
  duration: string;
  signals: Record<string, Signal>;
  expected?: Expected[];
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

export interface Model {
  type: "load";
  hi: string;
  lo: string;
  resistance: string;
}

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

export interface Signal {
  type: "dc_supply";
  hi: string;
  lo: string;
  instrument?: string;
  events: Event[];
}

export interface Event {
  at: string;
  voltage?: string;
  current_limit?: string;
  output?: boolean;
  /** Not stated: step. */
  transition?: "step" | "linear";
}

/** Number of a value that the service has written, such as `0.5 A`. */
export const number = (value: string) => parseFloat(value);
/** The service also rounds to 1e-6. */
export const withUnit = (value: number, unit: Unit) =>
  `${Number(value.toFixed(6))} ${unit}`;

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
  return {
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
  signal: Pick<Signal, "hi" | "lo" | "instrument">,
  names: string[],
  setup: Setup,
): string | undefined {
  const connected = providers(signal.hi, signal.lo, names, setup);
  if (signal.instrument !== undefined) {
    return connected.find((name) => name === signal.instrument);
  }
  return connected.length === 1 ? connected[0] : undefined;
}

function providers(hi: string, lo: string, names: string[], setup: Setup) {
  const nets = Object.values(setup.connections);
  const joined = (terminal: string, own: string) =>
    names.includes(terminal.slice(0, terminal.indexOf(".")))
      ? terminal === own
      : nets.some((net) => net.includes(own) && net.includes(terminal));
  return names.filter(
    (name) => joined(hi, `${name}.+`) && joined(lo, `${name}.-`),
  );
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
): Signal {
  const terminal = (own: string) =>
    Object.values(setup.connections)
      .find((net) => net.includes(own))
      ?.find((other) => other.startsWith("dut.")) ?? own;
  const hi = terminal(`${instrument}.+`);
  const lo = terminal(`${instrument}.-`);
  const several = providers(hi, lo, names, setup).length > 1;
  return {
    type: "dc_supply",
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
): Step {
  const old = signalOf(step, instrument, names, setup);
  let name = old?.[0] ?? instrument;
  if (!old) {
    for (let i = 2; name in step.signals; i++) name = `${instrument} ${i}`;
  }
  const signal = update(old?.[1] ?? newSignal(instrument, names, setup));
  const signals = { ...step.signals, [name]: signal };
  if (signal.events.length > 0) return { ...step, signals };
  delete signals[name];
  const expected = step.expected?.filter((expected) => expected.signal !== name);
  const rest = { ...step, signals, ...(expected && { expected }) };
  const shared = Object.values(signals).some(
    ({ hi, lo }) => hi === signal.hi && lo === signal.lo,
  );
  return shared ? rest : withLoad(rest, signal, null);
}

type Terminals = Pick<Signal, "hi" | "lo">;
const at = (terminals: Terminals) => (model: Model) =>
  model.hi === terminals.hi && model.lo === terminals.lo;

/** The resistance that the model has at a signal, if there is one. */
export const loadOf = (step: Step, signal: Terminals): string | undefined =>
  Object.values(step.model ?? {}).find(at(signal))?.resistance;

/**
 * The step with another resistance at a signal, or none with `null`. Whether
 * the step has a model at all stays as it is.
 *
 * @relation(TST-011, scope=function)
 */
export function withLoad(
  step: Step,
  signal: Terminals,
  resistance: string | null,
): Step {
  if (!step.model) return step;
  const old = Object.entries(step.model).find(([, model]) => at(signal)(model));
  const model = { ...step.model };
  if (resistance === null) {
    if (old) delete model[old[0]];
    return { ...step, model };
  }
  let name = old?.[0] ?? "load";
  if (!old) for (let i = 2; name in model; i++) name = `load ${i}`;
  const { hi, lo } = signal;
  model[name] = { ...(old?.[1] ?? { type: "load", hi, lo }), resistance };
  return { ...step, model };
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
