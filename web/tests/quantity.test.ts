import { expect, test } from "vitest";

import { brief, frequency, parse, show } from "../src/quantity";

test.each([
  ["5", "V", 5],
  [" 3,3 ", "V", 3.3],
  ["12.5 V", "V", 12.5],
  ["100mA", "A", 0.1],
  ["250 µA", "A", 0.00025],
  [".5", "A", 0.5],
  ["0", "V", 0],
  ["48", "Ohm", 48],
  ["4,7 kOhm", "Ohm", 4700],
  ["2.5 MHz", "Hz", 2.5e6],
] as const)("%s in %s is %d", (text, unit, value) => {
  expect(parse(text, unit)).toBe(value);
});

test.each(["", " ", "-1", "1e3", "5 A", "5 MV", "5 v", "1.2.3", "1,000.5", "abc", "9".repeat(400)])(
  "%s is not a voltage",
  (text) => {
    expect(parse(text, "V")).toBeNull();
  },
);

test("values are shown without needless digits or signs", () => {
  expect(show(4.9996, 3)).toBe("5.000");
  expect(show(-0.0001, 3)).toBe("0.000");
  expect(show(-0.5, 3)).toBe("-0.500");
  expect(show(undefined, 3)).toBe("–––");
  expect(parse("-1,5 V", "V", true)).toBe(-1.5);
  expect(frequency(999)).toBe("999 Hz");
  expect(frequency(2.5e6)).toBe("2.5 MHz");
  expect(brief(5)).toBe("5");
  expect(brief(0.00025)).toBe("0.00025");
  expect(brief(0.1000000015)).toBe("0.1");
  expect(brief(0.30000000000000004)).toBe("0.3");
});
