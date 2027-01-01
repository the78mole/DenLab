import { expect, test } from "vitest";

import type { Setup } from "../src/service";
import {
  asWaveform,
  canRamp,
  captures,
  change,
  describeCapture,
  earliest,
  fileName,
  follows,
  newSignal,
  newStep,
  settingsAt,
  signalOf,
  ticks,
  timed,
  untimed,
  loadOf,
  marksOf,
  newTest,
  roundTime,
  withLoad,
  withNewStep,
  withNewVariant,
  withSignal,
  withSync,
  withTransition,
  withoutCapture,
  withoutEvent,
  withoutStep,
  type Capture,
  type Signal,
  type Step,
} from "../src/test";

const RAMP: Signal = {
  type: "dc_supply",
  hi: "dut.VIN",
  lo: "dut.GND",
  events: [
    { at: "0 s", voltage: "12 V", current_limit: "0.5 A", output: true },
    { at: "5 s", current_limit: "0.8 A" },
    { at: "10 s", voltage: "12 V" },
    { at: "20 s", voltage: "24 V", transition: "linear" },
    { at: "25 s", output: false },
  ],
};

// The same values as in the test of `Signal::settings` in the service.
/** @relation(TST-030, TST-032, scope=function) */
test("the settings at a time are those that the service sets", () => {
  const at = (time: number) => {
    const { volt, ampere, on } = settingsAt(RAMP, time);
    return [volt, ampere, on];
  };
  expect(at(0)).toEqual([12, 0.5, true]);
  expect(at(5)).toEqual([12, 0.8, true]);
  expect(at(10)).toEqual([12, 0.8, true]);
  expect(at(15)).toEqual([18, 0.8, true]);
  expect(at(20)).toEqual([24, 0.8, true]);
  expect(at(29)).toEqual([24, 0.8, false]);
  expect(settingsAt(RAMP, 15).rampUntil).toBe(20);
  expect(settingsAt(RAMP, 9).rampUntil).toBe(null);
  const longer = { at: "22 s", current_limit: "1 A", transition: "linear" } as const;
  const two = { ...RAMP, events: [...RAMP.events.slice(0, 4), longer] };
  expect(settingsAt(two, 15).rampUntil).toBe(22);
  expect(settingsAt(undefined, 1)).toEqual({
    volt: null,
    waveform: null,
    ampere: null,
    on: false,
    rampUntil: null,
  });
});

/** @relation(TST-031, scope=function) */
test("a change becomes an event at its time", () => {
  const added = change(RAMP, 7.5, { voltage: "9 V" });
  expect(added.events.map(({ at }) => at)).toEqual([
    "0 s", "5 s", "7.5 s", "10 s", "20 s", "25 s",
  ]);
  expect(added.events[2]).toEqual({ at: "7.5 s", voltage: "9 V" });
  // One event for each time, which keeps what is not changed.
  const merged = change(added, 7.5, { output: false });
  expect(merged.events[2]).toEqual({ at: "7.5 s", voltage: "9 V", output: false });
  expect(RAMP.events).toHaveLength(5);
});

/** @relation(TST-031, TST-032, scope=function) */
test("a change in a ramp is a point of the ramp", () => {
  const bent = change(RAMP, 15, { voltage: "20 V" });
  expect(settingsAt(bent, 12.5).volt).toBe(16);
  expect(settingsAt(bent, 17.5).volt).toBe(22);
  // The output does not change the ramp.
  const off = change(RAMP, 15, { output: false });
  expect(off.events[3]).toEqual({ at: "15 s", output: false });
  expect(settingsAt(off, 17.5).volt).toBe(21);
  const both = change(off, 15, { voltage: "20 V" });
  expect(settingsAt(both, 12.5).volt).toBe(16);
});

/** @relation(TST-032, scope=function) */
test("the transition of an event is changed, and an event is deleted", () => {
  const step = withTransition(RAMP, "20 s", false);
  expect(settingsAt(step, 15).volt).toBe(12);
  expect(withTransition(step, "20 s", true)).toEqual(RAMP);
  const without = withoutEvent(RAMP, "20 s");
  expect(without.events).toHaveLength(RAMP.events.length - 1);
  expect(settingsAt(without, 24).volt).toBe(12);
});

test("steps are added and deleted", () => {
  const one = newTest();
  const first = { ...one.steps[0]!, name: "First" };
  const two = withNewStep({ ...one, steps: [first] }, 1);
  expect(two.steps.map(({ name }) => name)).toEqual(["First", "New step"]);
  expect(withoutStep(two, 0).steps.map(({ name }) => name)).toEqual(["New step"]);
  expect(withoutStep(two, 1).steps).toEqual([first]);
});

