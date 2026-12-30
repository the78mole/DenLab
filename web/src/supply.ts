import {
  createContext,
  useContext,
  useState,
  type Dispatch,
  type FormEvent,
  type SetStateAction,
} from "react";

import { brief, parse } from "./quantity";
import { command as toService, hold, isUnit, type Instrument } from "./service";

/** @relation(SAF-025, SAF-028, scope=function) */
export const limitsText = (limits: Instrument["limits"]) => {
  const { volt, negative_volt, ampere, ampere_in, lowest_volt, watt } = limits;
  return [
    `${negative_volt ? `-${brief(negative_volt)} V to ` : ""}${brief(volt)} V`,
    ampere !== null && `${brief(ampere)} A`,
    ampere_in !== null && ampere_in !== ampere && `${brief(ampere_in)} A into +`,
    watt !== null && `${brief(watt)} W`,
    // An older service does not state it.
    typeof lowest_volt === "number" && `at least ${brief(lowest_volt)} V while absorbing power`,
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

/**
 * The set current of an output for which DenLab cannot set one. `null`: there is none.
 *
 * @relation(INS-023, SAF-027, scope=function)
 */
export const heldText = ({ state, ratings }: Instrument) => {
  const held = state?.held;
  if (!held || ratings?.holds_current) return null;
  const { ampere, highest_volt, lowest_volt } = held;
  // Otherwise, -0 would be shown.
  return `Holds ${brief(ampere)} A between ${brief(lowest_volt + 0)} V and ${brief(highest_volt)} V`;
};

/** @relation(INS-023, scope=function) */
export const limitLamp = (instrument: Instrument) =>
  isUnit(instrument) && instrument.state?.at_limit ? "At limit" : null;

/** What the user has entered but not set yet. `null`: nothing. */
interface Draft {
  volt: string | null;
  ampere: string | null;
  highest: string | null;
  lowest: string | null;
  /** Whether the user has chosen that the output is to hold a current. */
  holds: boolean | null;
  /**
   * Whether the output held a current when the values were entered. Another client can
   * change that, and they would then mean something else.
   */
  enteredFor: boolean | null;
}
export type Drafts = Record<string, Draft>;
const NOTHING: Draft = { volt: null, ampere: null, highest: null, lowest: null, holds: null, enteredFor: null };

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
  const draft = drafts[name] ?? NOTHING;
  const change = (update: (now: Draft) => Partial<Draft>) =>
    setDrafts((all) => {
      const now = all[name] ?? NOTHING;
      return { ...all, [name]: { ...now, ...update(now) } };
    });
  const held = state?.held ?? null;
  // In the editor, the commands do not go to an instrument.
  const live = command === toService;
  // Tests cannot use set currents yet.
  const canHold = live && isUnit(instrument) && !!ratings?.holds_current;
  const { holds: chosen, enteredFor, ...entries } = draft;
  const hasValue = Object.values(entries).some((entry) => entry !== null);
  const holds = canHold && (chosen ?? (hasValue ? enteredFor : null) ?? !!held);
  const modeEntered = canHold && holds !== !!held;
  const entered = modeEntered || hasValue;
  const lowestNow = held?.lowest_volt ?? 0;
  const output = useOutput(instrument, entered);

  /** What is sent: what was entered, otherwise what is set. `null`: not a value. */
  const value = (entry: string | null, unit: "V" | "A", signed: boolean, now?: number | null) =>
    entry === null ? (now ?? undefined) : parse(entry, unit, signed);
  // Tests cannot have negative voltages yet.
  const voltValue = value(draft.volt, "V", live && isUnit(instrument));
  const ampereValue = value(draft.ampere, "A", holds, holds ? held?.ampere : undefined);
  const highestValue = value(draft.highest, "V", false, held?.highest_volt);
  const lowestValue = value(draft.lowest, "V", true, lowestNow);
  const values = holds ? [ampereValue, highestValue, lowestValue] : [voltValue, ampereValue];
  // Otherwise nobody knows what the output will have.
  const isComplete = !(holds || held) || values.every((value) => value !== undefined);
  const valid = !values.includes(null) && isComplete;

  function discard() {
    change(() => NOTHING);
    output.clearError();
  }
  function set(event: FormEvent) {
    event.preventDefault();
    if (output.busy || !entered || !state || !valid) return;
    void output.runAlone(async () => {
      if (holds) {
        // The service keeps what is not stated while the output is on. What the instrument
        // reads back can be slightly outside of the limits.
        const keepsHighest = state.output_on && draft.highest === null;
        const keepsLowest =
          draft.lowest === null && (state.output_on || instrument.limits.negative_volt === null);
        await hold(name, {
          ampere: ampereValue!,
          highest_volt: keepsHighest ? undefined : highestValue!,
          lowest_volt: keepsLowest ? undefined : lowestValue!,
        });
      } else {
        await command(name, "set", {
          volt: voltValue ?? undefined,
          ampere: ampereValue ?? undefined,
        });
      }
      // Keeps what was entered in the meantime.
      change((now) => {
        const keep = (key: keyof typeof entries) => (now[key] === draft[key] ? null : now[key]);
        const kept = {
          volt: keep("volt"),
          ampere: keep("ampere"),
          highest: keep("highest"),
          lowest: keep("lowest"),
        };
        return { ...kept, holds: null, enteredFor: holds };
      });
    });
  }

  /** `null`: there is no such value yet. `undefined`: nothing can be entered. */
  const inHeld = (value?: number) => (state ? (value ?? null) : undefined);
  // In the editor, the value must be stated, although it cannot be another one.
  const volts = ratings?.volts ?? [];
  const enter = (key: "volt" | "ampere" | "highest" | "lowest") => (entry: string | null) =>
    change(() => ({ [key]: entry, enteredFor: holds }));

  return {
    ...output,
    valid,
    set,
    discard,
    canHold,
    holds,
    modeEntered,
    /** Entries for the other kind of value would mean something else. */
    chooseHolds: (holds: boolean) =>
      change(() => ({ ...NOTHING, holds: holds === !!held ? null : holds })),
    volt: {
      entry: draft.volt,
      current: state?.set_volt,
      invalid: voltValue === null,
      fixed: live && !!ratings?.fixed_volt,
      /** What can be entered, if not every value is possible. */
      hint: ratings?.fixed_volt
        ? volts.length === 1
          ? "Fixed"
          : "Fixed or selected on the instrument"
        : volts.length > 0
          ? `Only ${volts.map((volt) => brief(volt)).join(" or ")} V`
          : "",
      onChange: enter("volt"),
    },
    ampere: {
      entry: draft.ampere,
      current: holds ? inHeld(held?.ampere) : state?.set_ampere,
      invalid: ampereValue === null,
      fixed: live && !!ratings?.fixed_ampere,
      hint: ratings?.fixed_ampere ? "Fixed" : holds ? "Negative: into +" : "",
      onChange: enter("ampere"),
    },
    highest: {
      entry: draft.highest,
      current: inHeld(held?.highest_volt),
      invalid: highestValue === null,
      fixed: false,
      hint: "",
      onChange: enter("highest"),
    },
    lowest: {
      entry: draft.lowest,
      current: inHeld(lowestNow),
      invalid: lowestValue === null,
      fixed: false,
      hint: "0 V or negative",
      onChange: enter("lowest"),
    },
  };
}

export type Supply = ReturnType<typeof useSupply>;
