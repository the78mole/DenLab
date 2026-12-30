/**
 * Connection to the service: live values over WebSocket, commands over REST.
 *
 * @relation(ARCH-010, scope=file)
 */
import { useEffect, useState } from "react";

import type { TestRun } from "./run";

/** State of a power supply or a function generator, `State` in `core/src/service.rs`. */
export interface SupplyState {
  time: string;
  output_on: boolean;
  /** Values are `null` if the driver has not sent a number. */
  set_volt: number | null;
  set_ampere: number | null;
  volt: number | null;
  ampere: number | null;
  watt: number | null;
  regulation: string | null;
  tripped: string | null;
  controls_locked: boolean;
  /** Only of a function generator, which has no other values. `null` if the
   * instrument does not state it. */
  signal: Signal | null;
  /** The current that a source measure unit is set to hold, instead of a voltage. Not
   * stated by an older service. */
  held?: Held | null;
  /** The value that the output does not hold has reached its limit. */
  at_limit?: boolean | null;
}

/** A set current with the voltages that the output does not leave for it, `Held` in
 * `core/src/held.rs`. */
export interface Held {
  /** Positive if it flows out of `+`. */
  ampere: number;
  highest_volt: number;
  lowest_volt: number;
}

export type Shape = "sine" | "square" | "triangle" | "ramp" | "samples" | "other";

/** A signal, `Signal` in `core/src/signal.rs`. */
export interface Signal {
  shape: Shape;
  hertz: number;
  /** Peak value. */
  peak_volt: number;
  offset_volt: number;
  /** `null`: continuous. */
  periods: number | null;
  sample_count: number;
}

/** The signal that the user wants, `Generate` in `core/src/signal.rs`. */
export interface Generate extends Omit<Signal, "sample_count"> {
  /** One period between -1 and 1, only with the shape "samples". */
  samples?: number[];
  /** If the instrument has another signal by now, nothing is set. */
  based_on?: Signal;
}

/** What the service knows about an instrument, `InstrumentView`. */
export interface Instrument {
  /** Address of the output or the function, such as `supply`, `supply.ch1` or
   * `combo.scope`. */
  name: string;
  /** The instrument that it belongs to. */
  instrument: string;
  class: "PowerSupply" | "SourceMeasureUnit" | "Oscilloscope" | "FunctionGenerator";
  /** Tests need a consent for all others. */
  simulated: boolean;
  connection: "connecting" | "connected" | "lost" | "rejected";
  error: string | null;
  info: {
    manufacturer: string;
    model: string;
    serial_number: string;
    output_stays_on: boolean;
  } | null;
  limits: {
    volt: number;
    /** For negative voltages, without the sign. `null`: none is allowed. */
    negative_volt: number | null;
    ampere: number | null;
    /** For the current into `+`, only of a source measure unit. */
    ampere_in: number | null;
    /** Lowest voltage of a source while the output absorbs power, without the sign. */
    lowest_volt: number | null;
    watt: number | null;
    /** Load of a function generator that its voltages apply to. */
    load_ohm: number | null;
  };
  /** What it can do, `Ratings` in `core/src/ratings.rs`. `null`: unknown. */
  ratings: {
    min_volt: number | null;
    max_volt: number | null;
    max_ampere: number | null;
    max_watt: number | null;
    /** For the current into `+` and for absorbing. */
    max_ampere_in: number | null;
    max_watt_in: number | null;
    limits_power: boolean;
    /** The only possible voltages. Empty: every one between min and max. */
    volts: number[];
    /** DenLab cannot set them. */
    fixed_volt: boolean;
    fixed_ampere: boolean;
    /** DenLab cannot switch the output, so it may always be on. */
    unswitchable: boolean;
    /** Names of the other outputs that only switch together with this one. */
    switched_with: string[];
    /** Of a function generator. Its other values are not used. */
    signals: { shapes: Shape[] } | null;
    /** What the output does while it is switched off. */
    when_off: "unknown" | "disconnected" | "zero_volt" | "other";
    /** It must not be switched on while a voltage from outside is applied to it. */
    no_external_voltage: boolean;
    unmeasured_volt: boolean;
    unmeasured_when_off: boolean;
    /** The output can hold a set current. Not stated by an older service. */
    holds_current?: boolean;
  } | null;
  /** `null` if it is unknown, and for an oscilloscope. */
  state: SupplyState | null;
  warnings: string[];
  /** What the user must know, but which is always so. */
  notes: string[];
}

/** A power supply that can also have a negative voltage or absorb power. */
export const isUnit = (instrument: Instrument) =>
  instrument.class === "SourceMeasureUnit";

/** Whether it has an output. An oscilloscope only measures. */
export const hasOutput = (instrument: Instrument) =>
  instrument.class !== "Oscilloscope";

export interface ServiceInfo {
  version: string;
  setup: string;
  setup_changed: boolean;
}

/** The recording that is running, `Running` in `core/src/recording.rs`. */
export interface Recording {
  id: string;
  started: string;
  /** Why nothing is recorded any more. */
  error: string | null;
}

/** Message on `/api/v1/live`. */
export interface Live {
  instruments: Instrument[];
  recording: Recording | null;
  /** The test that is running, or the last one. */
  test: TestRun | null;
}

