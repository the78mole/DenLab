/** Where the parts of a setup are on the test bench and what joins them. */
import type { Instrument, Setup } from "./service";

export const DEVICE = { width: 400, height: 320, gap: 56 };
export const DUT_WIDTH = 300;
const DUT_X = DEVICE.width + 220;
const PAD_TOP = 70;
const PAD_STEP = 48;

export interface Cable {
  id: string;
  net: string;
  from: { part: string; terminal: string };
  to: { part: string; terminal: string };
}

export interface Layout {
  devices: { name: string; x: number; y: number }[];
  dut: { x: number; y: number; height: number; pads: Pad[] };
  cables: Cable[];
}

export interface Pad {
  terminal: string;
  /** Distance from the top edge of the device under test. */
  top: number;
}

const split = (text: string) => {
  // The terminal may contain a dot, the name of an instrument may not.
  const dot = text.indexOf(".");
  return { part: text.slice(0, dot), terminal: text.slice(dot + 1) };
};

/**
 * The device under test is in the middle. All classes that exist are sources,
 * so all instruments are on its left.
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
  for (const [net, texts] of Object.entries(setup.connections)) {
    const terminals = texts.map(split);
    const rank = Math.min(
      ...terminals
        .filter(({ part }) => part !== "dut")
        .map(({ part, terminal }) => {
          return order.indexOf(part) * 2 + (terminal === "+" ? 0 : 1);
        }),
    );
    for (const { part, terminal } of terminals) {
      if (part === "dut") pads.set(terminal, rank);
    }
    // A cable has two ends, so all others go to one terminal of the net.
    const hub = terminals.find(({ part }) => part === "dut") ?? terminals[0]!;
    for (const from of terminals) {
      if (from === hub) continue;
      // A terminal belongs to one net only.
      const id = `${from.part}.${from.terminal}`;
      cables.push({ id, net, from, to: hub });
    }
  }

  const height = Math.max(
    300,
    PAD_TOP + pads.size * PAD_STEP + PAD_TOP - PAD_STEP,
  );
  const column =
    order.length * (DEVICE.height + DEVICE.gap) - DEVICE.gap;
  const middle = Math.max(height, column) / 2;
  return {
    devices: order.map((name, i) => ({
      name,
      x: 0,
      y: middle - column / 2 + i * (DEVICE.height + DEVICE.gap),
    })),
    dut: {
      x: DUT_X,
      y: middle - height / 2,
      height,
      pads: [...pads]
        // In the order of the instruments, so that few cables cross.
        .sort(([, a], [, b]) => a - b)
        .map(([terminal], i) => ({ terminal, top: PAD_TOP + i * PAD_STEP })),
    },
    cables,
  };
}
