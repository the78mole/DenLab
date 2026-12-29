/** Where the parts of a setup are on the test bench and what joins them. */
import type { Instrument, Setup } from "./service";

export const DEVICE = { width: 400, height: 320, gap: 56 };
export const DUT_WIDTH = 300;
export const ADAPTER_WIDTH = 220;
const GAP = 220;
const PAD_TOP = 70;
const PAD_STEP = 48;
const BELOW_STEP = 16;

export interface Cable {
  id: string;
  net: string;
  from: { part: string; terminal: string };
  to: { part: string; terminal: string };
  /** Whether only terminals "+" of instruments feed it. */
  plus: boolean;
  /** Height at which it passes below the test adapter without touching it. */
  below?: number;
}

export interface Layout {
  devices: { name: string; x: number; y: number }[];
  /** Only if the setup has a test adapter. */
  adapter: Board | null;
  dut: Board;
  cables: Cable[];
}

export interface Board {
  x: number;
  y: number;
  height: number;
  pads: Pad[];
}

export interface Pad {
  /** The terminal, or the net for the test adapter: labels may be the same. */
  id: string;
  terminal: string;
  /** Distance from the top edge of the part. */
  top: number;
}

/**
 * An instrument is named by the address of its output, such as "supply" or
 * "supply.ch1".
 */
export const split = (text: string) => {
  // Terminals of instruments have no dot, those of the other parts may.
  const board = /^(dut|adapter)\./.test(text);
  const dot = board ? text.indexOf(".") : text.lastIndexOf(".");
  return { part: text.slice(0, dot), terminal: text.slice(dot + 1) };
};

/**
 * The device under test is in the middle. All classes that exist are sources,
 * so all instruments are on its left, and the test adapter is in between.
 *
 * @relation(MOD-010, scope=function)
 */
export function layout(
  instruments: Pick<Instrument, "name">[],
  setup: Setup,
): Layout {
  const order = instruments.map(({ name }) => name);
  const cables: Cable[] = [];
  /** Position of the first instrument terminal that a pad is joined to. */
  const pads = new Map<string, number>();
  /** The same for the test adapter, which has one pad for every net. */
  const passes = new Map<string, number>();
  const labels = new Map<string, string>();
  for (const [net, texts] of Object.entries(setup.connections)) {
    const terminals = texts.map(split);
    const sources = terminals.filter(({ part }) => order.includes(part));
    const targets = terminals.filter(({ part }) => part === "dut");
    const passed = terminals.filter(({ part }) => part === "adapter");
    const rank = Math.min(
      ...sources.map(
        ({ part, terminal }) =>
          order.indexOf(part) * 2 + (terminal === "+" ? 0 : 1),
      ),
    );
    for (const { terminal } of targets) pads.set(terminal, rank);
    let hub = targets[0] ?? sources[0];
    if (passed.length > 0) {
      const terminal = passed.map((pad) => pad.terminal).join(" – ");
      passes.set(net, rank);
      labels.set(net, terminal);
      hub = { part: "adapter", terminal };
    }
    const plus =
      sources.length > 0 && sources.every(({ terminal }) => terminal === "+");
    // A cable has two ends, so all others go to one terminal of the net.
    for (const end of [...sources, ...targets]) {
      if (!hub || end === hub) continue;
      // Cables run from left to right. A terminal belongs to one net only.
      const onward = hub.part === "adapter" && end.part === "dut";
      cables.push({
        id: `${end.part}.${end.terminal}`,
        net,
        from: onward ? hub : end,
        to: onward ? end : hub,
        plus: end.part === "dut" ? plus : end.terminal === "+",
      });
    }
  }

  const height = (count: number) =>
    Math.max(300, PAD_TOP + count * PAD_STEP + PAD_TOP - PAD_STEP);
  const hasAdapter = passes.size > 0 || setup.adapter.name !== "";
  const column =
    order.length * (DEVICE.height + DEVICE.gap) - DEVICE.gap;
  const middle =
    Math.max(height(pads.size), height(passes.size), column) / 2;
  const board = (x: number, joined: Map<string, number>): Board => ({
    x,
    y: middle - height(joined.size) / 2,
    height: height(joined.size),
    pads: [...joined]
      // In the order of the instruments, so that few cables cross.
      .sort(([, a], [, b]) => a - b)
      .map(([id], i) => ({
        id,
        terminal: joined === passes ? labels.get(id)! : id,
        top: PAD_TOP + i * PAD_STEP,
      })),
  });
  const next = DEVICE.width + GAP;
  const adapter = hasAdapter ? board(next, passes) : null;
  if (adapter) {
    cables
      .filter(({ from, to }) => order.includes(from.part) && to.part === "dut")
      .forEach((cable, i) => {
        cable.below = adapter.y + adapter.height + (i + 2) * BELOW_STEP;
      });
  }
  return {
    devices: order.map((name, i) => ({
      name,
      x: 0,
      y: middle - column / 2 + i * (DEVICE.height + DEVICE.gap),
    })),
    adapter,
    dut: board(hasAdapter ? next + ADAPTER_WIDTH + GAP : next, pads),
    cables,
  };
}
