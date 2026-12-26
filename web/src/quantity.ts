/** Numbers with a unit the way people enter and read them. */

const PREFIXES: Record<string, number> = { "": 0, m: -3, u: -6, µ: -6, μ: -6 };

/**
 * Reads an entry such as `5`, `3,3`, `12 V` or `100 mA`. A number alone is in
 * `unit`, which is shown next to the field. Returns `null` if it is not valid.
 */
export function parse(text: string, unit: "V" | "A"): number | null {
  const match = /^(\d+(?:[.,]\d*)?|[.,]\d+)\s*(?:([muµμ]?)([VA]))?$/.exec(
    text.trim(),
  );
  if (!match || (match[3] && match[3] !== unit)) return null;
  // As text, because 100 * 0.001 would not be exactly 0.1.
  const exponent = PREFIXES[match[2] ?? ""];
  return Number(`${match[1]!.replace(",", ".")}e${exponent}`);
}

/** Measurement with a fixed number of digits, so that it does not jump. */
export function show(value: number | undefined, digits: number): string {
  if (value === undefined) return "–".repeat(3);
  const text = value.toFixed(digits);
  return Number(text) === 0 ? text.replace("-", "") : text;
}

/** Set value or limit without needless digits. */
export function brief(value: number): string {
  return String(Number(value.toFixed(4)));
}
