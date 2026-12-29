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
  /** It carries a signal: it leads to an input of a measuring instrument, or a
   * function generator feeds it. */
  signal: boolean;
  /** Which side of the device under test it is on. */
  side: Side;
  /** It passes below the boards between these positions without touching them. */
  below?: { left: number; right: number; y: number };
}

/** Sources are on the left, measuring instruments on the right. */
export type Side = "left" | "right";

export interface Layout {
  devices: { name: string; x: number; y: number }[];
  /** Only if the setup has a test adapter. */
  adapter: Board | null;
  /** The part of the test adapter that leads to the measuring instruments. */
  adapterRight: Board | null;
  dut: Board;
  cables: Cable[];
}

export interface Board {
  x: number;
  y: number;
  height: number;
  pads: Pad[];
  /** Contacts on the right edge. Only the device under test has both. */
  taps: Pad[];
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

/** What is on one side of the device under test. */
interface Half {
  order: string[];
  cables: Cable[];
  /** Position of the first instrument terminal that a pad is joined to. */
  pads: Map<string, number>;
  /** The same for the test adapter, which has one pad for every net. */
  passes: Map<string, number>;
  labels: Map<string, string>;
}

type End = Cable["from"];

const isGround = ({ terminal }: End) => terminal === "-" || terminal === "GND";

function half(side: Side, order: string[], others: string[], setup: Setup): Half {
  const cables: Cable[] = [];
  const pads = new Map<string, number>();
  const passes = new Map<string, number>();
  const labels = new Map<string, string>();
  for (const [net, texts] of Object.entries(setup.connections)) {
    const terminals = texts.map(split);
    const own = terminals.filter(({ part }) => order.includes(part));
    const opposite = terminals.filter(({ part }) => others.includes(part));
    // The left side also has the nets without any instrument.
    if (own.length === 0 && (side === "right" || opposite.length > 0)) continue;
    let targets = terminals.filter(({ part }) => part === "dut");
    const passed = terminals.filter(({ part }) => part === "adapter");
    if (side === "right" && opposite.length > 0) {
      // The left side joins the terminals of the device under test already.
      targets = targets.slice(0, 1);
    }
    const label = passed.map((pad) => pad.terminal).join(" – ");
    const isSignal = (end: End) =>
      side === "right" ? !isGround(end) : end.terminal === SIGNAL_OUTPUT;
    const signal = own.some(isSignal);
    const across = side === "right" && targets.length === 0 && opposite.length > 0;
    if (across) {
      const hub = passed.length > 0 ? { part: "adapter", terminal: label } : opposite[0]!;
      for (const end of own) {
        cables.push({
          id: `${end.part}.${end.terminal}`,
          net,
          from: end,
          to: hub,
          plus: false,
          signal: !isGround(end),
          side,
          // The caller knows where the boards are.
          below: { left: 0, right: 0, y: 0 },
        });
      }
      continue;
    }
    const rank = Math.min(
      ...own.map(
        ({ part, terminal }) =>
          order.indexOf(part) * 100 +
          (side === "left"
            ? isGround({ part, terminal }) ? 1 : 0
            : INPUTS.indexOf(terminal)),
      ),
    );
    for (const { terminal } of targets) pads.set(terminal, rank);
    let hub = targets[0] ?? own[0];
    if (passed.length > 0) {
      passes.set(net, rank);
      labels.set(net, label);
      hub = { part: "adapter", terminal: label };
    }
    const plus = own.length > 0 && own.every(({ terminal }) => terminal === "+");
    // A cable has two ends, so all others go to one terminal of the net.
    for (const end of [...own, ...targets]) {
      if (!hub || end === hub) continue;
      // Cables run from the instruments to the device under test. A terminal
      // belongs to one net only.
      const board = end.part === "dut";
      const onward = hub.part === "adapter" && board;
      cables.push({
        id: `${side === "right" && board ? "right " : ""}${end.part}.${end.terminal}`,
        net,
        from: onward ? hub : end,
        to: onward ? end : hub,
        plus: board ? plus : end.terminal === "+",
        signal: board ? signal : isSignal(end),
        side,
      });
    }
  }
  return { order, cables, pads, passes, labels };
}

/** Terminal of a function generator. The other one is "GND". */
export const SIGNAL_OUTPUT = "OUT";

/** Terminals of an oscilloscope, from top to bottom. */
export const INPUTS = ["CH1", "CH2", "CH3", "CH4", "GND"];

/**
 * The device under test is in the middle, sources are on its left and measuring
 * instruments on its right. The test adapter is in between.
 *
 * @relation(MOD-010, TST-036, TST-038, scope=function)
 */
export function layout(
  instruments: { name: string; class?: Instrument["class"] }[],
  setup: Setup,
): Layout {
  const measures = (part: { class?: Instrument["class"] }) =>
    part.class === "Oscilloscope";
  const names = (parts: typeof instruments) => parts.map(({ name }) => name);
  const sources = names(instruments.filter((part) => !measures(part)));
  const meters = names(instruments.filter(measures));
  const left = half("left", sources, meters, setup);
  const right = half("right", meters, sources, setup);

  const height = (count: number) =>
    Math.max(300, PAD_TOP + count * PAD_STEP + PAD_TOP - PAD_STEP);
  const hasAdapter =
    left.passes.size > 0 ||
    (setup.adapter.name !== "" && right.passes.size === 0);
  const column = (count: number) =>
    count * (DEVICE.height + DEVICE.gap) - DEVICE.gap;
  const counts = [left.pads, right.pads, left.passes, right.passes];
  const middle =
    Math.max(
      ...counts.map(({ size }) => height(size)),
      column(sources.length),
      column(meters.length),
    ) / 2;
  const contacts = (joined: Map<string, number>, label: (id: string) => string) =>
    [...joined]
      // In the order of the instruments, so that few cables cross.
      .sort(([, a], [, b]) => a - b)
      .map(([id], i) => ({ id, terminal: label(id), top: PAD_TOP + i * PAD_STEP }));
  const board = (x: number, pads: Pad[], taps: Pad[] = []): Board => {
    const own = height(Math.max(pads.length, taps.length));
    return { x, y: middle - own / 2, height: own, pads, taps };
  };
  const passing = ({ passes, labels }: Half) =>
    contacts(passes, (id) => labels.get(id)!);
  const same = (id: string) => id;

  let x = sources.length > 0 || meters.length === 0 ? DEVICE.width + GAP : 0;
  const place = (width: number) => {
    const at = x;
    x += width + GAP;
    return at;
  };
  const adapter = hasAdapter ? board(place(ADAPTER_WIDTH), passing(left)) : null;
  const dut = board(place(DUT_WIDTH), contacts(left.pads, same), contacts(right.pads, same));
  const adapterRight =
    right.passes.size > 0 ? board(place(ADAPTER_WIDTH), passing(right)) : null;

  const below = (board: Board, i: number) =>
    board.y + board.height + (i + 2) * BELOW_STEP;
  for (const [beside, cables, order] of [
    [adapter, left.cables, sources],
    [adapterRight, right.cables, meters],
  ] as const) {
    if (!beside) continue;
    cables
      .filter(({ from, to }) => order.includes(from.part) && to.part === "dut")
      .forEach((cable, i) => {
        cable.below = {
          left: beside.x,
          right: beside.x + ADAPTER_WIDTH,
          y: below(beside, i),
        };
      });
  }
  right.cables
    .filter((cable) => cable.below?.y === 0)
    .forEach((cable, i) => {
      const passed = [dut, adapterRight, cable.to.part === "adapter" ? null : adapter]
        .filter((board) => board !== null);
      const lowest = passed.map((board) => below(board, i + left.cables.length));
      cable.below = {
        left: Math.min(...passed.map((board) => board.x)),
        right: adapterRight ? adapterRight.x + ADAPTER_WIDTH : dut.x + DUT_WIDTH,
        y: Math.max(...lowest),
      };
    });

  const devices = (order: string[], x: number) =>
    order.map((name, i) => ({
      name,
      x,
      y: middle - column(order.length) / 2 + i * (DEVICE.height + DEVICE.gap),
    }));
  return {
    devices: [...devices(sources, 0), ...devices(meters, x)],
    adapter,
    adapterRight,
    dut,
    cables: [...left.cables, ...right.cables],
  };
}
