import {
  createContext,
  useContext,
  useState,
  type Dispatch,
  type FormEvent,
  type SetStateAction,
} from "react";

import { brief, parse } from "./quantity";
import { command as toService, isSupply, isUnit, type Instrument } from "./service";

/** @relation(SAF-025, scope=function) */
export const limitsText = (limits: Instrument["limits"]) => {
  const { volt, negative_volt, ampere, ampere_in, watt } = limits;
  return [
    `${negative_volt ? `-${brief(negative_volt)} V to ` : ""}${brief(volt)} V`,
    ampere !== null && `${brief(ampere)} A`,
    ampere_in !== null && ampere_in !== ampere && `${brief(ampere_in)} A into +`,
    watt !== null && `${brief(watt)} W`,
  ]
    .filter(Boolean)
    .join(", ");
};

/**
 * Whether a source measure unit delivers or absorbs power. `null`: neither, or
 * unknown.
 *
 * @relation(INS-022, scope=function)
 */
export const direction = (instrument: Instrument) => {
  const watt = instrument.state?.watt;
  if (!isUnit(instrument) || !watt) return null;
  return watt > 0 ? "Delivers" : "Absorbs";
};

const WHEN_OFF = {
  unknown: "The output may not be disconnected while it is off.",
  zero_volt: "The output holds 0 V while it is off, which short-circuits a connected battery.",
  other: "The output is not disconnected while it is off.",
};

/**
 * What the user must know about the output, besides the warnings.
 *
 * @relation(SAF-015, SAF-026, scope=function)
 */
export function useNotes(instrument: Instrument): string[] {
  // The editor does not operate an instrument.
  if (useContext(CommandContext) !== toService) return [];
  const { info, ratings } = instrument;
  const whenOff = ratings?.when_off ?? "unknown";
  return [
    info?.output_stays_on && "The output stays on if the connection is lost.",
    isSupply(instrument) && !ratings?.unswitchable && whenOff !== "disconnected" && WHEN_OFF[whenOff],
    ratings?.no_external_voltage &&
      `Do not switch on while a voltage from outside is applied.${
        ratings.unmeasured_volt || ratings.unmeasured_when_off ? " The instrument does not measure it." : ""
      }`,
  ].filter((note) => !!note) as string[];
}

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

/** Commands for one output. `entered`: something is entered, but not set yet. */
export function useOutput({ name, state, ratings }: Instrument, entered: boolean) {
  const command = useContext(CommandContext);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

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
  return {
    switchable: !ratings?.unswitchable,
    /** Names of the outputs that switch with this one, such as "ch2, ch3". */
    together: ratings?.switched_with.join(", ") ?? "",
    entered,
    busy,
    error,
    // Otherwise the output would come on with the old set values.
    canSwitchOn: !ratings?.unswitchable && !busy && !!state && !state.output_on && !entered,
    runAlone,
    clearError: () => setError(null),
    on: () => runAlone(() => command(name, "on")),
    // Always possible, also while another command is still running.
    off: () => run(() => command(name, "off")),
    release: () => runAlone(() => command(name, "release")),
  };
}

export type Output = ReturnType<typeof useOutput>;

/** Entries and commands for one power supply, the same in every view. */
export function useSupply(instrument: Instrument) {
  const { name, state, ratings } = instrument;
  const [drafts, setDrafts] = useContext(DraftsContext);
  const command = useContext(CommandContext);
  const { volt, ampere } = drafts[name] ?? NOTHING;
  const change = (update: (now: Draft) => Partial<Draft>) =>
    setDrafts((all) => {
      const now = all[name] ?? NOTHING;
      return { ...all, [name]: { ...now, ...update(now) } };
    });
  const entered = volt !== null || ampere !== null;
  const output = useOutput(instrument, entered);
  // In the editor, the commands do not go to an instrument.
  const live = command === toService;
  // Tests cannot have negative voltages yet.
  const voltValue = volt === null ? undefined : parse(volt, "V", live && isUnit(instrument));
  const ampereValue = ampere === null ? undefined : parse(ampere, "A");
  const valid = voltValue !== null && ampereValue !== null;

  function discard() {
    change(() => NOTHING);
    output.clearError();
  }
  function set(event: FormEvent) {
    event.preventDefault();
    if (output.busy || !entered || !state || !valid) return;
    void output.runAlone(async () => {
      await command(name, "set", { volt: voltValue, ampere: ampereValue });
      // Keeps what was entered in the meantime.
      change((now) => ({
        volt: now.volt === volt ? null : now.volt,
        ampere: now.ampere === ampere ? null : now.ampere,
      }));
    });
  }

  // In the editor, the value must be stated, although it cannot be another one.
  const volts = ratings?.volts ?? [];

  return {
    ...output,
    volt,
    ampere,
    voltFixed: live && !!ratings?.fixed_volt,
    ampereFixed: live && !!ratings?.fixed_ampere,
    /** What can be entered, if not every value is possible. */
    voltHint: ratings?.fixed_volt
      ? volts.length === 1
        ? "Fixed"
        : "Fixed or selected on the instrument"
      : volts.length > 0
        ? `Only ${volts.map((volt) => brief(volt)).join(" or ")} V`
        : "",
    ampereHint: ratings?.fixed_ampere ? "Fixed" : "",
    enterVolt: (volt: string | null) => change(() => ({ volt })),
    enterAmpere: (ampere: string | null) => change(() => ({ ampere })),
    voltInvalid: voltValue === null,
    ampereInvalid: ampereValue === null,
    valid,
    set,
    discard,
  };
}
