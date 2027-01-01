import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { App } from "../src/App";
import type { Test } from "../src/test";

const INSTRUMENT = {
  name: "supply",
  class: "PowerSupply",
  simulated: true,
  connection: "connected",
  error: null,
  info: { manufacturer: "", model: "Simulated", serial_number: "1", output_stays_on: false },
  limits: { volt: 30, negative_volt: null, ampere: null, ampere_in: null, lowest_volt: null, watt: null },
  ratings: null,
  state: {
    time: "2026-12-27T00:00:00Z",
    output_on: false,
    set_volt: 1,
    set_ampere: 1,
    volt: 0,
    ampere: 0,
    watt: 0,
    regulation: null,
    tripped: null,
    controls_locked: false,
  },
  warnings: [],
  notes: [],
};
const TEST: Test = {
  name: "Board",
  steps: [
    {
      name: "Rises",
      duration: "30 s",
      signals: {
        vin: {
          type: "dc_supply",
          hi: "dut.VIN",
          lo: "dut.GND",
          events: [
            { at: "0 s", voltage: "12 V", current_limit: "1 A", output: true },
            { at: "28 s", current_limit: "0.5 A" },
          ],
        },
        coil: {
          type: "dc_supply",
          hi: "second.+",
          lo: "second.-",
          events: [{ at: "3 s", voltage: "5 V" }],
        },
      },
      expected: [{ signal: "vin", from: "1 s", to: "2 s", voltage: { min: "11.9 V" } }],
    },
  ],
};

const GENERATOR = {
  ...INSTRUMENT,
  name: "gen",
  class: "FunctionGenerator",
  limits: { ...INSTRUMENT.limits, volt: 5, load_ohm: null },
};
const SCOPE = { ...INSTRUMENT, name: "scope", class: "Oscilloscope", state: null };
const AMPLIFIER: Test = {
  name: "Amplifier",
  steps: [
    {
      name: "Gain",
      duration: "2 s",
      signals: {
        in: {
          type: "waveform",
          hi: "dut.IN",
          lo: "dut.GND",
          events: [
            { at: "0 s", shape: "sine", frequency: "1 kHz", amplitude: "1 V", output: true },
          ],
        },
      },
      captures: {
        shape: {
          at: "1 s",
          time_per_div: "200 us",
          channels: {
            in: {
              hi: "dut.IN",
              lo: "dut.GND",
              volt_per_div: "1 V",
              expected: { peak_to_peak: { min: "1.9 V" } },
            },
          },
        },
      },
      model: {
        amp: { type: "amplifier", signal: "in", hi: "dut.OUT", lo: "dut.GND", gain: 4 },
      },
    },
  ],
};

/** Requests other than those that only read. */
let sent: [string, any][];
let queries: string[];
let problem: string | null;
let unchecked: string[];
let synced: object[];
let simulated: boolean;
/** Instead of two power supplies. */
let amplifier: boolean;
let live: () => void;
let repeated: ReturnType<typeof setInterval> | undefined;

const button = (name: string | RegExp) =>
  screen.getByRole<HTMLButtonElement>("button", { name });
const click = (name: string | RegExp) =>
  act(async () => fireEvent.click(button(name)));
async function enter(label: string, value: string) {
  const field = screen.getByLabelText<HTMLInputElement>(label);
  await act(async () => {
    fireEvent.change(field, { target: { value } });
  });
  await act(async () => {
    fireEvent.keyDown(field, { key: "Enter" });
  });
}
const device = () => within(screen.getByRole("article", { name: "supply" }));
const shown = () => device().getByTestId("volt").textContent;
/** Instruments with an event at the selected time. */
const signalsShown = () =>
  within(screen.getByRole("region", { name: "Timeline" }))
    .queryAllByLabelText(/^Transition of/)
    .map((select) => select.getAttribute("aria-label")!.split(" ")[2]);
/** The test that would be saved now. */
async function saved(): Promise<Test> {
  await click("Save");
  return sent.findLast(([name]) => name.startsWith("PUT"))![1].test;
}

