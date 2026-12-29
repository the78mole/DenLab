import {
  createContext,
  useContext,
  useState,
  type Dispatch,
  type FormEvent,
  type SetStateAction,
} from "react";

import { brief, parse } from "./quantity";
import { command as toService, type Instrument } from "./service";

export const limitsText = ({ volt, ampere, watt }: Instrument["limits"]) =>
  [
    `${brief(volt)} V`,
    ampere !== null && `${brief(ampere)} A`,
    watt !== null && `${brief(watt)} W`,
  ]
    .filter(Boolean)
    .join(", ");

/** What the user has entered but not set yet. `null`: nothing. */
interface Draft {
  volt: string | null;
  ampere: string | null;
}
export type Drafts = Record<string, Draft>;
const NOTHING: Draft = { volt: null, ampere: null };

/** By instrument, so that all views show and check the same entries. */
export const DraftsContext = createContext<
  [Drafts, Dispatch<SetStateAction<Drafts>>]
>([{}, () => {}]);

/**
 * What carries out the commands. The editor for tests puts its own in, so that
 * nothing in it reaches an instrument.
 *
 * @relation(TST-034, scope=function)
 */
export const CommandContext =
  createContext<(...args: Parameters<typeof toService>) => Promise<unknown>>(
    toService,
  );

/** Entries and commands for one power supply, the same in every view. */
export function useSupply({ name, state, ratings }: Instrument) {
  const [drafts, setDrafts] = useContext(DraftsContext);
  const command = useContext(CommandContext);
  const { volt, ampere } = drafts[name] ?? NOTHING;
  const change = (update: (now: Draft) => Partial<Draft>) =>
    setDrafts((all) => {
      const now = all[name] ?? NOTHING;
      return { ...all, [name]: { ...now, ...update(now) } };
    });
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
  async function runAlone(action: () => Promise<unknown>) {
    setBusy(true);
    await run(action);
    setBusy(false);
  }
  function discard() {
    change(() => NOTHING);
    setError(null);
  }
  function set(event: FormEvent) {
    event.preventDefault();
    if (busy || !entered || !state || !valid) return;
    void runAlone(async () => {
      await command(name, "set", { volt: voltValue, ampere: ampereValue });
      // Keeps what was entered in the meantime.
      change((now) => ({
        volt: now.volt === volt ? null : now.volt,
        ampere: now.ampere === ampere ? null : now.ampere,
      }));
    });
  }

  // In the editor, the value must be stated, although it cannot be another one.
  const live = command === toService;
  const volts = ratings?.volts ?? [];

  return {
    volt,
    ampere,
    switchable: !ratings?.unswitchable,
    /** Names of the outputs that switch with this one, such as "ch2, ch3". */
    together: ratings?.switched_with.join(", ") ?? "",
    voltFixed: live && !!ratings?.fixed_volt,
    ampereFixed: live && !!ratings?.fixed_ampere,
    /** What can be entered, if not every value is possible. */
    voltHint: ratings?.fixed_volt
      ? volts.length === 1
        ? "Fixed"
        : "Fixed or selected on the instrument"
      : volts.length > 0
        ? `Only ${volts.map(brief).join(" or ")} V`
        : "",
    ampereHint: ratings?.fixed_ampere ? "Fixed" : "",    enterVolt: (volt: string | null) => change(() => ({ volt })),
    enterAmpere: (ampere: string | null) => change(() => ({ ampere })),
    voltInvalid: voltValue === null,
    ampereInvalid: ampereValue === null,
    entered,
    valid,
    busy,
    error,
    // Otherwise the output would come on with the old set values.
    canSwitchOn: !ratings?.unswitchable && !busy && !!state && !state.output_on && !entered,
    set,
    discard,
    on: () => runAlone(() => command(name, "on")),
    // Always possible, also while another command is still running.
    off: () => run(() => command(name, "off")),
    release: () => runAlone(() => command(name, "release")),
  };
}
