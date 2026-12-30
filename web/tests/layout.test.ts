import { expect, test } from "vitest";

import { layout } from "../src/layout";

const parts = { station: { name: "" }, adapter: { name: "" } };
const instruments = [{ name: "a" }, { name: "b" }];

/** @relation(MOD-007, MOD-010, scope=function) */
test("a net of many terminals becomes cables to one of them", () => {
  const { cables, dut, devices } = layout(instruments, {
    ...parts, dut: { name: "" },
    connections: {
      ground: ["a.-", "b.-", "dut.J1.2"],
      relay: ["b.+", "dut.RELAY"],
      supply: ["a.+", "dut.VIN"],
    },
  });
  expect(cables.map(({ net, id, to }) => `${net} ${id} ${to.part}.${to.terminal}`)).toEqual([
    "ground a.- dut.J1.2",
    "ground b.- dut.J1.2",
    "relay b.+ dut.RELAY",
    "supply a.+ dut.VIN",
  ]);
  // In the order of the instruments.
  expect(dut.pads.map((pad) => pad.terminal)).toEqual(["VIN", "J1.2", "RELAY"]);
  expect(devices.every(({ x }) => x < dut.x)).toBe(true);
});

test("instruments can be joined without the device under test", () => {
  const { cables, dut } = layout(instruments, {
    ...parts, dut: { name: "" },
    connections: { series: ["a.-", "b.+"] },
  });
  expect(cables).toHaveLength(1);
  expect(cables[0]!.to).toEqual({ part: "a", terminal: "-" });
  expect(dut.pads).toEqual([]);
});

/** @relation(INS-017, MOD-010, scope=function) */
test("every output of an instrument is a part of its own", () => {
  const { cables } = layout([{ name: "a.ch1" }, { name: "a.ch2" }], {
    ...parts, dut: { name: "" },
    connections: { vin: ["a.ch1.+", "dut.J1.2"], ground: ["a.ch1.-", "a.ch2.-"] },
  });
  expect(cables.map(({ from, to }) => [from, to])).toEqual([
    [{ part: "a.ch1", terminal: "+" }, { part: "dut", terminal: "J1.2" }],
    [{ part: "a.ch2", terminal: "-" }, { part: "a.ch1", terminal: "-" }],
  ]);
});

/** @relation(MOD-003, scope=function) */
test("cables run through the test adapter", () => {
  const { adapter, cables, dut } = layout(instruments, {
    ...parts,
    dut: { name: "" },
    connections: {
      ground: ["a.-", "b.-", "adapter.X2", "dut.GND", "dut.SHIELD"],
      direct: ["b.+", "dut.B"],
      supply: ["a.+", "adapter.X1", "adapter.P7", "dut.VIN"],
      sense: ["adapter.X3", "dut.SENSE"],
    },
  });
  expect(adapter!.pads.map((pad) => pad.terminal)).toEqual(["X1 – P7", "X2", "X3"]);
  expect(adapter!.x).toBeLessThan(dut.x);
  expect(
    cables.map(({ from, to, plus }) =>
      [from.part, from.terminal, to.part, to.terminal, plus].join(" "),
    ),
  ).toEqual([
    "a - adapter X2 false",
    "b - adapter X2 false",
    "adapter X2 dut GND false",
    "adapter X2 dut SHIELD false",
    "b + dut B true",
    "a + adapter X1 – P7 true",
    "adapter X1 – P7 dut VIN true",
    "adapter X3 dut SENSE false",
  ]);
  expect(new Set(cables.map(({ id }) => id)).size).toBe(cables.length);
  // The direct cable passes below the test adapter.
  const direct = cables.find(({ net }) => net === "direct")!;
  expect(direct.below!.y).toBeGreaterThan(adapter!.y + adapter!.height);
  expect(cables.filter(({ below }) => below !== undefined)).toEqual([direct]);
  // A setup without a test adapter does not show one.
  expect(layout(instruments, { ...parts, dut: { name: "" }, connections: {} }).adapter).toBeNull();
});

test("every net has its own contact at the test adapter", () => {
  const { adapter, cables } = layout(instruments, {
    ...parts,
    dut: { name: "" },
    connections: {
      one: ["a.+", "adapter.A", "adapter.B – C", "dut.V"],
      two: ["b.+", "adapter.A – B", "adapter.C", "dut.W"],
    },
  });
  expect(adapter!.pads.map(({ id }) => id)).toEqual(["one", "two"]);
  expect(cables).toHaveLength(4);
});