beforeEach(() => {
  // jsdom has no dialogs.
  HTMLDialogElement.prototype.show = function () {
    this.open = true;
  };
  sent = [];
  queries = [];
  problem = null;
  unchecked = [];
  synced = [];
  simulated = true;
  amplifier = false;
  vi.stubGlobal(
    "WebSocket",
    class {
      onmessage?: (message: { data: string }) => void;
      close() {}
      constructor() {
        // Again and again, as the service does. Otherwise the connection counts
        // as lost if a test takes longer than two seconds.
        live = () => {
          clearInterval(repeated);
          repeated = setInterval(send, 500);
          send();
        };
        const send = () =>
          act(() =>
            this.onmessage!({
              data: JSON.stringify({
                instruments: amplifier
                  ? [GENERATOR, SCOPE].map((one) => ({ ...one, simulated }))
                  : ["supply", "second"].map((name) => ({ ...INSTRUMENT, name, simulated })),
                recording: null,
              }),
            }),
          );
      }
    },
  );
  // React Flow needs it, and jsdom does not have it.
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  vi.stubGlobal("fetch", async (address: URL, options: RequestInit = {}) => {
    const path = address.pathname.replace("/api/v1/", "");
    const method = options.method ?? "GET";
    if (method !== "GET") {
      const body = options.body ? JSON.parse(String(options.body)) : null;
      sent.push([`${method} ${path}`, body]);
      if (address.search) queries.push(address.search);
      if (path === "test/check") return Response.json({ problem, unchecked, synced });
      if (method === "PUT" && body.version === "old") {
        return Response.json({ error: { message: "changed by somebody" } }, { status: 409 });
      }
      return Response.json({ name: "board", version: "2", test: body?.test });
    }
    const answers: Record<string, object> = {
      service: { version: "1", setup: "/lab.yaml", setup_changed: false },
      setup: {
        station: { name: "" },
        adapter: { name: "" },
        dut: { name: "" },
        connections: amplifier
          ? { in: ["gen.OUT", "scope.CH1", "dut.IN"], ground: ["gen.GND", "scope.GND", "dut.GND"] }
          : { vin: ["supply.+", "dut.VIN"], ground: ["supply.-", "dut.GND"] },
      },
      tests: ["board"],
      "tests/board": { name: "board", version: "1", test: amplifier ? AMPLIFIER : TEST, problem: null },
      recordings: {
        running: null,
        recordings: [
          { id: "7", started: "2026-12-27T00:00:00Z", stopped: "2026-12-27T00:01:00Z", size: 1 },
        ],
      },
      "recordings/7/test": { test: TEST, notes: ["OVP had switched off"] },
    };
    return Response.json(answers[path]);
  });
});

afterEach(() => {
  clearInterval(repeated);
  cleanup();
  vi.unstubAllGlobals();
});

async function open() {
  render(<App />);
  live();
  await screen.findByText(/lab.yaml/);
  await click("Tests");
  await act(async () => fireEvent.click(await screen.findByRole("button", { name: "board" })));
  await screen.findByRole("region", { name: "Timeline" });
}

/** @relation(TST-030, TST-031, TST-032, TST-034, scope=function) */
test("a ramp is made on the timeline without setting an instrument", async () => {
  await open();
  expect(shown()).toBe("12.000");
  await enter("Time", "10");
  await act(async () => {
    fireEvent.pointerDown(screen.getByRole("article", { name: "supply" }));
  });
  await click("Hold values of supply here");
  await enter("Time", "20 s");
  await act(async () => {
    fireEvent.change(device().getByLabelText("Voltage in V"), { target: { value: "24" } });
  });
  await act(async () => {
    fireEvent.click(device().getByRole("button", { name: "Set" }));
  });
  await act(async () => {
    fireEvent.change(screen.getByLabelText("Transition of supply at 20 s"), {
      target: { value: "linear" },
    });
  });
  // Forwards and backwards, also with the slider.
  await act(async () => {
    fireEvent.change(screen.getByLabelText("Selected time"), { target: { value: "15.04" } });
  });
  expect(shown()).toBe("18.000");
  expect(device().getByText("Ramp until 20 s")).toBeTruthy();
  await click("Next event");
  expect(shown()).toBe("24.000");
  expect(signalsShown()).toEqual(["supply"]);
  await enter("Time", "25");
  await act(async () => {
    fireEvent.click(device().getByRole("button", { name: "Off" }));
  });

  const { signals, expected } = (await saved()).steps[0]!;
  expect(signals["vin"]!.events).toEqual([
    { at: "0 s", voltage: "12 V", current_limit: "1 A", output: true },
    { at: "10 s", voltage: "12 V", current_limit: "1 A" },
    { at: "20 s", voltage: "24 V", transition: "linear" },
    { at: "25 s", output: false },
    { at: "28 s", current_limit: "0.5 A" },
  ]);
  expect(signals["coil"]).toEqual(TEST.steps[0]!.signals["coil"]);
  expect(expected).toEqual(TEST.steps[0]!.expected);
  await act(() => new Promise((done) => setTimeout(done, 250)));
  const commands = new Set(sent.map(([name]) => name));
  expect([...commands].sort()).toEqual(["POST test/check", "PUT tests/board"]);
});

