import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { App } from "../src/App";
import { STALE_AFTER, type Instrument, type Recording, type Signal, type SupplyState } from "../src/service";

/** Service that the test plays. */
class FakeSocket {
  static all: FakeSocket[] = [];
  onmessage: ((message: { data: string }) => void) | null = null;
  onclose: (() => void) | null = null;
  close = vi.fn();
  constructor(readonly address: URL) {
    FakeSocket.all.push(this);
  }
}

const parts = { station: { name: "" }, adapter: { name: "" } };

const STATE: SupplyState = {
  time: "2026-12-26T21:00:00.000Z",
  output_on: false,
  set_volt: 5,
  set_ampere: 0.1,
  volt: 0,
  ampere: 0,
  watt: 0,
  regulation: null,
  tripped: null,
  controls_locked: false,
  signal: null,
};

function supply(
  state: Partial<SupplyState> | null = {},
  rest: Partial<Instrument> = {},
): Instrument {
  return {
    name: "supply",
    instrument: rest.name ?? "supply",
    class: "PowerSupply",
    simulated: true,
    connection: "connected",
    error: null,
    info: {
      manufacturer: "DenLab",
      model: "Simulated",
      serial_number: "1",
      output_stays_on: false,
    },
    limits: { volt: 12, negative_volt: null, ampere: 1, ampere_in: null, lowest_volt: null, watt: null, load_ohm: null },
    ratings: null,
    state: state && { ...STATE, ...state },
    warnings: [],
    notes: [],
    ...rest,
  };
}

/** Requests to change something, and what the service answers to them. */
let requests: [string, unknown][];
let setup: object;
let recordings: object;
let recording: Recording | null;
let answer: () => Promise<Response> | Response;

const send = (...instruments: Instrument[]) =>
  act(() =>
    FakeSocket.all.at(-1)!.onmessage!({ data: JSON.stringify({ instruments, recording }) }),
  );
const button = (name: string) =>
  screen.getByRole<HTMLButtonElement>("button", { name });
const field = (name: string) =>
  screen.getByRole<HTMLInputElement>("textbox", { name });
const click = (name: string) => act(async () => button(name).click());
const enter = (name: string, value: string) =>
  fireEvent.change(field(name), { target: { value } });