test("marks and round times of the timeline", () => {
  const other: Signal = { ...RAMP, events: [{ at: "5 s", output: true }] };
  const marks = marksOf([{ name: "a", signal: RAMP }, { name: "b", signal: other }], "b");
  expect(marks).toEqual([[0, false], [5, true], [10, false], [20, false], [25, false]]);
  expect(roundTime(15.04, 30)).toBe(15);
  expect(roundTime(0.12345, 1)).toBe(0.12);
  // The end can be reached, although it is not a round time.
  expect(roundTime(29.96, 29.97)).toBe(29.97);
  expect(roundTime(40, 29.97)).toBe(29.97);
});

test("a ramp needs an earlier value", () => {
  expect(RAMP.events.map((event) => canRamp(RAMP, event))).toEqual([
    false, true, true, true, false,
  ]);
});

const NAMES = ["main", "spare", "relay"];
const SETUP: Setup = {
  station: { name: "" },
  adapter: { name: "" },
  dut: { name: "" },
  connections: {
    vin: ["main.+", "spare.+", "dut.VIN"],
    ground: ["main.-", "spare.-", "dut.GND"],
  },
};

/** @relation(TST-002, scope=function) */
test("an instrument gets a signal at the terminals it is joined to", () => {
  expect(newSignal("main", NAMES, SETUP)).toMatchObject({
    hi: "dut.VIN",
    lo: "dut.GND",
    instrument: "main",
  });
  const relay = newSignal("relay", NAMES, SETUP);
  expect(relay).toMatchObject({ hi: "relay.+", lo: "relay.-" });
  expect(relay.instrument).toBe(undefined);

  const add = (signal: Signal) => change(signal, 0, { output: false });
  let step = withSignal(newStep(), "main", NAMES, SETUP, add);
  step = withSignal(step, "spare", NAMES, SETUP, add);
  expect(Object.keys(step.signals)).toEqual(["main", "spare"]);
  expect(signalOf(step, "spare", NAMES, SETUP)?.[0]).toBe("spare");
  expect(signalOf(step, "relay", NAMES, SETUP)).toBe(undefined);
  // It is gone with its last event, and so is what the step says about it. The
  // load stays as long as another signal is at the same terminals.
  const none = (signal: Signal) => ({ ...signal, events: [] });
  step.expected = [{ signal: "main", from: "0 s", to: "1 s" }];
  step.wait_until = [{ at: "1 s", signal: "main", voltage: {}, timeout: "1 s" }];
  step.model = withLoad({}, step.signals["main"]!, "48 Ohm");
  step = withNewVariant(withNewVariant(step));
  step = withSignal(step, "main", NAMES, SETUP, none);
  expect(Object.keys(step.signals)).toEqual(["spare"]);
  expect([step.expected, loadOf(step.model!, step.signals["spare"]!)]).toEqual([[], "48 Ohm"]);
  expect(step.wait_until).toEqual([]);
  step = withSignal(step, "spare", NAMES, SETUP, none);
  expect(step.model).toEqual({});
  const variant = { must: "fail", model: {} };
  expect(step.variants).toEqual({ fault: variant, "fault 2": variant });
});

test("names of files and labels of the timeline", () => {
  expect(fileName("Prüfung 1: Gerät ein!")).toBe("pruefung-1-geraet-ein");
  expect(fileName("…")).toBe("test");
  expect(ticks(30)).toEqual([0, 5, 10, 15, 20, 25, 30]);
  expect(ticks(0.3)).toHaveLength(7);
  expect(ticks(13.637).at(-1)).toBe(12);
});

/** @relation(INS-017, TST-001, scope=function) */
test("an output of an instrument provides a signal", () => {
  const names = ["supply.ch1", "supply.ch2"];
  const setup = {
    ...SETUP,
    connections: { vin: ["supply.ch1.+", "dut.VIN"], ground: ["supply.ch1.-", "dut.GND"] },
  };
  for (const [name, hi] of [["supply.ch1", "dut.VIN"], ["supply.ch2", "supply.ch2.+"]] as const) {
    const signal = newSignal(name, names, setup);
    expect(signal.hi).toBe(hi);
    const step = { ...newStep(), signals: { a: signal } };
    expect(signalOf(step, name, names, setup)?.[0]).toBe("a");
  }
});