/** @relation(TST-033, scope=function) */
test("all instruments share one timeline", async () => {
  await open();
  expect(screen.getAllByRole("article", { name: /supply|second/ })).toHaveLength(2);
  expect(screen.getAllByRole("slider")).toHaveLength(1);
  // It stops at the events of all of them.
  await click("Next event");
  expect(signalsShown()).toEqual(["second"]);
});

/** @relation(TST-032, scope=function) */
test("the selected step and time stay inside of the test", async () => {
  await open();
  await enter("Time", "30");
  await enter("Duration", "28 s");
  expect(screen.getByLabelText<HTMLInputElement>("Time").value).toBe("28 s");
  await click("Add step");
  const step = () => screen.getByLabelText<HTMLSelectElement>("Step").selectedOptions[0]!.text;
  expect(step()).toBe("2 of 2: New step");
  await click("Undo");
  expect(step()).toBe("1 of 1: Rises");
  await click("Add step");
  await click("Delete step");
  expect(step()).toBe("1 of 1: Rises");
});

/** @relation(TST-032, scope=function) */
test("a wrong value says what can be entered", async () => {
  await open();
  await enter("Duration", "abc");
  expect(screen.getByRole("alert").textContent).toContain("more than 0 s");
  await enter("Duration", "40 s");
  expect(screen.queryByRole("alert")).toBe(null);
  expect((await saved()).steps[0]!.duration).toBe("40 s");
});

test("closing the details returns to where they were opened", async () => {
  await open();
  const details = device().getByRole("button", { name: "Details" });
  details.focus();
  await act(async () => fireEvent.click(details));
  const dialog = screen.getByRole("dialog");
  within(dialog).getByRole("button", { name: "Close" }).focus();
  await act(async () => fireEvent.keyDown(dialog, { key: "Escape" }));
  expect(document.activeElement).toBe(details);
  // Other details replace them.
  await act(async () => fireEvent.click(details));
  const others = within(screen.getByRole("article", { name: "second" }));
  const second = others.getByRole("button", { name: "Details" });
  second.focus();
  await act(async () => fireEvent.click(second));
  screen.getByRole("dialog", { name: "Details of second" });
  expect(document.activeElement).toBe(second);
});

/** @relation(TST-037, scope=function) */
test("a double click opens all events of an instrument", async () => {
  await open();
  await act(async () => {
    fireEvent.doubleClick(screen.getByRole("article", { name: "supply" }));
  });
  const details = within(screen.getByRole("dialog"));
  details.getByText("12 V, up to 1 A, output on");
  details.getByText("up to 0.5 A");
});

