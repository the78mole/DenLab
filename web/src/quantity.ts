/** Numbers with a unit the way people enter and read them. */

const PREFIXES: Record<string, number> = { "": 0, M: 6, k: 3, m: -3, u: -6, µ: -6, μ: -6 };

export type Unit = "V" | "A" | "s" | "Ohm" | "Hz";

/**
 * Reads an entry such as `5`, `3,3`, `12 V` or `100 mA`. A number alone is in
 * `unit`, which is shown next to the field. Returns `null` if it is not valid.
 * Only an offset can be negative.
 */
export function parse(text: string, unit: Unit, signed = false): number | null {
  const match = /^(-?(?:\d+(?:[.,]\d*)?|[.,]\d+))\s*(?:([Mkmuµμ]?)(V|A|s|Ohm|Hz))?$/.exec(
    text.trim(),
  );
  if (!match || (match[3] && match[3] !== unit)) return null;
  if (match[1]!.startsWith("-") && !signed) return null;
  // "5 MV" is rather a wrong "5 mV".
  if (match[2] === "M" && unit !== "Hz") return null;
  // As text, because 100 * 0.001 would not be exactly 0.1.
  const exponent = PREFIXES[match[2] ?? ""];
  const value = Number(`${match[1]!.replace(",", ".")}e${exponent}`);
  return Number.isFinite(value) ? value : null;
}

/**
 * Measurement with a fixed number of digits, so that it does not jump. JSON
 * has `null` for a value of a driver that is not a number.
 */
export function show(value: number | null | undefined, digits: number): string {
  if (value === undefined || value === null) return "–".repeat(3);
  const text = value.toFixed(digits);
  return Number(text) === 0 ? text.replace("-", "") : text;
}

/** Set value or limit without needless digits. */
export function brief(value: number | null, digits = 6): string {
  if (value === null) return "–";
  // Instruments often calculate with 32 bit, which are 7 digits.
  return String(Number(value.toPrecision(digits)));
}

/** Generators set a frequency much more exactly than a voltage. */
export const FREQUENCY_DIGITS = 12;

/** Frequency with a unit that keeps the number short, such as `2.5 MHz`. */
export function frequency(hertz: number): string {
  const [factor, prefix] = hertz >= 1e6 ? [1e6, "M"] : hertz >= 1e3 ? [1e3, "k"] : [1, ""];
  return `${brief(hertz / factor, FREQUENCY_DIGITS)} ${prefix}Hz`;
}

/** Time with a unit that keeps the number short, such as `50 ns`. */
export function shortTime(second: number): string {
  const units = [[1, ""], [1e3, "m"], [1e6, "u"]] as const;
  const [factor, prefix] = units.find(([f]) => second === 0 || second * f >= 1) ?? [1e9, "n"];
  return `${brief(second * factor)} ${prefix}s`;
}
