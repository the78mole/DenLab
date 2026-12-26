/**
 * Connection to the service: live values over WebSocket, commands over REST.
 *
 * @relation(ARCH-010, scope=file)
 */
import { useEffect, useState } from "react";

/** State of a power supply, `State` in `core/src/service.rs`. */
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
}

/** What the service knows about an instrument, `InstrumentView`. */
export interface Instrument {
  name: string;
  class: string;
  connection: "connecting" | "connected" | "lost" | "rejected";
  error: string | null;
  info: {
    manufacturer: string;
    model: string;
    serial_number: string;
    output_stays_on: boolean;
  } | null;
  limits: { volt: number; ampere: number | null; watt: number | null };
  state: SupplyState | null;
  warnings: string[];
}

export interface ServiceInfo {
  version: string;
  setup: string;
  setup_changed: boolean;
}

/** Terminals are written as `supply.+` or `dut.VIN`. */
export interface Setup {
  dut: { name: string };
  connections: Record<string, string[]>;
}

export interface OffResult {
  name: string;
  off: boolean;
  detail: string;
}

/** The service repeats its message at least every 0.5 s. */
export const STALE_AFTER = 2000;
const RECONNECT_AFTER = 1000;
const INFO_INTERVAL = 5000;
/** Longer than the service takes to switch off with a hanging driver. */
const ANSWER_TIMEOUT = 15000;

/**
 * All instruments, or `null` if the values are not up to date because the
 * service does not send any.
 *
 * @relation(OPS-005, scope=function)
 */
export function useInstruments(): Instrument[] | null {
  const [instruments, setInstruments] = useState<Instrument[] | null>(null);
  useEffect(() => {
    let socket: WebSocket;
    let stale: ReturnType<typeof setTimeout>;
    let reconnect: ReturnType<typeof setTimeout>;
    let ended = false;

    const lost = () => {
      clearTimeout(stale);
      clearTimeout(reconnect);
      if (ended) return;
      setInstruments(null);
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
        setInstruments(JSON.parse(String(message.data)).instruments);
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
  return instruments;
}

/** Version and setup of the service, or `null` as long as it is unknown. */
export const useServiceInfo = (connected: boolean) =>
  useAnswer<ServiceInfo>("service", connected);

/** What is connected to what, or `null` as long as it is unknown. */
export const useSetup = (connected: boolean) =>
  useAnswer<Setup>("setup", connected);

function useAnswer<T>(path: string, connected: boolean): T | null {
  const [answer, setAnswer] = useState<T | null>(null);
  useEffect(() => {
    if (!connected) return;
    let ended = false;
    const read = () =>
      request<T>(path).then(
        // The same object as long as nothing changes, so that nothing is
        // drawn again.
        (now) =>
          ended ||
          setAnswer((old) =>
            JSON.stringify(old) === JSON.stringify(now) ? old : now,
          ),
        () => {}, // The live values show that the service is gone.
      );
    void read();
    const interval = setInterval(read, INFO_INTERVAL);
    return () => {
      ended = true;
      clearInterval(interval);
    };
  }, [path, connected]);
  return answer;
}

/** Sends a command. Fails with the reason in words. */
export function post<T>(path: string, body?: object): Promise<T> {
  return request<T>(path, {
    method: "POST",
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