/** @relation(TST-001, TST-011, TST-012, scope=function) */
test("expected values and the model are entered apart from each other", async () => {
  await open();
  await act(async () => {
    fireEvent.doubleClick(screen.getByRole("article", { name: "supply" }));
  });
  const field = (label: string, i: number) =>
    screen.getAllByLabelText<HTMLInputElement>(label)[i]!;
  async function fill(label: string, i: number, value: string) {
    await act(async () => fireEvent.change(field(label, i), { target: { value } }));
    await act(async () => fireEvent.blur(field(label, i)));
  }
  // Nothing is filled in but the time.
  await fill("Lowest voltage", 0, "11,8");
  await click("Add expected value");
  expect(field("Highest voltage", 1).value).toBe("");
  await fill("From", 1, "5");
  await fill("Highest current", 1, "600 mA");
  await fill("Lowest voltage", 1, "12 A");
  expect(field("Lowest voltage", 1).getAttribute("aria-invalid")).toBe("true");
  await fill("Lowest voltage", 1, "");
  await act(async () => fireEvent.click(screen.getByLabelText("This step has a model, for all signals")));
  await enter("Resistance here, empty if nothing is connected", "0.048 kOhm");

  let step = (await saved()).steps[0]!;
  expect(step.expected).toEqual([
    { signal: "vin", from: "1 s", to: "2 s", voltage: { min: "11.8 V" } },
    { signal: "vin", from: "5 s", to: "30 s", current: { max: "0.6 A" } },
  ]);
  expect(step.model).toEqual({
    load: { type: "load", hi: "dut.VIN", lo: "dut.GND", resistance: "48 Ohm" },
  });

  // @relation(TST-013, scope=line)
  await click("Add model");
  await click("Add model");
  await fill("Name", 1, "fault");
  expect(field("Name", 1).getAttribute("aria-invalid")).toBe("true");
  await fill("Name", 1, "too much");
  await fill("Resistance here", 0, "");
  await fill("Resistance here", 1, "50");
  await act(async () =>
    fireEvent.change(field("The step must", 1), { target: { value: "pass" } }),
  );
  step = (await saved()).steps[0]!;
  expect(step.variants).toEqual({
    fault: { must: "fail", model: {} },
    "too much": {
      must: "pass",
      model: { load: { type: "load", hi: "dut.VIN", lo: "dut.GND", resistance: "50 Ohm" } },
    },
  });
  await act(async () => fireEvent.click(screen.getAllByRole("button", { name: "Delete" }).at(-1)!));
  await act(async () => fireEvent.click(screen.getAllByRole("button", { name: "Delete" }).at(-1)!));
  expect((await saved()).steps[0]!.variants).toBe(undefined);

  await fill("Lowest voltage", 0, "");
  await act(async () => fireEvent.click(screen.getAllByRole("button", { name: "Delete" })[0]!));
  await enter("Resistance here, empty if nothing is connected", "");
  step = (await saved()).steps[0]!;
  expect([step.expected!.length, step.model]).toEqual([1, {}]);
  await act(async () => fireEvent.click(screen.getByLabelText("This step has a model, for all signals")));
  expect((await saved()).steps[0]!.model).toBe(undefined);
});

/** @relation(TST-039, scope=function) */
test("a wait point is added at the selected time and shown on the timeline", async () => {
  await open();
  await act(async () => {
    fireEvent.doubleClick(screen.getByRole("article", { name: "supply" }));
  });
  await enter("Time", "5");
  await click("Add wait point at 5 s");
  expect(button("There is a wait point at 5 s").disabled).toBe(true);
  await enter("At least", "11.5");
  await enter("Must last", "200 ms");
  await enter("Longest wait", "0");
  const longest = screen.getByLabelText("Longest wait");
  expect(longest.getAttribute("aria-invalid")).toBe("true");
  await enter("Longest wait", "20");
  screen.getByText("voltage of vin at least 11.5 V for 0.2 s, no longer than 20 s");
  const point = { at: "5 s", signal: "vin", timeout: "20 s", for: "0.2 s" };
  expect((await saved()).steps[0]!.wait_until).toEqual([{ ...point, voltage: { min: "11.5 V" } }]);

  // Another one before it, for the current.
  await enter("Time", "2");
  await click("Add wait point at 2 s");
  const measured = screen.getAllByLabelText("Measured")[0]!;
  await act(async () => fireEvent.change(measured, { target: { value: "current" } }));
  const most = screen.getAllByLabelText("At most")[0]!;
  await act(async () => fireEvent.change(most, { target: { value: "50 mA" } }));
  await act(async () => fireEvent.blur(most));
  expect((await saved()).steps[0]!.wait_until).toEqual([
    { at: "2 s", signal: "vin", timeout: "10 s", current: { max: "0.05 A" } },
    { ...point, voltage: { min: "11.5 V" } },
  ]);

  await click("Next event");
  await click("Next event");
  expect(screen.getByLabelText<HTMLInputElement>("Time").value).toBe("5 s");
  await click("Go to the wait point at 2 s");
  await click("Delete wait point at 2 s");
  expect((await saved()).steps[0]!.wait_until).toHaveLength(1);
});