const CAPTURE: Capture = {
  at: "1 s",
  time_per_div: "200 us",
  trigger: { channel: "in", level: "-0.5 V", edge: "falling", timeout: "1 s" },
  channels: {
    in: { hi: "dut.IN", lo: "dut.GND", volt_per_div: "1 V" },
    out: { hi: "dut.OUT", lo: "dut.GND", volt_per_div: "2 V" },
  },
};
const AMPLIFIER: Setup = {
  station: { name: "" },
  adapter: { name: "" },
  dut: { name: "" },
  connections: {
    in: ["gen.OUT", "scope.CH2", "other.CH1", "dut.IN"],
    out: ["scope.CH4", "dut.OUT"],
    ground: ["gen.GND", "scope.GND", "other.GND", "dut.GND"],
  },
};

/** @relation(TST-030, TST-031, INS-031, scope=function) */
test("a function generator gets a waveform", () => {
  const names = ["gen", "scope", "other"];
  const wanted = { shape: "sine", hertz: 1500, peak_volt: 2, offset_volt: 0, periods: null } as const;
  const first = asWaveform(wanted, null);
  expect(first).toEqual({ shape: "sine", frequency: "1500 Hz", amplitude: "2 V" });
  const step = withSignal(newStep(), "gen", names, AMPLIFIER, (s) => change(s, 0, first), "waveform");
  const [, signal] = signalOf(step, "gen", names, AMPLIFIER)!;
  expect(signal).toMatchObject({ type: "waveform", hi: "dut.IN", lo: "dut.GND" });
  // The service writes a high frequency with a prefix.
  const written = change(signal, 1, { frequency: "2.5 kHz", offset: "-1 V" });
  expect(settingsAt(written, 0.5).waveform).toMatchObject({ hertz: 1500, offset_volt: 0 });
  const { waveform } = settingsAt(written, 1);
  expect(waveform).toMatchObject({ shape: "sine", hertz: 2500, peak_volt: 2, offset_volt: -1 });
  // Only what changes becomes a part of the event.
  expect(asWaveform({ ...wanted, hertz: 2500 }, waveform)).toEqual({ offset: "0 V" });
  expect(settingsAt(newSignal("gen", names, AMPLIFIER, "waveform"), 0).waveform).toBeNull();
});

/** @relation(TST-041, scope=function) */
test("a capture belongs to the oscilloscope at all its channels", () => {
  const names = ["gen", "scope", "other"];
  const made = (capture: Capture) =>
    ["scope", "other"].filter((name) => captures(name, capture, names, AMPLIFIER));
  expect(made(CAPTURE)).toEqual(["scope"]);
  const { out: _, ...one } = CAPTURE.channels;
  expect(made({ ...CAPTURE, channels: one })).toEqual(["scope", "other"]);
  expect(made({ ...CAPTURE, channels: one, instrument: "other" })).toEqual(["other"]);
  expect(describeCapture(CAPTURE)).toBe(
    "in, out, 200 us per division, starts when in crosses -0.5 V falling",
  );
  const step = { ...newStep(), captures: { a: CAPTURE, b: CAPTURE } };
  expect(Object.keys(withoutCapture(step, "a").captures!)).toEqual(["b"]);
  expect(withoutCapture(withoutCapture(step, "a"), "b")).toEqual({ ...newStep(), name: step.name });
});

/** @relation(TST-011, scope=function) */
test("the load at a signal is not mistaken for an amplifier", () => {
  const amplifier = { type: "amplifier", signal: "in", hi: "dut.OUT", lo: "dut.GND", gain: 2 } as const;
  const models = withLoad({ load: amplifier }, RAMP, "5 Ohm");
  expect(models["load"]).toBe(amplifier);
  expect(loadOf(models, RAMP)).toBe("5 Ohm");
  expect(withLoad(models, RAMP, null)).toEqual({ load: amplifier });
});

/** @relation(TST-011, TST-013, TST-041, scope=function) */
test("an amplifier is gone with the signal at its input", () => {
  const add = (signal: Signal) => change(signal, 0, { output: false });
  const none = (signal: Signal) => ({ ...signal, events: [] });
  const amplifier = (signal: string) =>
    ({ type: "amplifier", signal, hi: "dut.OUT", lo: "dut.GND", gain: 2 }) as const;
  let step = withSignal(newStep(), "main", NAMES, SETUP, add);
  // Also if another signal is at the same terminals.
  step = withSignal(step, "spare", NAMES, SETUP, add);
  step.model = { a: amplifier("main"), b: amplifier("spare") };
  step = withSignal(withNewVariant(step), "main", NAMES, SETUP, none);
  expect(step.model).toEqual({ b: amplifier("spare") });
  expect(step.variants!["fault"]!.model).toEqual({ b: amplifier("spare") });
});

