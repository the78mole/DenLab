/** Numbers with a unit the way people enter and read them. */

const PREFIXES: Record<string, number> = { "": 0, k: 3, m: -3, u: -6, µ: -6, μ: -6 };

export type Unit = "V" | "A" | "s" | "Ohm";

/**
 * Reads an entry such as `5`, `3,3`, `12 V` or `100 mA`. A number alone is in
 * `unit`, which is shown next to the field. Returns `null` if it is not valid.
 */
export function parse(text: string, unit: Unit): number | null {
  const match = /^(\d+(?:[.,]\d*)?|[.,]\d+)\s*(?:([kmuµμ]?)(V|A|s|Ohm))?$/.exec(
    text.trim(),
  );
  if (!match || (match[3] && match[3] !== unit)) return null;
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
export function brief(value: number | null): string {
  if (value === null) return "–";
  // Instruments often calculate with 32 bit, which are 7 digits.
  return String(Number(value.toPrecision(6)));
}