beforeEach(() => {
  FakeSocket.all = [];
  requests = [];
  setup = { ...parts, dut: { name: "" }, connections: {} };
  recordings = { running: null, recordings: [] };
  recording = null;
  answer = () => Response.json({});
  vi.stubGlobal("WebSocket", FakeSocket);
  vi.stubGlobal("fetch", async (address: URL, options: RequestInit) => {
    if (address.pathname === "/api/v1/service") {
      return Response.json({ version: "1", setup: "/lab.yaml", setup_changed: true });
    }
    if (address.pathname === "/api/v1/recordings") {
      return Response.json(recordings);
    }
    if (address.pathname === "/api/v1/setup") {
      return "error" in setup
        ? Response.json(setup, { status: 500 })
        : Response.json(setup);
    }
    const body = options.body ? JSON.parse(String(options.body)) : null;
    requests.push([`${options.method} ${address.pathname}${address.search}`, body]);
    return answer();
  });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

/** @relation(INS-018, scope=function) */
test("a fixed value cannot be entered, and possible ones are shown", () => {
  const ratings = {
    min_volt: 3.3,
    max_volt: 5,
    max_ampere: 3,
    max_watt: null,
    max_ampere_in: null,
    max_watt_in: null,
    limits_power: false,
    volts: [3.3, 5],
    fixed_volt: false,
    fixed_ampere: true,
    unswitchable: false,
    switched_with: [],
    signals: null,
    when_off: "disconnected" as const,
    no_external_voltage: false,
    unmeasured_volt: false,
    unmeasured_when_off: false,
  };
  render(<App />);
  send(supply({ volt: null }, { ratings }));
  expect(field("Voltage in V").disabled).toBe(false);
  expect(field("Current in A").disabled).toBe(true);
  screen.getByText("Only 3.3 or 5 V");
  screen.getByText("Fixed");
  expect(screen.getByTestId("volt").textContent).toBe("–––");
  send(supply({ set_volt: null }, { ratings: { ...ratings, fixed_volt: true } }));
  expect(field("Voltage in V").disabled).toBe(true);
  screen.getByText("Fixed or selected on the instrument");
});

/** @relation(OPS-004, scope=function) */
test("every instrument in the setup has a panel", async () => {
  render(<App />);
  expect(FakeSocket.all[0]!.address.href).toBe("ws://localhost:3000/api/v1/live");
  send(supply(), supply({}, { name: "second" }));
  const panels = screen.getAllByRole("region");
  expect(panels.map((p) => within(p).getByRole("heading").textContent)).toEqual([
    "supply",
    "second",
  ]);
  await screen.findByText(/\/lab.yaml.*changed since/);
});

/** @relation(OPS-005, scope=function) */
test("measurements and status follow the messages", () => {
  render(<App />);
  send(supply());
  const status = () =>
    within(screen.getByRole("list", { name: "Status" }))
      .queryAllByRole("listitem")
      .map((item) => item.textContent);
  expect(status()).toEqual([]);

  send(supply({ output_on: true, volt: 4.9996, ampere: 0.05, regulation: "CV" }));
  expect(screen.getByTestId("volt").textContent).toBe("5.000");
  expect(screen.getByTestId("ampere").textContent).toBe("0.050");
  expect(status()).toEqual(["CV"]);
  expect(screen.getByText("on")).toBeTruthy();
  send(supply({ output_on: true, regulation: "CC" }));
  expect(status()).toEqual(["CC"]);
  for (const protection of ["OVP", "OCP"]) {
    send(supply({ tripped: protection }));
    expect(status()).toEqual([protection]);
    screen.getByText(`${protection} has switched off the output.`);
  }
});

/** @relation(OPS-004, scope=function) */
test("set values are sent and the output is switched", async () => {
  render(<App />);
  send(supply());
  expect(field("Voltage in V").value).toBe("5");
  enter("Voltage in V", "3,3");
  // Otherwise the output would come on with the old value.
  expect(button("On").disabled).toBe(true);
  // A new measurement does not overwrite what is being entered.
  send(supply({ volt: 0.001 }));
  expect(field("Voltage in V").value).toBe("3,3");
  await click("Set");
  expect(requests).toEqual([["POST /api/v1/instruments/supply/set", { volt: 3.3 }]]);
  send(supply({ set_volt: 3.3 }));
  expect(field("Voltage in V").value).toBe("3.3");

  await click("On");
  expect(requests.at(-1)).toEqual(["POST /api/v1/instruments/supply/on", null]);
  send(supply({ output_on: true }));
  await click("Off");
  expect(requests.at(-1)).toEqual(["POST /api/v1/instruments/supply/off", null]);
});

/** @relation(SAF-026, scope=function) */
test("shows what an output does while it is off", async () => {
  render(<App />);
  const note = "The output holds 0 V while it is off.";
  send(supply({}, { notes: [note] }));
  screen.getByText(note);
  const detail = "holds 0 V while it is off";
  answer = () =>
    Response.json({
      outputs: [{ name: "supply", off: true }],
      not_switchable: [],
      not_disconnected: [{ name: "supply", detail }],
    });
  await click("All Outputs Off");
  const status = screen.getByText(/supply holds 0 V while it is off\./);
  expect(status.textContent).toContain("All outputs are off.");
  // Only that is no longer certain after some time.
  await waitFor(() => expect(status.textContent).toBe("supply holds 0 V while it is off."), { timeout: 6000 });
}, 10000);

/** @relation(INS-022, SAF-025, SAF-028, scope=function) */
test("a source measure unit has negative voltages and shows its direction", async () => {
  render(<App />);
  const unit = (state: Partial<SupplyState>) =>
    supply(state, {
      class: "SourceMeasureUnit",
      limits: { volt: 12, negative_volt: 5, ampere: 2, ampere_in: 1, lowest_volt: 10, watt: 20, load_ohm: null },
    });
  const direction = () =>
    within(screen.getByRole("list", { name: "Status" }))
      .queryAllByRole("listitem")
      .map((item) => item.textContent);
  send(unit({ output_on: true, volt: 5, ampere: -1, watt: -5, regulation: "CV" }));
  screen.getByText("Limits: -5 V to 12 V, 2 A, 1 A into +, 20 W, at least 10 V while absorbing power");
  expect(direction()).toEqual(["CV", "Absorbs"]);
  expect(screen.getByTestId("ampere").textContent).toBe("-1.000");
  send(unit({ output_on: true, volt: -5, ampere: -1, watt: 5, regulation: "CV" }));
  expect(direction()).toEqual(["CV", "Delivers"]);
  enter("Voltage in V", "-3,3");
  await click("Set");
  expect(requests).toEqual([["POST /api/v1/instruments/supply/set", { volt: -3.3 }]]);
  // @relation(INS-023, SAF-027, scope=line)
  const held = { ampere: 1, highest_volt: 8, lowest_volt: -0 };
  send(unit({ output_on: true, set_volt: null, set_ampere: null, held, at_limit: true, regulation: "CV" }));
  expect(direction()).toContain("At limit");
  // Its driver cannot set one.
  screen.getByText("Holds 1 A between 0 V and 8 V");
  expect(screen.queryByLabelText("Holds", { exact: false })).toBeNull();
});

/** @relation(INS-023, SAF-027, scope=function) */
test("a source measure unit can hold a current", async () => {
  render(<App />);
  const ratings = { volts: [], switched_with: [], holds_current: true } as unknown as Instrument["ratings"];
  const unit = (state: Partial<SupplyState> = {}) =>
    supply(state, { class: "SourceMeasureUnit", ratings });
  const holds = () => screen.getByLabelText<HTMLSelectElement>("Holds", { exact: false });
  send(unit());
  fireEvent.change(holds(), { target: { value: "current" } });
  // It would come on with the old values.
  expect(button("On").disabled).toBe(true);
  enter("Current in A", "-500 mA");
  expect(button("Set").disabled).toBe(true);
  enter("Highest voltage in V", "8");
  await click("Set");
  const held = { ampere: -0.5, highest_volt: 8, lowest_volt: 0 };
  expect(requests).toEqual([["POST /api/v1/instruments/supply/hold", { ampere: -0.5, highest_volt: 8 }]]);

  // The service keeps what is not entered.
  send(unit({ output_on: true, set_volt: null, set_ampere: null, held: { ...held, lowest_volt: -2 } }));
  expect(holds().value).toBe("current");
  expect(holds().disabled).toBe(true);
  expect(field("Lowest voltage in V").value).toBe("-2");
  enter("Current in A", "1");
  await click("Set");
  expect(requests[1]![1]).toEqual({ ampere: 1 });

  // Another client changes to a set voltage, which gives the entry another meaning.
  enter("Current in A", "2");
  send(unit({ output_on: true }));
  expect(holds().value).toBe("current");
  expect(button("Set").disabled).toBe(true);
  // Without the entry, the mode is that of the output.
  fireEvent.keyDown(field("Current in A"), { key: "Escape" });
  expect(holds().value).toBe("voltage");
  expect(button("On").disabled).toBe(true);

  send(unit({ set_volt: null, set_ampere: null, held }));
  fireEvent.change(holds(), { target: { value: "voltage" } });
  enter("Voltage in V", "-1");
  expect(button("Set").disabled).toBe(true);
  enter("Current in A", "1");
  await click("Set");
  expect(requests[2]).toEqual(["POST /api/v1/instruments/supply/set", { volt: -1, ampere: 1 }]);
});

test("a wrong entry is not sent", () => {
  render(<App />);
  send(supply());
  enter("Current in A", "5 V");
  expect(button("Set").disabled).toBe(true);
  fireEvent.submit(field("Current in A").form!);
  screen.getByText("Not a value in A");
  expect(requests).toEqual([]);
  fireEvent.click(button("Discard"));
  expect(field("Current in A").value).toBe("0.1");
});

test("a rejected value stays in the field with the reason", async () => {
  render(<App />);
  send(supply());
  const error = { kind: "rejected", message: "20 V is above the limit of 12 V" };
  answer = () => Response.json({ error }, { status: 422 });
  enter("Voltage in V", "20");
  await click("Set");
  expect(screen.getByRole("alert").textContent).toBe(error.message);
  expect(field("Voltage in V").value).toBe("20");
});

test("off is possible while another command is running", async () => {
  render(<App />);
  send(supply());
  answer = () => new Promise(() => {});
  await click("On");
  expect(button("On").disabled).toBe(true);
  await click("Off");
  expect(requests.map(([path]) => path)).toEqual([
    "POST /api/v1/instruments/supply/on",
    "POST /api/v1/instruments/supply/off",
  ]);
});

/** @relation(SAF-015, scope=function) */
test("shows before switching on that the output stays on", () => {
  render(<App />);
  send(supply());
  const note = /stays on if the connection/;
  expect(screen.queryByText(note)).toBeNull();
  send(supply({ output_on: false }, { notes: ["The output stays on if the connection is lost."] }));
  screen.getByText(note);
});

/** @relation(SAF-014, scope=function) */
test("warnings of the service are shown", () => {
  render(<App />);
  send(supply({ output_on: true }, { warnings: ["15 V is above the limit"] }));
  screen.getByText("15 V is above the limit");
});

test("a value that is not a number does not break the panel", () => {
  render(<App />);
  send(supply({ volt: null, watt: null, set_volt: null }));
  expect(screen.getByTestId("volt").textContent).toBe("–––");
  expect(field("Voltage in V").value).toBe("");
  expect(field("Voltage in V").placeholder).toBe("–");
  expect(button("Off").disabled).toBe(false);
});

/** @relation(INS-012, scope=function) */
test("locked controls are shown and released", async () => {
  render(<App />);
  send(supply());
  expect(screen.queryByRole("button", { name: "Release" })).toBeNull();
  send(supply({ controls_locked: true }));
  await click("Release");
  expect(requests).toEqual([["POST /api/v1/instruments/supply/release", null]]);
});

test("a lost instrument shows no old values but can be switched off", () => {
  render(<App />);
  send(supply({ output_on: true, volt: 5 }));
  send(supply(null, { connection: "lost", error: "the cable is gone" }));
  expect(screen.getByTestId("volt").textContent).toBe("–––");
  screen.getByText("Connection lost");
  screen.getByText("the cable is gone. The output may still be on.");
  expect(button("On").disabled).toBe(true);
  expect(button("Off").disabled).toBe(false);
});

test("without messages the values disappear until the service is back", () => {
  vi.useFakeTimers();
  render(<App />);
  send(supply({ output_on: true }));
  act(() => vi.advanceTimersByTime(STALE_AFTER + 1));
  expect(screen.queryByRole("region")).toBeNull();
  expect(screen.getByRole("alert").textContent).toMatch(/No connection/);
  expect(button("All Outputs Off").disabled).toBe(false);
  act(() => vi.advanceTimersByTime(1000));
  expect(FakeSocket.all).toHaveLength(2);
  send(supply());
  screen.getByRole("region");
});

/** @relation(SAF-004, SAF-006, scope=function) */
test("all outputs off reports what may still be on", async () => {
  render(<App />);
  send(supply());
  screen.getByText(/No emergency stop/);
  answer = () =>
    Response.json({
      outputs: [
        { name: "supply", off: true, detail: "driver" },
        { name: "second", off: false, detail: "no answer" },
      ],
      not_switchable: [], not_disconnected: [],
    });
  await click("All Outputs Off");
  expect(requests).toEqual([["POST /api/v1/all-off", null]]);
  const status = screen.getByRole("status");
  expect(status.textContent).toBe("second may still be on: no answer");
  answer = () => Promise.reject(new TypeError());
  await click("All Outputs Off");
  expect(status.textContent).toBe(
    "Outputs may still be on. The service does not answer.",
  );

  vi.useFakeTimers();
  answer = () => Response.json({ outputs: [{ name: "supply", off: true }], not_switchable: [], not_disconnected: [] });
  await click("All Outputs Off");
  expect(status.textContent).toBe("All outputs are off.");
  // It is wrong as soon as someone switches an output on.
  send(supply({ output_on: true }));
  expect(status.textContent).toBe("");
  await click("All Outputs Off");
  // The live values may arrive later than the answer.
  send(supply({ output_on: false }));
  expect(status.textContent).toBe("All outputs are off.");
  act(() => vi.advanceTimersByTime(5000));
  expect(status.textContent).toBe("");
});

/** What React Flow needs and jsdom does not have. */
function withLayout() {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
}

/** @relation(MOD-010, scope=function) */
test("the test bench shows and operates the setup", async () => {
  withLayout();
  setup = {
    ...parts,
    dut: { name: "Board" },
    connections: { vin: ["supply.+", "dut.VIN"], gnd: ["supply.-", "dut.GND"] },
  };
  render(<App />);
  send(supply());
  const dut = await screen.findByRole("article", { name: "Device under test" });
  within(dut).getByText("Board");
  within(dut).getByText("VIN");
  within(dut).getByText("GND");
  within(dut).getByText("Outputs off");

  await click("On");
  expect(requests.at(-1)![0]).toBe("POST /api/v1/instruments/supply/on");
  send(supply({ output_on: true, volt: 5, ampere: 0.5, regulation: "CV" }));
  within(dut).getByText("Output on");
  within(dut).getByText("supply: 5.00 V, 0.500 A");
  expect(button("On").getAttribute("aria-pressed")).toBe("true");
  // Once more would be a second command for an output that is on.
  const count = requests.length;
  await click("On");
  expect(requests).toHaveLength(count);
  await click("Off");
  expect(requests.at(-1)![0]).toBe("POST /api/v1/instruments/supply/off");

  send(supply(null, { connection: "lost", error: "no answer" }));
  within(dut).getByText("supply: unknown");
  within(dut).getByText("Unknown");
  expect(button("Off").disabled).toBe(false);

  await click("Panels");
  screen.getByRole("region", { name: "supply" });
});

/** @relation(SAF-015, scope=function) */
test("a device on the bench shows that its output stays on", async () => {
  withLayout();
  setup = { ...parts, dut: { name: "" }, connections: { a: ["supply.+", "dut.A"] } };
  render(<App />);
  const notes = ["The output stays on if the connection is lost."];
  // Also next to another message.
  send(supply({}, { notes, warnings: ["15 V is above the limit"] }));
  await screen.findByText("The output stays on if the connection is lost.");
  screen.getByText("15 V is above the limit");
});

test("a double click opens all settings of a device", async () => {
  withLayout();
  HTMLDialogElement.prototype.show ??= function (this: HTMLDialogElement) {
    this.open = true;
  };
  setup = { ...parts, dut: { name: "" }, connections: { a: ["supply.+", "dut.A"] } };
  render(<App />);
  send(supply());
  const device = await screen.findByRole("article", { name: "supply" });
  fireEvent.doubleClick(within(device).getByRole("textbox", { name: /Volt/ }));
  expect(screen.queryByRole("dialog")).toBeNull();
  fireEvent.doubleClick(device);
  const dialog = screen.getByRole("dialog");
  within(dialog).getByText("Limits: 12 V, 1 A");
  fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("all views share what is entered", async () => {
  withLayout();
  setup = { ...parts, dut: { name: "" }, connections: { a: ["supply.+", "dut.A"] } };
  render(<App />);
  send(supply(), supply({}, { name: "second" }));
  await screen.findByRole("article", { name: "supply" });
  fireEvent.change(screen.getAllByRole("textbox", { name: "Voltage in V" })[0]!, {
    target: { value: "9" },
  });
  await click("Panels");
  const panel = (name: string) => within(screen.getByRole("region", { name }));
  const volt = (name: string) =>
    panel(name).getByRole<HTMLInputElement>("textbox", { name: "Voltage in V" });
  const on = (name: string) =>
    panel(name).getByRole<HTMLButtonElement>("button", { name: "On" });
  expect(volt("supply").value).toBe("9");
  expect(on("supply").disabled).toBe(true);
  expect(volt("second").value).toBe("5");
  expect(on("second").disabled).toBe(false);
});

/** @relation(MOD-003, MOD-010, scope=function) */
test("the test bench shows station and test adapter", async () => {
  withLayout();
  setup = {
    station: { name: "Bench 2" },
    adapter: { name: "Needle bed" },
    dut: { name: "Board" },
    connections: { vin: ["supply.+", "adapter.X1", "adapter.P7", "dut.VIN"] },
  };
  render(<App />);
  send(supply({ output_on: true, volt: 5, ampere: 0.5 }));
  const adapter = await screen.findByRole("article", { name: "Test adapter" });
  within(adapter).getByText("Needle bed");
  within(adapter).getByText("X1 – P7");
  screen.getByText("Bench 2");
  // The adapter does not hide which outputs reach the device under test.
  const dut = screen.getByRole("article", { name: "Device under test" });
  within(dut).getByText("supply: 5.00 V, 0.500 A");
});

test("without the connections the panels stay and tell why", async () => {
  setup = { error: { message: "broken" } };
  render(<App />);
  send(supply());
  await screen.findByText("The test bench is not available: broken");
  expect(button("Test bench").disabled).toBe(true);
  screen.getByRole("region", { name: "supply" });
});

/** @relation(OPS-006, scope=function) */
test("a recording is started, shown and ended", async () => {
  render(<App />);
  send(supply());
  await click("Record");
  expect(requests).toEqual([["POST /api/v1/recordings/start", null]]);
  recording = {
    id: "20261227-000000",
    started: new Date(Date.now() - 62_000).toISOString(),
    error: null,
  };
  send(supply());
  screen.getByText(/^Stop 1:0[2-3]$/);
  answer = () =>
    Response.json({ error: { message: "it is not complete" } }, { status: 502 });
  await click("Stop recording");
  expect(requests[1]).toEqual(["POST /api/v1/recordings/stop", null]);
  expect(screen.getByRole("alert").textContent).toBe("it is not complete");
  recording = { ...recording, error: "disk full" };
  send(supply());
  screen.getByText(/Nothing is recorded any more: disk full/);
});

/** @relation(OPS-006, scope=function) */
test("recordings can be downloaded", async () => {
  recordings = {
    running: { id: "3" },
    recordings: ["3", "2", "1"].map((id) => ({
      id,
      started: "2026-12-27T00:00:00.000Z",
      stopped: id === "1" ? "2026-12-27T01:02:03.000Z" : null,
      size: 1500,
    })),
  };
  render(<App />);
  send(supply());
  await click("Recordings");
  const cells = screen
    .getAllByRole("row")
    .slice(1)
    .map((row) => within(row).getAllByRole("cell")[1]!.textContent);
  expect(cells).toEqual(["running", "interrupted", "1:02:03"]);
  const link = screen.getByRole("link", { name: "Download 1 as CSV" });
  expect(link.getAttribute("href")).toBe("api/v1/recordings/1/csv");
});

/** @relation(TST-008, TST-014, TST-015, scope=function) */
test("a running test can be stopped and its result is shown", async () => {
  render(<App />);
  const run = {
    id: 1,
    name: "Board",
    progress: "running",
    step: 1,
    steps: 2,
    step_name: "Rises",
    variant: null as string | null,
    delay: 0,
    error: null as string | null,
    outputs_off: null as boolean | null,
    verdict: "not_evaluated",
    waiting: null as string | null,
    checks: [] as object[],
    waits: [] as object[],
    variants: [] as object[],
  };
  const live = (change: Partial<typeof run>) =>
    act(() =>
      FakeSocket.all.at(-1)!.onmessage!({
        data: JSON.stringify({
          instruments: [supply()],
          recording: null,
          test: { ...run, ...change },
        }),
      }),
    );
  live({});
  const result = () => screen.getByRole("region", { name: "Test result" });
  expect(result().textContent).toContain("Test is running Board, step 1 of 2: Rises");
  await click("Stop test");
  expect(requests).toEqual([["POST /api/v1/test/stop?id=1", null]]);

  live({ progress: "aborted", error: "the test was stopped", outputs_off: false });
  expect(result().textContent).toContain("Aborted Board");
  within(result()).getByText("the test was stopped");
  within(result()).getByText(/Outputs may still be on/);

  const check = {
    step: 1, mode: "simulation", signal: "vin", instrument: "supply", quantity: "voltage",
    from: 1, to: 2, min: 4.9, max: null, lowest: 4.5, highest: 5, measurements: 9,
    verdict: "failed",
  };
  live({ id: 2, progress: "completed", outputs_off: true, verdict: "failed", checks: [check] });
  const links = within(result()).getAllByRole("link").map((link) => link.getAttribute("href"));
  expect(links).toEqual(["api/v1/test/2/html", "api/v1/test/2/junit"]);
  const cells = within(result()).getAllByRole("cell").map((cell) => cell.textContent);
  expect(cells).toEqual([
    "1", "vin, voltage", "1 s to 2 s", "at least 4.9 V", "4.5 V to 5 V", "Failed", "Simulation",
  ]);
  // @relation(TST-039, scope=line)
  live({ id: 2, waiting: "voltage of vin at least 4.9 V" });
  expect(result().textContent).toContain("Rises, waiting for voltage of vin at least 4.9 V");
  const wait = {
    step: 1, mode: "simulation", signal: "vin", quantity: "voltage", min: 4.9, max: null,
    at: 1, hold: 0.2, timeout: 10, waited: 10, last: 3, verdict: "failed",
  };
  live({ id: 2, progress: "aborted", verdict: "failed", waits: [wait] });
  expect(within(result()).getByRole("listitem").textContent).toBe(
    "Step 1, waiting at 1 s for voltage of vin at least 4.9 V for 0.2 s: " +
      "Failed, not met within 10.0 s, last measured 3 V",
  );
  // @relation(TST-013, scope=line)
  live({ id: 2, variant: "open" });
  expect(result().textContent).toContain("step 1 of 2: Rises, model open");
  live({
    id: 2, progress: "completed", outputs_off: true, verdict: "failed",
    variants: [
      { step: 1, name: "open", must: "fail", verdict: "passed", checks: [check], waits: [wait] },
      { step: 1, name: "short", must: "fail", verdict: "failed", checks: [check], waits: [] },
      { step: 2, name: "open", must: "fail", verdict: "failed", checks: [{ ...check, highest: null, measurements: 0 }], waits: [] },
    ],
  });
  const items = within(result()).getAllByRole("listitem").map((item) => item.textContent);
  expect(items).toEqual([
    "Step 1 with the model open: Passed, it fails, as it must" +
      ". Waiting at 1 s: not met within 10.0 s, last measured 3 V",
    "Step 1 with the model short: Failed, it passes, but it must fail",
    "Step 2 with the model open: Failed, a measurement is missing",
  ]);
  await click("Close result");
  expect(screen.queryByRole("region", { name: "Test result" })).toBe(null);
  live({ id: 3 });
  result();
});

/** @relation(SAF-018, scope=function) */
test("an output that cannot be switched is never shown as off", async () => {
  const ratings = {
    min_volt: 12,
    max_volt: 12,
    max_ampere: 1,
    max_watt: null,
    max_ampere_in: null,
    max_watt_in: null,
    limits_power: false,
    volts: [12],
    fixed_volt: true,
    fixed_ampere: true,
    unswitchable: true,
    switched_with: [],
    signals: null,
    when_off: "disconnected" as const,
    no_external_voltage: false,
    unmeasured_volt: false,
    unmeasured_when_off: false,
  };
  render(<App />);
  send(supply({ output_on: true }, { ratings }));
  screen.getByText("may be on, DenLab cannot switch it");
  expect(screen.queryByRole("button", { name: "On" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Off" })).toBeNull();
  answer = () => Response.json({ outputs: [], not_switchable: ["supply"], not_disconnected: [] });
  await click("All Outputs Off");
  screen.getByText(/All other outputs are off.*cannot switch supply/s);
  // That is wrong as soon as another one is switched on.
  send(supply({ output_on: true }, { ratings }), supply({ output_on: true }, { name: "b" }));
  expect(screen.getByRole("status").textContent).toBe("");
});

/** @relation(SAF-017, scope=function) */
test("shows which outputs switch together", async () => {
  withLayout();
  setup = { ...parts, dut: { name: "" }, connections: { out: ["supply.+", "dut.OUT"] } };
  window.innerWidth = 1200;
  const ratings = {
    min_volt: null,
    max_volt: null,
    max_ampere: null,
    max_watt: null,
    max_ampere_in: null,
    max_watt_in: null,
    limits_power: false,
    volts: [],
    fixed_volt: false,
    fixed_ampere: false,
    unswitchable: false,
    switched_with: ["ch2", "ch3"],
    signals: null,
    when_off: "disconnected" as const,
    no_external_voltage: false,
    unmeasured_volt: false,
    unmeasured_when_off: false,
  };
  render(<App />);
  send(supply({}, { ratings }));
  screen.getByText("Only switches together with ch2, ch3");
  await click("Test bench");
  await screen.findByText("Together with ch2, ch3");
});

// @relation(INS-025, scope=line)
test("an oscilloscope has no controls of a power supply", async () => {
  withLayout();
  const scope = supply(null, { name: "scope", class: "Oscilloscope" });
  setup = {
    ...parts,
    dut: { name: "" },
    connections: { out: ["supply.+", "scope.CH1", "dut.OUT"] },
  };
  window.innerWidth = 1200;
  render(<App />);
  send(scope, supply());
  await click("Panels");
  const panel = screen.getByRole("region", { name: "scope" });
  expect(panel.textContent).toContain("denlab capture scope");
  expect(panel.textContent).not.toContain("still be on");
  expect(within(panel).queryAllByRole("button")).toEqual([]);
  await click("Test bench");
  screen.getByRole("article", { name: "supply" });
  const device = within(screen.getByRole("article", { name: "scope" }));
  expect(device.queryByRole("button", { name: "On" })).toBeNull();
  // Only what feeds the device under test is listed there.
  const dut = screen.getByRole("article", { name: "Device under test" });
  expect(within(dut).queryByText(/^scope/)).toBeNull();
  // Also without any power supply.
  send(scope);
  screen.getByRole("article", { name: "Device under test" });
});

const SIGNAL: Signal = {
  shape: "sine",
  hertz: 1000,
  peak_volt: 2,
  offset_volt: 0.5,
  periods: null,
  sample_count: 0,
};
const generator = (signal: Signal | null = SIGNAL, state: Partial<SupplyState> = {}) => {
  const nothing = { set_volt: null, set_ampere: null, volt: null, ampere: null, watt: null };
  return supply(
    { ...nothing, ...state, signal },
    {
      name: "gen",
      class: "FunctionGenerator",
      limits: { volt: 5, negative_volt: null, ampere: null, ampere_in: null, lowest_volt: null, watt: null, load_ohm: 50 },
    },
  );
};
const GENERATE = "POST /api/v1/instruments/gen/generate";

/** @relation(INS-031, scope=function) */
test("the signal of a function generator is set as a whole", async () => {
  render(<App />);
  send(generator());
  const panel = screen.getByRole("region", { name: "gen" });
  expect(panel.textContent).toContain("-1.5 V to 2.5 V with a load of 50 Ohm");
  enter("Frequency in Hz", "2,5 MHz");
  enter("Offset in V", "-500 mV");
  enter("Periods", "3");
  // Otherwise, the old signal would come on.
  expect(button("On").disabled).toBe(true);
  await click("Set");
  const set = { shape: "sine", hertz: 2.5e6, peak_volt: 2, offset_volt: -0.5, periods: 3 };
  // The service sets nothing if somebody else has changed the signal meanwhile.
  expect(requests).toEqual([[GENERATE, { ...set, based_on: SIGNAL }]]);
  const now = { ...SIGNAL, ...set, shape: "sine" } as const;
  send(generator(now));
  expect(field("Periods").value).toBe("3");
  send(generator({ ...now, hertz: 13560125 }));
  expect(field("Frequency in Hz").value).toBe("13560125");
  expect(panel.textContent).toContain("13.560125 MHz");
  send(generator(now));
  enter("Periods", "");
  await click("Set");
  expect(requests[1]![1]).toEqual({ ...set, periods: null, based_on: now });
  await click("On");
  expect(requests[2]![0]).toBe("POST /api/v1/instruments/gen/on");
  for (const [name, value] of [
    ["Amplitude in V", "-1"],
    ["Frequency in Hz", "0"],
    ["Periods", "1.5"],
  ]) {
    enter(name!, value!);
    expect(field(name!).getAttribute("aria-invalid")).toBe("true");
    expect(button("Set").disabled).toBe(true);
    await click("Discard");
  }
});

/** @relation(INS-031, scope=function) */
test("an own waveform comes from a file and is sent again with every change", async () => {
  render(<App />);
  send(generator());
  const choose = async (text: string) => {
    const input = screen.getByLabelText(/One period of the waveform/);
    const file = new File([text], "own.csv");
    await act(async () => void fireEvent.change(input, { target: { files: [file] } }));
  };
  fireEvent.change(screen.getByRole("combobox"), { target: { value: "samples" } });
  expect(button("Set").disabled).toBe(true);
  await choose("0\n2\n");
  expect(screen.getByRole("alert").textContent).toContain('"2"');
  await choose("0\n1\n-1\n");
  expect(screen.queryByRole("alert")).toBeNull();
  const own: Signal = { ...SIGNAL, shape: "samples", sample_count: 3 };
  answer = () => Response.json(generator(own));
  await click("Set");
  expect(requests[0]![1]).toMatchObject({ shape: "samples", samples: [0, 1, -1] });
  send(generator(own));
  expect(document.body.textContent).toContain("own.csv, 3 samples, set");
  expect(button("On").disabled).toBe(false);
  enter("Amplitude in V", "1");
  await click("Set");
  expect(requests[1]![1]).toMatchObject({ peak_volt: 1, samples: [0, 1, -1] });
  // Somebody else has set another own waveform, which must not be replaced.
  send(generator({ ...own, sample_count: 5 }));
  expect(document.body.textContent).not.toContain("own.csv");
  enter("Amplitude in V", "2.5");
  expect(button("Set").disabled).toBe(true);
});

/** @relation(INS-031, TST-038, scope=function) */
test("a function generator is on the left and shows its signal", async () => {
  withLayout();
  setup = {
    ...parts,
    dut: { name: "" },
    connections: { input: ["gen.OUT", "dut.IN"], ground: ["gen.GND", "dut.GND"] },
  };
  window.innerWidth = 1200;
  render(<App />);
  send(generator(SIGNAL, { output_on: true }));
  await click("Test bench");
  const device = within(await screen.findByRole("article", { name: "gen" }));
  device.getByText("Sine, 1 kHz, amplitude 2 V, offset 0.5 V");
  const dut = screen.getByRole("article", { name: "Device under test" });
  expect(dut.textContent).toContain("gen: sine 1 kHz, 2 V peak");
  expect(dut.textContent).toContain("Output on");
  send(generator({ ...SIGNAL, shape: "samples", sample_count: 5 }));
  fireEvent.change(device.getByLabelText("Amplitude in V"), { target: { value: "1" } });
  expect(device.getByRole("alert").textContent).toContain("needs the file");
  // Unknown, for example noise that was selected on the instrument.
  send(generator(null));
  device.getByText("Unknown signal");
  expect(device.getByRole<HTMLButtonElement>("button", { name: "Off" }).disabled).toBe(false);
});

// @relation(TST-038, scope=line)
test("devices of one instrument are recognisable and share its connection", async () => {
  withLayout();
  setup = {
    ...parts,
    dut: { name: "" },
    connections: { out: ["combo.supply.+", "combo.scope.CH1", "dut.OUT"] },
  };
  window.innerWidth = 1200;
  const instrument = "combo";
  const both = (rest: Partial<Instrument>) => [
    supply(null, { ...rest, name: "combo.scope", instrument, class: "Oscilloscope" }),
    supply({}, { ...rest, name: "combo.supply", instrument }),
    supply({}, { name: "other" }),
  ];
  render(<App />);
  send(...both({}));
  const device = async (name: string) =>
    within(await screen.findByRole("article", { name }));
  for (const name of ["combo.scope", "combo.supply"]) {
    (await device(name)).getByText("Part of combo");
  }
  expect((await device("other")).queryByText(/Part of/)).toBeNull();
  send(...both({ connection: "lost", error: "no answer" }));
  for (const name of ["combo.scope", "combo.supply"]) {
    const group = (await device(name)).getByText("Part of combo");
    within(group).getByText("Connection lost");
  }
  fireEvent.click((await device("combo.scope")).getByRole("button", { name: "Details" }));
  within(screen.getByRole("dialog")).getByText(/denlab capture combo.scope/);
});
