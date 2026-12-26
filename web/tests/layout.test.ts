import { expect, test } from "vitest";

import { layout } from "../src/layout";

const instruments = [{ name: "a" }, { name: "b" }];

/** @relation(MOD-007, MOD-010, scope=function) */
test("a net of many terminals becomes cables to one of them", () => {
  const { cables, dut, devices } = layout(instruments, {
    dut: { name: "" },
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
    dut: { name: "" },
    connections: { series: ["a.-", "b.+"] },
  });
  expect(cables).toHaveLength(1);
  expect(cables[0]!.to).toEqual({ part: "a", terminal: "-" });
  expect(dut.pads).toEqual([]);
});
