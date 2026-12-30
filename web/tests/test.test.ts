import { expect, test } from "vitest";

import type { Setup } from "../src/service";
import {
  canRamp,
  change,
  fileName,
  newSignal,
  newStep,
  settingsAt,
  signalOf,
  ticks,
  loadOf,
  marksOf,
  newTest,
  roundTime,
  withLoad,
  withNewStep,
  withNewVariant,
  withSignal,
  withTransition,
  withoutEvent,
  withoutStep,
  type Signal,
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
