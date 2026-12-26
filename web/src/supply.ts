import { useState, type FormEvent } from "react";

import { parse } from "./quantity";
import { command, type Instrument } from "./service";

/** Entries and commands for one power supply, the same in every view. */
export function useSupply({ name, state }: Instrument) {
  // What the user has entered but not set yet.
  const [volt, setVolt] = useState<string | null>(null);
  const [ampere, setAmpere] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const entered = volt !== null || ampere !== null;
  const voltValue = volt === null ? undefined : parse(volt, "V");
  const ampereValue = ampere === null ? undefined : parse(ampere, "A");
  const valid = voltValue !== null && ampereValue !== null;

  async function run(action: () => Promise<unknown>) {
    setError(null);
    try {
      await action();
    } catch (reason) {
      setError((reason as Error).message);
    }
  }
  async function change(action: () => Promise<unknown>) {
    setBusy(true);
    await run(action);
    setBusy(false);
  }
  function discard() {
    setVolt(null);
    setAmpere(null);
    setError(null);
  }
  function set(event: FormEvent) {
    event.preventDefault();
    if (busy || !entered || !state || !valid) return;
    void change(async () => {
      await command(name, "set", { volt: voltValue, ampere: ampereValue });
      // Keeps what was entered in the meantime.
      setVolt((now) => (now === volt ? null : now));
      setAmpere((now) => (now === ampere ? null : now));
    });
  }

  return {
    volt,
    ampere,
    enterVolt: setVolt,
    enterAmpere: setAmpere,
    voltInvalid: voltValue === null,
    ampereInvalid: ampereValue === null,
    entered,
    valid,
    busy,
    error,
    // Otherwise the output would come on with the old set values.
    canSwitchOn: !busy && !!state && !state.output_on && !entered,
    set,
    discard,
    on: () => change(() => command(name, "on")),
    // Always possible, also while another command is still running.
    off: () => run(() => command(name, "off")),
    release: () => change(() => command(name, "release")),
  };
}