/** `b` starts 500 us after `a`, and `c` 100 ns after that. */
const SYNCED: Step = {
  name: "One",
  duration: "3 s",
  signals: {
    a: { ...signalWith([{ at: "0.2 s", output: true }]) },
    b: {
      ...signalWith([{ at: "0 s", output: true }, { at: "1 s", output: false }]),
      sync: { signal: "a", delay: "500 us" },
    },
    c: { ...signalWith([{ at: "0 s", output: true }]), sync: { signal: "b", delay: "100 ns" } },
  },
  captures: {
    edge: { sync: { signal: "b", delay: "1 ms" }, time_per_div: "1 ms", channels: {} },
  },
};

function signalWith(events: Signal["events"]): Signal {
  return { type: "dc_supply", hi: "dut.A", lo: "dut.B", events };
}

/** @relation(SYN-006, SYN-011, scope=function) */
test("the timeline shows when a synced signal starts", () => {
  const times = (step: Step, name: string) => step.signals[name]!.events.map(({ at }) => at);
  const step = timed(SYNCED);
  expect(times(step, "b")).toEqual(["0.2005 s", "1.2005 s"]);
  expect(times(step, "c")).toEqual(["0.2005 s"]);
  expect(step.captures!.edge!.at).toBe("0.2015 s");
  const { a, ...others } = SYNCED.signals;
  const moved = { ...SYNCED, signals: { ...others, a: { ...a!, events: [{ at: "1 s", output: true }] } } };
  expect(times(timed(moved), "b")).toEqual(["1.0005 s", "2.0005 s"]);
  // An error that the service explains must not break the timeline.
  const loop = { ...SYNCED, signals: { ...SYNCED.signals, a: { ...a!, sync: { signal: "c" } } } };
  expect(times(timed(loop), "b")).toEqual(["0 s", "1 s"]);
  expect([follows(SYNCED, "c", "a"), follows(SYNCED, "a", "c")]).toEqual([true, false]);
});

test("a change on the timeline keeps the times of a synced signal", () => {
  const same = untimed(SYNCED, "c", (signal) => signal);
  expect(same).toEqual(SYNCED.signals.c);
  const set = (time: number) =>
    untimed(SYNCED, "b", (signal) => change(signal, time, { voltage: "5 V" })).events;
  expect(set(0.7005)).toEqual([
    { at: "0 s", output: true },
    { at: "0.5 s", voltage: "5 V" },
    { at: "1 s", output: false },
  ]);
  // The delay of 100 ns is less than the timeline can show.
  expect([earliest(SYNCED, "a"), earliest(SYNCED, "c")]).toEqual([0, 0.2005]);
});

test("a signal can start with another one, and at its own time again", () => {
  const events = [
    { at: "0 s", voltage: "5 V", current_limit: "1 A" },
    { at: "1 s", output: true },
    { at: "2 s", output: false },
  ];
  const { b: _, c: __, ...signals } = SYNCED.signals;
  const step = { ...SYNCED, signals: { ...signals, b: signalWith(events) } };
  const synced = withSync(step, "b", { signal: "a" });
  expect(synced.signals.b).toEqual({
    ...signalWith([
      { at: "0 s", voltage: "5 V", current_limit: "1 A", output: true },
      { at: "1 s", output: false },
    ]),
    sync: { signal: "a" },
  });
  const own = withSync(synced, "b", null).signals.b!;
  expect(own.sync).toBeUndefined();
  expect(own.events.map(({ at }) => at)).toEqual(["0.2 s", "1.2 s"]);
});

/** @relation(SYN-011, scope=function) */
test("what starts with a signal stays where it is when that signal is removed", () => {
  const add = (signal: Signal) => change(signal, 0.2, { output: true });
  const none = (signal: Signal) => ({ ...signal, events: [] });
  let step = withSignal(newStep(), "main", NAMES, SETUP, add);
  const { b, c } = SYNCED.signals;
  const edge = { ...SYNCED.captures!.edge!, sync: { signal: "main", delay: "1 ms" } };
  const later = { ...edge, sync: { signal: "main", delay: "10 ms" } };
  const other = { ...edge, sync: { signal: "b" } };
  const signals = { ...step.signals, b: { ...b!, sync: { signal: "main", delay: "500 us" } }, c: c! };
  step = withSignal({ ...step, signals, captures: { edge, later, other } }, "main", NAMES, SETUP, none);
  const { sync: _, ...own } = b!;
  expect(step.signals).toEqual({
    b: { ...own, events: [{ at: "0.2005 s", output: true }, { at: "1.2005 s", output: false }] },
    c,
  });
  expect(step.captures).toEqual({
    // `c` starts 100 ns after `b`. Before that, a simulated capture would see 0 V.
    edge: { at: "0.200501 s", time_per_div: "1 ms", channels: {} },
    later: { at: "0.205 s", time_per_div: "1 ms", channels: {} },
    other,
  });
});