test("the colour of a cable does not depend on the order of the terminals", () => {
  const colour = (net: string[]) =>
    layout(instruments, {
      ...parts,
      dut: { name: "" },
      connections: { net },
    }).cables.find(({ to }) => to.part === "dut")!.plus;
  expect(colour(["a.+", "b.-", "adapter.X", "dut.V"])).toBe(false);
  expect(colour(["b.-", "a.+", "adapter.X", "dut.V"])).toBe(false);
});

const scope = { name: "s", class: "Oscilloscope" } as const;

/** @relation(TST-036, TST-038, scope=function) */
test("measuring instruments are on the right of the device under test", () => {
  const { devices, dut, cables, adapterRight } = layout([scope, ...instruments], {
    ...parts,
    dut: { name: "" },
    connections: {
      vin: ["a.+", "s.CH2", "dut.VIN", "dut.VIN2"],
      ground: ["a.-", "s.GND", "dut.GND"],
      out: ["s.CH1", "dut.OUT"],
    },
  });
  const x = (name: string) => devices.find((device) => device.name === name)!.x;
  expect(x("a")).toBeLessThan(dut.x);
  expect(x("s")).toBeGreaterThan(dut.x);
  expect(dut.pads.map(({ terminal }) => terminal)).toEqual(["VIN", "VIN2", "GND"]);
  expect(dut.taps.map(({ terminal }) => terminal)).toEqual(["OUT", "VIN", "GND"]);
  expect(adapterRight).toBeNull();
  const right = cables.filter(({ side }) => side === "right");
  expect(right.map(({ id, to, signal }) => `${id} ${to.terminal} ${signal}`)).toEqual([
    "s.CH2 VIN true",
    "s.GND GND false",
    "s.CH1 OUT true",
  ]);
});

test("the test adapter also has contacts for measuring instruments", () => {
  const { dut, cables, adapterRight } = layout([...instruments, scope], {
    ...parts,
    dut: { name: "" },
    connections: {
      vin: ["a.+", "s.CH1", "adapter.X1", "dut.VIN"],
      out: ["s.CH2", "adapter.X2", "dut.OUT"],
      direct: ["s.CH3", "dut.CLK"],
    },
  });
  expect(adapterRight!.x).toBeGreaterThan(dut.x);
  expect(adapterRight!.pads.map(({ terminal }) => terminal)).toEqual(["X1", "X2"]);
  const direct = cables.find(({ id }) => id === "s.CH3")!;
  expect(direct.below!.left).toBe(adapterRight!.x);
  expect(new Set(cables.map(({ id }) => id)).size).toBe(cables.length);
});

test("a test adapter only for measuring instruments is shown once", () => {
  const { adapter, adapterRight } = layout([...instruments, scope], {
    ...parts,
    adapter: { name: "Fixture" },
    dut: { name: "" },
    connections: { out: ["s.CH1", "adapter.X1", "dut.OUT"], vin: ["a.+", "dut.VIN"] },
  });
  expect(adapter).toBeNull();
  expect(adapterRight!.pads).toHaveLength(1);
});

test("an instrument that measures another one is joined below the device under test", () => {
  const { dut, cables } = layout([...instruments, scope], {
    ...parts,
    dut: { name: "" },
    connections: { direct: ["s.CH1", "a.+"], other: ["s.CH2", "adapter.X", "b.+"] },
  });
  const [first, second] = cables.filter(({ side }) => side === "right");
  expect(first!.to).toEqual({ part: "a", terminal: "+" });
  expect(second!.to).toEqual({ part: "adapter", terminal: "X" });
  expect(first!.below!.y).toBeGreaterThan(dut.y + dut.height);
  expect(first!.below!.y).not.toBe(second!.below!.y);
  // It stays outside of the adapter that it is joined to.
  expect(second!.below!.left).toBe(dut.x);
  expect(first!.below!.left).toBeLessThan(dut.x);
});

/** @relation(INS-031, TST-038, scope=function) */
test("a function generator is a source with a signal", () => {
  const generator = { name: "g", class: "FunctionGenerator" } as const;
  const { devices, dut, cables } = layout([scope, generator], {
    ...parts,
    dut: { name: "" },
    connections: {
      ground: ["g.GND", "dut.GND"],
      input: ["g.OUT", "s.CH1", "adapter.X1", "dut.IN"],
    },
  });
  expect(devices.find(({ name }) => name === "g")!.x).toBeLessThan(dut.x);
  const left = cables.filter(({ side }) => side === "left");
  expect(left.map(({ id, plus, signal }) => `${id} ${plus} ${signal}`)).toEqual([
    "g.GND false false",
    "g.OUT false true",
    "dut.IN false true",
  ]);
  // Its output is above the ground.
  expect(dut.pads.map(({ terminal }) => terminal)).toEqual(["IN", "GND"]);
});