test("problems are shown and changes can be undone", async () => {
  await open();
  problem = "step \"Rises\": 90 V is above the limit";
  await enter("Duration", "0");
  expect(screen.getByLabelText<HTMLInputElement>("Duration").getAttribute("aria-invalid")).toBe("true");
  await enter("Duration", "40 s");
  await screen.findByText(problem);
  expect(button("Discard changes")).toBeTruthy();
  await click("Undo");
  expect(screen.getByLabelText<HTMLInputElement>("Duration").value).toBe("30 s");
  expect(button("Save").disabled).toBe(true);
  expect(button("Close")).toBeTruthy();
});

// @relation(TST-035, scope=function)
test("instruments whose driver cannot check values are shown", async () => {
  await open();
  expect(screen.queryByText(/The values are checked/)).toBeNull();
  await screen.findByText(/The values are checked/);
  unchecked = ["supply"];
  await enter("Duration", "40 s");
  expect(screen.queryByText(/The values are checked/)).toBeNull();
  await screen.findByText(/not whether these instruments accept the values: supply/);
  expect(button("Save").disabled).toBe(false);
});

test("another name saves a new file", async () => {
  await open();
  fireEvent.change(screen.getByLabelText("File"), { target: { value: "copy" } });
  await click("Save");
  const [path, { version }] = sent.findLast(([name]) => name.startsWith("PUT"))!;
  expect([path, version]).toEqual(["PUT tests/copy", null]);
  // The next one is a change of this file.
  await enter("Name of the step", "Other");
  await click("Save");
  expect(sent.findLast(([name]) => name.startsWith("PUT"))![1].version).toBe("2");
});

/** @relation(TST-005, scope=function) */
test("a recording becomes a test", async () => {
  render(<App />);
  live();
  await screen.findByText(/lab.yaml/);
  await click("Recordings");
  await act(async () => fireEvent.click(await screen.findByRole("button", { name: "Make test of 7" })));
  await screen.findByText("OVP had switched off");
  // It is still there after a look at another view.
  await click("Panels");
  await click("Tests");
  expect(button("Discard changes")).toBeTruthy();
  // Another one does not replace it, and says so.
  await click("Recordings");
  await act(async () => fireEvent.click(await screen.findByRole("button", { name: "Make test of 7" })));
  expect(screen.getByRole("alert").textContent).toContain("Save or discard them first");
  expect(await saved()).toEqual(TEST);
});

/** @relation(TST-006, scope=function) */
test("a test runs as it is shown, and the live values follow", async () => {
  await open();
  await enter("Duration", "40 s");
  await click("Run");
  const [path, test] = sent.findLast(([name]) => name.includes("start"))!;
  expect([path, test.steps[0].duration]).toEqual(["POST test/start", "40 s"]);
  expect(queries.at(-1)).toBe("?real=false");
  expect(button("Test bench").getAttribute("aria-pressed")).toBe("true");
});

/** @relation(TST-010, scope=function) */
test("real instruments need a consent for every run", async () => {
  simulated = false;
  await open();
  const started = () => sent.some(([name]) => name === "POST test/start");
  await click("Run");
  screen.getByText(/switches real outputs: supply, second/);
  // It does not count for another test.
  await enter("Duration", "40 s");
  expect(screen.queryByText(/switches real outputs/)).toBe(null);
  await click("Run");
  expect(started()).toBe(false);
  await click("Run on real instruments");
  expect(started()).toBe(true);
  expect(queries.at(-1)).toBe("?real=true");
});