/** Terminals are written as `supply.+`, `adapter.X1` or `dut.VIN`. */
export interface Setup {
  station: { name: string };
  adapter: { name: string };
  dut: { name: string };
  connections: Record<string, string[]>;
}

export interface OffResult {
  name: string;
  off: boolean;
  detail: string;
}
export interface OffResults {
  outputs: OffResult[];
  /** Outputs that DenLab cannot switch. They may still be on. */
  not_switchable: string[];
  /** Outputs that are perhaps not disconnected although they are off. */
  not_disconnected: { name: string; detail: string }[];
}

/** The service repeats its message at least every 0.5 s. */
export const STALE_AFTER = 2000;
const RECONNECT_AFTER = 1000;
const INFO_INTERVAL = 5000;
/** Longer than the service takes to switch off with a hanging driver. */
const ANSWER_TIMEOUT = 15000;

/**
 * All instruments and the recording, or `null` if they are not up to date because the
 * service does not send any.
 *
 * @relation(OPS-005, scope=function)
 */
export function useLive(): Live | null {
  const [live, setLive] = useState<Live | null>(null);
  useEffect(() => {
    let socket: WebSocket;
    let stale: ReturnType<typeof setTimeout>;
    let reconnect: ReturnType<typeof setTimeout>;
    let ended = false;

    const lost = () => {
      clearTimeout(stale);
      clearTimeout(reconnect);
      if (ended) return;
      setLive(null);
      const old = socket;
      reconnect = setTimeout(connect, RECONNECT_AFTER);
      old.onclose = null;
      old.onmessage = null;
      old.close();
    };
    const wait = () => {
      clearTimeout(stale);
      stale = setTimeout(lost, STALE_AFTER);
    };
    const connect = () => {
      const address = new URL("api/v1/live", document.baseURI);
      address.protocol = address.protocol.replace("http", "ws");
      socket = new WebSocket(address);
      socket.onclose = lost;
      socket.onmessage = (message) => {
        wait();
        setLive(JSON.parse(String(message.data)));
      };
      wait();
    };

    connect();
    return () => {
      ended = true;
      clearTimeout(stale);
      clearTimeout(reconnect);
      socket.onclose = null;
      socket.onmessage = null;
      socket.close();
    };
  }, []);
  return live;
}

/** Version and setup of the service, or `null` as long as it is unknown. */
export const useServiceInfo = (connected: boolean) =>
  useAnswer<ServiceInfo>("service", connected).answer;

/** What is connected to what, or why it is unknown. */
export const useSetup = (connected: boolean) =>
  useAnswer<Setup>("setup", connected);

/** Reads an address again and again while there is a connection. */
export function useAnswer<T>(path: string, connected: boolean) {
  const [answer, setAnswer] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (!connected) return;
    let ended = false;
    let timer: ReturnType<typeof setTimeout>;
    const read = async () => {
      try {
        const now = await request<T>(path);
        if (ended) return;
        // The same object as long as nothing changes, so that nothing is
        // drawn again.
        setAnswer((old) =>
          JSON.stringify(old) === JSON.stringify(now) ? old : now,
        );
        setError(null);
      } catch (reason) {
        if (ended) return;
        setError((reason as Error).message);
      }
      // Only now, so that no answer overtakes another one.
      timer = setTimeout(read, INFO_INTERVAL);
    };
    void read();
    return () => {
      ended = true;
      clearTimeout(timer);
      // The next service may run with another setup.
      setAnswer(null);
      setError(null);
    };
  }, [path, connected]);
  return { answer, error };
}

/** Fails with the reason in words, like all requests. */
export const get = <T>(path: string) => request<T>(path);

/** Sends a command. */
export const post = <T>(path: string, body?: object) =>
  send<T>("POST", path, body);

/** Writes a file. */
export const put = <T>(path: string, body: object) =>
  send<T>("PUT", path, body);

function send<T>(method: string, path: string, body?: object): Promise<T> {
  return request<T>(path, {
    method,
    headers: body && { "Content-Type": "application/json" },
    body: body && JSON.stringify(body),
  });
}

export function command(
  name: string,
  action: "set" | "on" | "off" | "release",
  values?: { volt?: number; ampere?: number },
): Promise<Instrument> {
  const path = `instruments/${encodeURIComponent(name)}/${action}`;
  return post<Instrument>(path, values);
}

/** Sets a current that a source measure unit holds. */
export const hold = (name: string, held: Pick<Held, "ampere"> & Partial<Held>) =>
  post<Instrument>(`instruments/${encodeURIComponent(name)}/hold`, held);

/** Sets the signal of a function generator. */
export const generate = (name: string, signal: Generate) =>
  post<Instrument>(`instruments/${encodeURIComponent(name)}/generate`, signal);

async function request<T>(path: string, options?: RequestInit): Promise<T> {
  let response: Response;
  try {
    response = await fetch(new URL(`api/v1/${path}`, document.baseURI), {
      ...options,
      signal: AbortSignal.timeout(ANSWER_TIMEOUT),
    });
  } catch {
    throw new Error("The service does not answer.");
  }
  const text = await response.text();
  if (response.ok) return JSON.parse(text) as T;
  let message = text || `The service answers with ${response.status}.`;
  try {
    message = JSON.parse(text).error.message ?? message;
  } catch {
    // Not an error from DenLab, so the text is all there is.
  }
  throw new Error(message);
}