/** @relation(SYN-007, SYN-011, scope=function) */
test("a signal can be made to start with another one", async () => {
  synced = [
    {
      step: 1,
      started: "signal",
      name: "coil",
      signal: "vin",
      delay: 5e-4,
      path: null,
      problem: "DenLab knows no trigger from supply to second",
      time_error: null,
    },
  ];
  await open();
  // The check runs a moment after the last change.
  const path = await screen.findByText(/no trigger path: DenLab knows no trigger/);
  expect(path.textContent).toBe(
    "Step 1, signal coil starts 500 us after vin: no trigger path: DenLab knows no trigger from " +
      "supply to second. Only a simulation runs without it.",
  );
  const second = within(screen.getByRole("article", { name: "second" }));
  await act(async () => fireEvent.click(second.getByRole("button", { name: "Details" })));
  const starts = screen.getByLabelText<HTMLSelectElement>("Starts");
  expect([...starts.options].map(({ text }) => text)).toEqual(["at its own time", "with vin"]);
  await act(async () => fireEvent.change(starts, { target: { value: "with vin" } }));
  await enter("Delay", "2 s");
  await enter("Largest time error, empty if any is good", "1 us");
  expect(screen.getByRole("button", { name: "Go to 2 s" })).toBeTruthy();
  // The time is still 0 s, which is before the start.
  await act(async () => fireEvent.click(second.getByRole("button", { name: "On" })));
  expect(second.getByText(/starts at 2 s together with vin. Select that time/)).toBeTruthy();
  const { coil } = (await saved()).steps[0]!.signals;
  expect(coil!.sync).toEqual({ signal: "vin", delay: "2 s", max_time_error: "1 us" });
  expect(coil!.events).toEqual([{ at: "0 s", voltage: "5 V" }]);
});

/** @relation(TST-031, TST-034, TST-041, INS-031, scope=function) */
test("a waveform is changed on the timeline, and its captures are kept", async () => {
  amplifier = true;
  await open();
  await click("Next event");
  expect(screen.getByLabelText<HTMLInputElement>("Time").value).toBe("1 s");
  expect(screen.getByText(/in, 200 us per division, starts at once/)).toBeTruthy();
  const generator = () => within(screen.getByRole("article", { name: "gen" }));
  await act(async () => fireEvent.click(generator().getByRole("button", { name: "Details" })));
  // The editor could not add the amplifier again.
  const model = screen.getByLabelText<HTMLInputElement>("This step has a model, for all signals");
  expect([model.checked, model.disabled]).toEqual([true, true]);
  expect(screen.getByText(/amplifier from dut.OUT to dut.GND, 4 times the signal in/)).toBeTruthy();
  const signal = within(screen.getByRole("form", { name: "Signal" }));
  await act(async () => {
    fireEvent.change(signal.getByLabelText("Shape"), { target: { value: "square" } });
    fireEvent.change(signal.getByLabelText(/^Offset/), { target: { value: "-500 mV" } });
  });
  await act(async () => fireEvent.submit(screen.getByRole("form", { name: "Signal" })));
  const test = await saved();
  expect(test.steps[0]!.signals["in"]!.events).toEqual([
    AMPLIFIER.steps[0]!.signals["in"]!.events[0],
    { at: "1 s", shape: "square", offset: "-0.5 V" },
  ]);
  expect(test.steps[0]!.captures).toEqual(AMPLIFIER.steps[0]!.captures);
  // Nothing has reached the instrument.
  expect(sent.filter(([name]) => !/^(POST test\/check|PUT)/.test(name))).toEqual([]);

  const scope = within(screen.getByRole("article", { name: "scope" }));
  await act(async () => fireEvent.click(scope.getByRole("button", { name: "Details" })));
  expect(screen.getByText(/at least 1.9 V/)).toBeTruthy();
  await click("Delete capture shape");
  expect((await saved()).steps[0]!.captures).toBeUndefined();
  await act(async () => fireEvent.click(generator().getByRole("button", { name: "Details" })));
  await click("Delete amplifier amp");
  expect((await saved()).steps[0]!.model).toEqual({});
});

/** @relation(TST-006, scope=function) */
test("a real oscilloscope needs a consent too", async () => {
  [amplifier, simulated] = [true, false];
  await open();
  await click("Run");
  expect(screen.getByRole("alert").textContent).toContain("gen, scope");
});
