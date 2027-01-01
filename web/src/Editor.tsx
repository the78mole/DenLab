import { useEffect, useId, useMemo, useState, type ReactNode } from "react";

import { Bench } from "./Bench";
import { brief, frequency, parse, type Unit } from "./quantity";
import {
  get,
  post,
  put,
  useAnswer,
  type Generate,
  type Instrument,
  type Setup,
} from "./service";
import {
  GenerateContext,
  SHAPES,
  SignalDraftsContext,
  useGenerator,
  type SignalDrafts,
} from "./signal";
import { OffsetField, ShapeField, SignalFields } from "./SignalPanel";
import { describeSynced, QUANTITIES, type Synced } from "./run";
import {
  CommandContext,
  DraftsContext,
  limitsText,
  type Drafts,
} from "./supply";
import {
  asSettings,
  asWaveform,
  canRamp,
  captures,
  captureTimes,
  change,
  amplifiers,
  describeCapture,
  describeRange,
  describeWait,
  earliest,
  eventAt,
  fileName,
  follows,
  loadOf,
  marksOf,
  newStep,
  newTest,
  number,
  roundTime,
  settingsAt,
  signalOf,
  ticks,
  timed,
  untimed,
  waitAt,
  withLimit,
  withLoad,
  withNewStep,
  withNewVariant,
  withSignal,
  withSync,
  withTransition,
  withUnit,
  withVariant,
  withWait,
  withoutCapture,
  withoutEvent,
  withoutModel,
  withoutStep,
  type Capture,
  type Event,
  type Expected,
  type Models,
  type Signal,
  type Variant,
  type Step,
  type Sync,
  type Test,
  type Wait,
} from "./test";

interface Stored {
  name: string;
  version: string;
  test: Test;
}

interface Open {
  test: Test;
  /** The test before each change. */
  history: Test[];
  /** What the file contains, or a new test without changes. */
  saved: Test | null;
  /** Name and version of the file, if there is one. */
  file: { name: string; version: string } | null;
  /** File to save to. */
  target: string;
  /** What a recording did not say. */
  notes: string[];
  step: number;
  /** Selected time in seconds. */
  time: number;
}

/** With another test. The selected step and time stay inside of it. */
function withTest(open: Open, test: Test, history: Test[]): Open {
  const step = Math.min(open.step, test.steps.length - 1);
  const time = Math.min(open.time, number(test.steps[step]!.duration));
  return { ...open, test, history, step, time };
}

/**
 * The test that is being edited. It belongs to the page and not to the view,
 * so that it is still there after a look at another view.
 */
export function useEditor() {
  const [open, setOpen] = useState<Open | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const dirty = open !== null && open.test !== open.saved;
  useEffect(() => {
    if (!dirty) return;
    const ask = (event: BeforeUnloadEvent) => event.preventDefault();
    window.addEventListener("beforeunload", ask);
    return () => window.removeEventListener("beforeunload", ask);
  }, [dirty]);

  const show = (test: Test, rest: Partial<Open> = {}) =>
    setOpen({
      // The editor always shows a step.
      test: test.steps.length > 0 ? test : { ...test, steps: [newStep()] },
      history: [],
      saved: null,
      file: null,
      target: fileName(test.name),
      notes: [],
      step: 0,
      time: 0,
      ...rest,
    });
  async function run(action: () => Promise<void>) {
    // The answer belongs to the test that is open now.
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (reason) {
      setError((reason as Error).message);
    }
    setBusy(false);
  }
  const update = (values: Partial<Open>) =>
    setOpen((now) => now && { ...now, ...values });

  return {
    open,
    error,
    busy,
    dirty,
    update,
    create: () => {
      const test = newTest();
      show(test, { saved: test });
    },
    read: (name: string) =>
      run(async () => {
        const { test, version } = await get<Stored>(
          `tests/${encodeURIComponent(name)}`,
        );
        show(test, { saved: test, file: { name, version }, target: name });
      }),
    /** @relation(TST-005, scope=function) */
    convert: (recording: string) =>
      run(async () => {
        if (dirty) {
          throw new Error(
            `Recording ${recording} was not made a test, because the open test has changes. Save or discard them first.`,
          );
        }
        const { test, notes } = await get<{ test: Test; notes: string[] }>(
          `recordings/${recording}/test`,
        );
        show(test, { notes });
      }),
    edit: (update: (test: Test) => Test) =>
      setOpen(
        (now) =>
          now &&
          withTest(now, update(now.test), [...now.history, now.test]),
      ),
    undo: () =>
      setOpen((now) => {
        const test = now?.history.at(-1);
        if (!now || !test) return now;
        return withTest(now, test, now.history.slice(0, -1));
      }),
    save: () =>
      run(async () => {
        if (!open) return;
        const { test, target, file } = open;
        const { version } = await put<Stored>(
          `tests/${encodeURIComponent(target)}`,
          { version: file?.name === target ? file.version : null, test },
        );
        // It may have been changed again in the meantime.
        update({ saved: test, file: { name: target, version } });
      }),
    /** Starts the test as it is shown, also if it is not saved. */
    start: async (path: string) => {
      let started = false;
      await run(async () => {
        await post(path, open!.test);
        started = true;
      });
      return started;
    },
    close: () => {
      setOpen(null);
      setError(null);
    },
  };
}
type EditorState = ReturnType<typeof useEditor>;

/** The tests next to the setup file, or the one that is being edited. */
export function Tests(props: {
  editor: EditorState;
  instruments: Instrument[];
  setup: Setup | null;
  /** Whether a test is running. */
  running: boolean;
  /** Called when a test was started here. */
  started: () => void;
}) {
  const { editor, instruments, setup } = props;
  if (!setup) {
    return <p className="note">Tests need the connections of the setup.</p>;
  }
  return editor.open ? (
    <Editor
      editor={editor}
      open={editor.open}
      instruments={instruments}
      setup={setup}
      running={props.running}
      started={props.started}
    />
  ) : (
    <Files editor={editor} />
  );
}

function Files({ editor }: { editor: EditorState }) {
  const { answer, error } = useAnswer<string[]>("tests", true);
  return (
    <div className="files">
      <p>
        <button type="button" disabled={editor.busy} onClick={editor.create}>
          New test
        </button>
      </p>
      {(editor.error ?? error) && (
        <p className="warning" role="alert">
          {editor.error ?? error}
        </p>
      )}
      {answer?.length === 0 && (
        <p className="note">
          No tests yet. They are in the folder <code>tests</code> next to the
          setup file. <b>Make test</b> under <b>Recordings</b> makes one of a
          recording.
        </p>
      )}
      <ul>
        {answer?.map((name) => (
          <li key={name}>
            <button
              type="button"
              className="link"
              disabled={editor.busy}
              onClick={() => editor.read(name)}
            >
              {name}
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}

/** What a generator has in the editor before the test states a signal. */
const NO_SIGNAL = {
  shape: "sine",
  hertz: 1000,
  peak_volt: 0,
  offset_volt: 0,
  periods: null,
  sample_count: 0,
} as const;

const seconds = (time: number) => `${brief(time)} s`;

/**
 * Editor for the steps of a test: the test bench with the settings at the
 * time that is selected on the timeline. A change becomes an event at this
 * time. Nothing here sets anything on an instrument.
 *
 * @relation(TST-030, TST-031, TST-034, TST-036, scope=function)
 */
function Editor(props: {
  editor: EditorState;
  open: Open;
  instruments: Instrument[];
  setup: Setup;
  running: boolean;
  started: () => void;
}) {
  const { editor, open, setup } = props;
  const { test, time } = open;
  // With the times of the timeline. Only `editStep` changes the test.
  const step = timed(test.steps[open.step]!);
  const names = props.instruments.map(({ name }) => name);
  const drafts = useState<Drafts>({});
  const signalDrafts = useState<SignalDrafts>({});
  const [chosen, setChosen] = useState<string | null>(null);
  const signal = (name: string) => signalOf(step, name, names, setup)?.[1];

  const editStep = (update: (step: Step) => Step) =>
    editor.edit((test) => ({
      ...test,
      steps: test.steps.map((old, i) => (i === open.step ? update(old) : old)),
    }));
  const editSignal = (name: string, update: (signal: Signal) => Signal) =>
    editStep((step) => {
      const instrument = props.instruments.find((instrument) => instrument.name === name);
      const type = instrument?.class === "FunctionGenerator" ? "waveform" : "dc_supply";
      const own = signalOf(step, name, names, setup)?.[0];
      const change = own === undefined ? update : () => untimed(step, own, update);
      return withSignal(step, name, names, setup, change, type);
    });
  const setAt = (name: string, settings: Omit<Event, "at">) => {
    const own = signalOf(step, name, names, setup)?.[0];
    if (own !== undefined && time < earliest(step, own)) {
      const start = seconds(earliest(step, own));
      const other = step.signals[own]!.sync!.signal;
      throw new Error(
        `This signal starts at ${start} together with ${other}. Select that time or a later one.`,
      );
    }
    editSignal(name, (signal) => change(signal, time, settings));
  };

  const used = (name: string) =>
    test.steps.some(
      (step) =>
        signalOf(step, name, names, setup) ||
        Object.values(step.captures ?? {}).some((capture) =>
          captures(name, capture, names, setup),
        ),
    );

  /** The same for the signal of a function generator. */
  async function generate(name: string, wanted: Generate) {
    const { waveform } = settingsAt(signal(name), time);
    const settings = asWaveform(wanted, waveform);
    if (Object.keys(settings).length > 0) setAt(name, settings);
    return { state: null };
  }

  /** Takes the place of the service for the instruments on the bench. */
  async function command(
    name: string,
    action: "set" | "on" | "off" | "release",
    values: { volt?: number; ampere?: number } = {},
  ) {
    const { volt, ampere } = values;
    if (action === "set") {
      setAt(name, asSettings(volt, ampere));
    } else if (action !== "release") {
      setAt(name, { output: action === "on" });
    }
  }

  const instruments = props.instruments.map((instrument): Instrument => {
    const { volt, ampere, on, rampUntil, waveform } = settingsAt(
      signal(instrument.name),
      time,
    );
    return {
      ...instrument,
      connection: "connected",
      error: null,
      warnings: [],
      // They matter to somebody who operates it.
      notes: [],
      state: {
        time: "",
        output_on: on,
        set_volt: volt,
        set_ampere: ampere,
        volt,
        ampere,
        watt: null,
        regulation: rampUntil === null ? null : `Ramp until ${seconds(rampUntil)}`,
        tripped: null,
        controls_locked: false,
        signal:
          instrument.class === "FunctionGenerator" ? (waveform ?? NO_SIGNAL) : null,
      },
    };
  });

  return (
    <DraftsContext value={drafts}>
      <CommandContext value={command}>
        <SignalDraftsContext value={signalDrafts}>
          <GenerateContext value={generate}>
            <Bar
              editor={editor}
              open={open}
              step={step}
              editStep={editStep}
              running={props.running}
              started={props.started}
              real={props.instruments
                .filter(({ name, simulated }) => !simulated && used(name))
                .map(({ name }) => name)}
            />
            <Bench
              planned
              instruments={instruments}
              setup={setup}
              choose={setChosen}
              details={(instrument) => {
                const { name, limits } = instrument;
                return instrument.class === "Oscilloscope" ? (
                  <Captures
                    name={name}
                    captures={captureTimes(step).filter(([, capture]) =>
                      captures(name, capture, names, setup),
                    )}
                    select={(time) => editor.update({ time })}
                    editStep={editStep}
                  />
                ) : (
                  <Events
                    instrument={instrument}
                    name={name}
                    limits={limits}
                    step={step}
                    signal={signalOf(step, name, names, setup)}
                    time={time}
                    select={(time) => editor.update({ time })}
                    edit={(update) => editSignal(name, update)}
                    editStep={editStep}
                  />
                );
              }}
            />
            <Timeline
              time={time}
              duration={number(step.duration)}
              signals={names.flatMap((name) => {
                const found = signal(name);
                return found ? [{ name, signal: found }] : [];
              })}
              step={step}
              chosen={chosen}
              select={(time) => editor.update({ time })}
              edit={editSignal}
              editStep={editStep}
            />
          </GenerateContext>
        </SignalDraftsContext>
      </CommandContext>
    </DraftsContext>
  );
}

/** Names, duration and file of the test, and whether it can run. */
function Bar(props: {
  editor: EditorState;
  open: Open;
  step: Step;
  editStep: (update: (step: Step) => Step) => void;
  running: boolean;
  started: () => void;
  /** Real instruments that the test uses. */
  real: string[];
}) {
  const { editor, open, step, editStep, real } = props;
  const { test } = open;
  const { problem, unchecked, synced, checked } = useCheck(test);
  /** The test for which the question about real instruments is shown. */
  const [asked, setAsked] = useState<Test | null>(null);
  async function run() {
    setAsked(null);
    const path = `test/start?real=${real.length > 0}`;
    if (await editor.start(path)) props.started();
  }
  const select = (step: number) => editor.update({ step, time: 0 });
  return (
    <section className="bar" aria-label="Test">
      <div>
        <Entry
          label="Test"
          hint="A test needs a name"
          value={test.name}
          read={(text) => text.trim() || null}
          commit={(name) => editor.edit((test) => ({ ...test, name }))}
        />
        <label>
          Step
          <select
            value={open.step}
            onChange={(event) => select(Number(event.target.value))}
          >
            {test.steps.map(({ name }, i) => (
              <option key={i} value={i}>
                {i + 1} of {test.steps.length}: {name}
              </option>
            ))}
          </select>
        </label>
        <button
          type="button"
          onClick={() => {
            editor.edit((test) => withNewStep(test, open.step + 1));
            select(open.step + 1);
          }}
        >
          Add step
        </button>
        <button
          type="button"
          disabled={test.steps.length === 1}
          onClick={() => {
            editor.edit((test) => withoutStep(test, open.step));
            select(Math.max(0, open.step - 1));
          }}
        >
          Delete step
        </button>
        <Entry
          key={`name ${open.step}`}
          label="Name of the step"
          hint="A step needs a name"
          value={step.name}
          read={(text) => text.trim() || null}
          commit={(name) => editStep((step) => ({ ...step, name }))}
        />
        <Entry
          key={`duration ${open.step}`}
          label="Duration"
          value={step.duration}
          short
          hint="A time of more than 0 s, such as 1.5 s"
          read={(text) => {
            const value = parse(text, "s");
            return value ? withUnit(value, "s") : null;
          }}
          commit={(duration) => editStep((step) => ({ ...step, duration }))}
        />
        <button
          type="button"
          disabled={open.history.length === 0}
          onClick={editor.undo}
        >
          Undo
        </button>
        <label>
          File
          <input
            value={open.target}
            spellCheck={false}
            onChange={(event) => editor.update({ target: event.target.value })}
          />
        </label>
        <button
          type="button"
          disabled={
            editor.busy || (!editor.dirty && open.file?.name === open.target)
          }
          onClick={editor.save}
        >
          Save
        </button>
        <button
          type="button"
          className="on"
          disabled={editor.busy || props.running || problem !== null}
          onClick={() => (real.length > 0 ? setAsked(test) : void run())}
        >
          Run
        </button>
        <button type="button" disabled={editor.busy} onClick={editor.close}>
          {editor.dirty ? "Discard changes" : "Close"}
        </button>
      </div>
      {asked === test && real.length > 0 && (
        <div className="warning" role="alert">
          <p>
            This test switches real outputs: {real.join(", ")}. Check that the
            device under test is connected as the setup says.
          </p>
          <button type="button" className="on" onClick={() => void run()}>
            Run on real instruments
          </button>{" "}
          <button type="button" onClick={() => setAsked(null)}>
            Cancel
          </button>
        </div>
      )}
      {editor.error && (
        <p className="warning" role="alert">
          {editor.error}
        </p>
      )}
      {open.notes.length > 0 && (
        <div className="warning">
          <p>The recording is not complete in this test:</p>
          <ul>
            {open.notes.map((note, i) => (
              <li key={i}>{note}</li>
            ))}
          </ul>
          <button
            type="button"
            className="link"
            onClick={() => editor.update({ notes: [] })}
          >
            Hide
          </button>
        </div>
      )}
      {Object.keys(step.signals).length === 0 && (
        <p className="note">
          This step does nothing yet. Set a value on an instrument to add the
          first event.
        </p>
      )}
      <p role="status" className={problem ? "warning" : "note"}>
        {problem ??
          `Editing: nothing is set on the instruments. ${
            checked !== test
              ? "" // The check is still running.
              : unchecked.length
                ? `The limits of the setup are checked, but not whether these instruments accept the values: ${unchecked.join(", ")}.`
                : "The values are checked."
          }`}
      </p>
      {checked === test && synced.length > 0 && (
        <ul className="note" aria-label="Triggers">
          {synced.map((one, i) => (
            <li key={i} data-missing={one.path === null}>
              {describeSynced(one)}
              {one.path === null && ". Only a simulation runs without it."}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

interface Check {
  /** Why the test cannot run. */
  problem: string | null;
  /** Instruments whose drivers have not checked the values. */
  unchecked: string[];
  /** The paths of the triggers. */
  synced: Synced[];
}

interface Checked extends Check {
  /** The test that this is about. It is an older one while the check runs. */
  checked: Test | null;
}

/**
 * Lets the service check the test after every change.
 *
 * @relation(TST-034, TST-035, scope=function)
 */
function useCheck(test: Test): Checked {
  const [check, setCheck] = useState<Checked>({
    problem: null,
    unchecked: [],
    synced: [],
    checked: null,
  });
  useEffect(() => {
    let ended = false;
    const timer = setTimeout(async () => {
      let check: Check;
      try {
        check = await post<Check>("test/check", test);
      } catch (reason) {
        const problem = `The test is not checked. ${(reason as Error).message}`;
        check = { problem, unchecked: [], synced: [] };
      }
      if (!ended) setCheck({ ...check, checked: test });
    }, 200);
    return () => {
      ended = true;
      clearTimeout(timer);
    };
  }, [test]);
  return check;
}

/** For an entry that may be left empty. */
const optional = (unit: Unit) => (text: string) => {
  if (text.trim() === "") return "";
  const value = parse(text, unit);
  return value === null ? null : withUnit(value, unit);
};

/** Text that applies with Enter or when the field is left. */
function Entry(props: {
  label: string;
  value: string;
  short?: boolean;
  /** What can be entered. Shown for a wrong value. */
  hint: string;
  read: (text: string) => string | null;
  commit: (value: string) => void;
}) {
  const hint = useId();
  const [text, setText] = useState<string | null>(null);
  const value = text === null ? props.value : props.read(text);
  const apply = () => {
    if (value === null) return;
    if (value !== props.value) props.commit(value);
    setText(null);
  };
  return (
    <div className="entry">
      <label>
        {props.label}
        <input
          className={props.short ? "short" : undefined}
          value={text ?? props.value}
          aria-invalid={value === null}
          aria-describedby={value === null ? hint : undefined}
          onChange={(event) => setText(event.target.value)}
          onBlur={apply}
          onKeyDown={(event) => {
            if (event.key === "Enter") apply();
            if (event.key === "Escape") setText(null);
          }}
        />
      </label>
      {value === null && (
        <small id={hint} role="alert">
          {props.hint}
        </small>
      )}
    </div>
  );
}

/**
 * One timeline for all instruments, with marks where something changes.
 *
 * @relation(TST-030, TST-033, scope=function)
 */
function Timeline(props: {
  time: number;
  duration: number;
  signals: { name: string; signal: Signal }[];
  step: Step;
  chosen: string | null;
  select: (time: number) => void;
  edit: (name: string, update: (signal: Signal) => Signal) => void;
  editStep: (update: (step: Step) => Step) => void;
}) {
  const { time, duration, signals, step, chosen, select, edit } = props;
  const marks = useMemo(() => marksOf(signals, chosen), [signals, chosen]);
  const waits = (step.wait_until ?? []).map(({ at }) => number(at));
  const taken = captureTimes(step);
  const captured = taken.map(([, { at }]) => number(at!));
  const times = [...marks.map(([at]) => at), ...waits, ...captured];
  const before = Math.max(...times.filter((at) => at < time));
  const after = Math.min(...times.filter((at) => at > time));
  const wait = waitAt(step, time);
  const events = signals.flatMap(({ name, signal }) => {
    const event = eventAt(signal, time);
    return event ? [{ name, signal, event }] : [];
  });
  const kept =
    chosen !== null && !events.some(({ name }) => name === chosen)
      ? // A waveform has no ramps.
        signals.find(({ name, signal }) => 
            name === chosen &&
            signal.type === "dc_supply" &&
            // Nothing can change before the start of a synced one.
            !(signal.sync && time < number(signal.events[0]?.at ?? "0 s")),
        )
      : undefined;
  const place = (at: number) => ({ left: `${(at / duration) * 100}%` });

  return (
    <section className="timeline" aria-label="Timeline">
      <div className="at">
        <button
          type="button"
          aria-label="Previous event"
          disabled={!Number.isFinite(before)}
          onClick={() => select(before)}
        >
          ◂
        </button>
        <button
          type="button"
          aria-label="Next event"
          disabled={!Number.isFinite(after)}
          onClick={() => select(after)}
        >
          ▸
        </button>
        <Entry
          label="Time"
          value={seconds(time)}
          short
          hint={`A time from 0 s to ${seconds(duration)}`}
          read={(text) => {
            const value = parse(text, "s");
            return value === null || value > duration ? null : seconds(value);
          }}
          commit={(text) => select(number(text))}
        />
        <ul>
          {events.map(({ name, signal, event }) => (
            <li key={name}>
              <strong>{name}</strong> {describe(event)}
              <EventActions
                name={name}
                signal={signal}
                event={event}
                edit={(update) => edit(name, update)}
              />
            </li>
          ))}
          {wait && (
            <li>
              <strong>Wait for</strong> {describeWait(wait)}
              <button
                type="button"
                aria-label={`Delete wait point at ${wait.at}`}
                onClick={() =>
                  props.editStep((step) => withWait(step, wait, null))
                }
              >
                Delete
              </button>
            </li>
          )}
          {taken.map(
            ([name, capture]) =>
              number(capture.at!) === time && (
                <li key={`capture ${name}`}>
                  <strong>Capture {name}</strong> {describeCapture(capture)}
                </li>
              ),
          )}
          {events.length === 0 && !wait && !captured.includes(time) && (
            <li>No event at this time. A change on an instrument adds one.</li>
          )}
        </ul>
        {kept && (
          <button
            type="button"
            title="A ramp can begin or end here"
            onClick={() => {
              const { volt, ampere } = settingsAt(kept.signal, time);
              edit(kept.name, (signal) =>
                change(signal, time, asSettings(volt, ampere)),
              );
            }}
          >
            Hold values of {kept.name} here
          </button>
        )}
      </div>
      <div className="track">
        <div className="marks">
          {waits.map((at, i) => (
            <button
              // Two can be at the same time until that is corrected.
              key={`wait ${i}`}
              type="button"
              tabIndex={-1}
              className="wait"
              aria-label={`Go to the wait point at ${seconds(at)}`}
              title={`${seconds(at)}: wait point`}
              style={place(at)}
              onClick={() => select(at)}
            />
          ))}
          {captured.map((at, i) => (
            <button
              key={`capture ${i}`}
              type="button"
              tabIndex={-1}
              className="capture"
              aria-label={`Go to the capture at ${seconds(at)}`}
              title={`${seconds(at)}: capture`}
              style={place(at)}
              onClick={() => select(at)}
            />
          ))}
          {marks.map(([at, own]) => (
            <button
              key={at}
              type="button"
              // The buttons before and after are there for the keyboard.
              tabIndex={-1}
              data-chosen={own}
              aria-label={`Go to ${seconds(at)}`}
              title={seconds(at)}
              style={place(at)}
              onClick={() => select(at)}
            />
          ))}
        </div>
        <input
          type="range"
          aria-label="Selected time"
          aria-valuetext={seconds(time)}
          min={0}
          max={duration}
          step="any"
          value={time}
          onChange={(event) => select(roundTime(Number(event.target.value), duration))}
        />
        <div className="ticks" aria-hidden="true">
          {ticks(duration).map((at) => (
            <span key={at} style={place(at)}>
              {seconds(at)}
            </span>
          ))}
        </div>
      </div>
    </section>
  );
}

const describe = ({ voltage, current_limit, output, transition, ...waveform }: Event) =>
  [
    waveform.shape && SHAPES[waveform.shape].toLowerCase(),
    waveform.frequency && frequency(parse(waveform.frequency, "Hz") ?? 0),
    waveform.amplitude && `amplitude ${waveform.amplitude}`,
    waveform.offset && `offset ${waveform.offset}`,
    voltage,
    current_limit && `up to ${current_limit}`,
    // One event has one transition. A step of only one of them needs another time.
    transition === "linear" &&
      voltage &&
      current_limit &&
      "both change as a ramp",
    output !== undefined && (output ? "output on" : "output off"),
  ]
    .filter(Boolean)
    .join(", ");

/** @relation(TST-032, scope=function) */
function EventActions(props: {
  name: string;
  signal: Signal;
  event: Event;
  edit: (update: (signal: Signal) => Signal) => void;
}) {
  const { name, signal, event, edit } = props;
  const linear = event.transition === "linear";
  const of = `of ${name} at ${event.at}`;
  return (
    <>
      {signal.type === "dc_supply" && (
        <select
          aria-label={`Transition ${of}`}
          value={linear ? "linear" : "step"}
          // An event that is wrong can always be made right.
          disabled={!linear && !canRamp(signal, event)}
          onChange={({ target }) =>
            edit((signal) =>
              withTransition(signal, event.at, target.value === "linear"),
            )
          }
        >
          <option value="step">Step</option>
          <option value="linear">Linear ramp</option>
        </select>
      )}
      <button
        type="button"
        aria-label={`Delete event ${of}`}
        onClick={() => edit((signal) => withoutEvent(signal, event.at))}
      >
        Delete
      </button>
    </>
  );
}

/**
 * The captures of an oscilloscope in this step.
 *
 * @relation(TST-041, scope=function)
 */
function Captures(props: {
  name: string;
  captures: [string, Capture][];
  select: (time: number) => void;
  editStep: (update: (step: Step) => Step) => void;
}) {
  const { captures, select, editStep } = props;
  return (
    <>
      <h2>{props.name}</h2>
      {captures.length === 0 && <p className="note">No captures in this step.</p>}
      {captures.map(([name, capture]) => (
        <section key={name} aria-label={`Capture ${name}`}>
          <h3>Capture {name}</h3>
          <p>
            <button
              type="button"
              className="link"
              onClick={() => select(number(capture.at!))}
            >
              {capture.at}
            </button>
            : {describeCapture(capture)}
          </p>
          <ul className="channels">
            {Object.entries(capture.channels).map(([channel, { hi, lo, ...own }]) => (
              <li key={channel}>
                <strong>{channel}</strong> from {hi} to {lo}, {own.volt_per_div} per
                division
                <ul>
                  {Object.entries(own.expected ?? {}).map(([quantity, range]) => (
                    <li key={quantity}>
                      {QUANTITIES[quantity as keyof typeof QUANTITIES]}:{" "}
                      {describeRange(range)}
                    </li>
                  ))}
                </ul>
              </li>
            ))}
          </ul>
          <button
            type="button"
            onClick={() => editStep((step) => withoutCapture(step, name))}
          >
            Delete capture {name}
          </button>
        </section>
      ))}
      <p className="note">
        Captures are added and changed in the test file, under <code>captures</code>.
        This editor keeps them.
      </p>
    </>
  );
}

/** Shape, frequency, amplitude and offset at the selected time. */
function WaveformSettings({ instrument, time }: { instrument: Instrument; time: number }) {
  const generator = useGenerator(instrument);
  return (
    <form className="waveform" aria-label="Signal" onSubmit={generator.set}>
      <h3>Signal at {seconds(time)}</h3>
      <ShapeField
        generator={generator}
        // A test cannot have an own waveform yet.
        shapes={generator.shapes.filter((shape) => shape !== "samples")}
      />
      <SignalFields generator={generator} hints />
      <OffsetField generator={generator} />
      <div>
        <button disabled={!generator.canSet}>Set</button>
        <button type="button" disabled={!generator.entered} onClick={generator.discard}>
          Discard
        </button>
      </div>
    </form>
  );
}

/** For a time such as `500 us`. It keeps the unit that was entered. */
const readDelay = (text: string) => {
  if (/^\s*0?\s*$/.test(text)) return "0 s";
  const number = text.trim().replace(",", ".");
  if (/^(\d+\.?\d*|\.\d+)$/.test(number)) return `${number} s`;
  return /^(\d+\.?\d*|\.\d+)\s*[munµμ]?s$/.test(number) ? number : null;
};

/**
 * Whether a signal starts at its own time or together with another one.
 *
 * @relation(SYN-006, SYN-011, scope=function)
 */
function Start(props: {
  step: Step;
  signal: [string, Signal];
  editStep: (update: (step: Step) => Step) => void;
}) {
  const { step, editStep } = props;
  const [name, { sync }] = props.signal;
  const others = Object.keys(step.signals).filter((other) => !follows(step, other, name));
  // One that is missing is an error, which must be visible.
  if (sync && !others.includes(sync.signal)) others.push(sync.signal);
  if (others.length === 0) return null;
  const commit = (sync: Sync | null) => editStep((step) => withSync(step, name, sync));
  return (
    <div className="start">
      <label>
        Starts
        <select
          value={sync ? `with ${sync.signal}` : ""}
          onChange={({ target }) => {
            const signal = others.find((other) => target.value === `with ${other}`);
            commit(signal === undefined ? null : { ...sync, signal });
          }}
        >
          <option value="">at its own time</option>
          {others.map((other) => (
            <option key={other} value={`with ${other}`}>
              with {other}
            </option>
          ))}
        </select>
      </label>
      {sync && (
        <Entry
          label="Delay"
          short
          value={sync.delay ?? "0 s"}
          hint="A time such as 500 us"
          read={readDelay}
          commit={(delay) => commit({ ...sync, delay })}
        />
      )}
      {sync && (
        <Entry
          label="Largest time error, empty if any is good"
          short
          value={sync.max_time_error ?? ""}
          hint="A time such as 1 us, or empty"
          read={(text) => (text.trim() === "" ? "" : readDelay(text))}
          commit={(max_time_error) => {
            const { max_time_error: _, ...rest } = sync;
            commit(max_time_error ? { ...rest, max_time_error } : rest);
          }}
        />
      )}
    </div>
  );
}

/** Everything that the step says about one instrument. */
function Events(props: {
  instrument: Instrument;
  name: string;
  limits: Instrument["limits"];
  step: Step;
  signal: [string, Signal] | undefined;
  time: number;
  select: (time: number) => void;
  edit: (update: (signal: Signal) => Signal) => void;
  editStep: (update: (step: Step) => Step) => void;
}) {
  const { name, limits, step, signal, time, select, edit, editStep } = props;
  let list: ReactNode = <p className="note">No events in this step.</p>;
  if (signal) {
    list = (
      <table className="events">
        <thead>
          <tr>
            <th>Time</th>
            <th>Settings</th>
            <th>{signal[1].type === "dc_supply" ? "Transition" : "Change"}</th>
          </tr>
        </thead>
        <tbody>
          {signal[1].events.map((event) => (
            <tr key={event.at} aria-current={number(event.at) === time}>
              <td>
                <button
                  type="button"
                  className="link"
                  onClick={() => select(number(event.at))}
                >
                  {event.at}
                </button>
              </td>
              <td>{describe(event)}</td>
              <td>
                <EventActions
                  name={name}
                  signal={signal[1]}
                  event={event}
                  edit={edit}
                />
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    );
  }
  return (
    <>
      <h2>{name}</h2>
      {signal && (
        <p className="note">
          Signal “{signal[0]}” from {signal[1].hi} to {signal[1].lo}
        </p>
      )}
      <p className="note">
        Limits: {limitsText(limits)}
      </p>
      {props.instrument.class === "FunctionGenerator" && (
        <WaveformSettings instrument={props.instrument} time={time} />
      )}
      {signal && <Start step={step} signal={signal} editStep={editStep} />}
      {list}
      {signal?.[1].type === "waveform" && (
        <>
          <p className="note">
            A function generator measures nothing. What is expected of its signal
            belongs to a capture of an oscilloscope.
          </p>
          <Simulated step={step} signal={signal[1]} editStep={editStep} />
        </>
      )}
      {signal?.[1].type === "dc_supply" && (
        <>
          <WaitPoints
            step={step}
            signal={signal[0]}
            time={time}
            editStep={editStep}
          />
          <ExpectedValues
            step={step}
            signal={signal[0]}
            time={time}
            editStep={editStep}
          />
          <Simulated step={step} signal={signal[1]} editStep={editStep} />
        </>
      )}
    </>
  );
}

/**
 * Where the step waits for a value that is measured at a signal.
 *
 * @relation(TST-039, scope=function)
 */
function WaitPoints(props: {
  step: Step;
  signal: string;
  time: number;
  editStep: (update: (step: Step) => Step) => void;
}) {
  const { step, signal, time, editStep } = props;
  const waits = step.wait_until ?? [];
  const taken = waitAt(step, time) !== undefined;
  const add = () => {
    const at = withUnit(time, "s");
    editStep((step) =>
      withWait(step, null, { at, signal, voltage: {}, timeout: "10 s" }),
    );
  };
  return (
    <>
      <h3>Wait points</h3>
      {waits.map((wait, i) => {
        if (wait.signal !== signal) return null;
        const replace = (by: Wait | null) =>
          editStep((step) => withWait(step, wait, by));
        const quantity = wait.current ? "current" : "voltage";
        const unit = wait.current ? "A" : "V";
        const { voltage, current, ...others } = wait;
        const limits = voltage ?? current ?? {};
        const limit = (label: string, limit: "min" | "max") => (
          <Entry
            label={label}
            short
            value={limits[limit] ?? ""}
            hint={`A value in ${unit}, or empty`}
            read={optional(unit)}
            commit={(value) => {
              const { [limit]: _, ...rest } = limits;
              const range = value ? { ...rest, [limit]: value } : rest;
              replace({ ...others, [quantity]: range });
            }}
          />
        );
        return (
          <fieldset key={`${waits.length} ${i}`}>
            <legend>Wait point {i + 1}</legend>
            <Entry
              label="At"
              short
              value={wait.at}
              hint="A time in the step, such as 1.5 s"
              read={(text) => optional("s")(text) || null}
              commit={(at) => replace({ ...wait, at })}
            />
            <label>
              Measured
              <select
                value={quantity}
                // The limits have another unit then.
                onChange={({ target }) =>
                  replace({ ...others, [target.value]: {} })
                }
              >
                <option value="voltage">Voltage</option>
                <option value="current">Current</option>
              </select>
            </label>
            <Entry
              label="Longest wait"
              short
              value={wait.timeout}
              hint="A time of more than 0 s, such as 10 s"
              read={(text) => {
                const value = parse(text, "s");
                return value ? withUnit(value, "s") : null;
              }}
              commit={(timeout) => replace({ ...wait, timeout })}
            />
            {limit("At least", "min")}
            {limit("At most", "max")}
            <Entry
              label="Must last"
              short
              value={wait.for ?? ""}
              hint="A time such as 0.5 s, or empty"
              read={optional("s")}
              commit={(value) => {
                const { for: _, ...rest } = wait;
                replace(value ? { ...rest, for: value } : rest);
              }}
            />
            <button type="button" onClick={() => replace(null)}>
              Delete
            </button>
          </fieldset>
        );
      })}
      <p className="note">
        The step waits here until the measured value is within the limits. Its
        time stands still meanwhile, and the outputs keep their values.
      </p>
      <button type="button" disabled={taken} onClick={add}>
        {taken
          ? `There is a wait point at ${seconds(time)}`
          : `Add wait point at ${seconds(time)}`}
      </button>
    </>
  );
}

/**
 * What must be measured at a signal. Only the user can say that, so nothing is
 * filled in from the settings or the model.
 *
 * @relation(TST-001, TST-012, scope=function)
 */
function ExpectedValues(props: {
  step: Step;
  signal: string;
  time: number;
  editStep: (update: (step: Step) => Step) => void;
}) {
  const { step, signal, time, editStep } = props;
  const expected = step.expected ?? [];
  const replace = (index: number, ...by: Expected[]) =>
    editStep((step) => ({
      ...step,
      expected: (step.expected ?? []).toSpliced(index, 1, ...by),
    }));
  const add = () => {
    const end = number(step.duration);
    const from = withUnit(time < end ? time : 0, "s");
    editStep((step) => ({
      ...step,
      expected: [...(step.expected ?? []), { signal, from, to: step.duration }],
    }));
  };
  return (
    <>
      <h3>Expected values</h3>
      {expected.map((one, i) => {
        if (one.signal !== signal) return null;
        const limit = (
          label: string,
          quantity: "voltage" | "current",
          limit: "min" | "max",
        ) => (
          <Entry
            label={label}
            short
            value={one[quantity]?.[limit] ?? ""}
            hint={`A value in ${quantity === "voltage" ? "V" : "A"}, or empty`}
            read={optional(quantity === "voltage" ? "V" : "A")}
            commit={(value) =>
              replace(i, withLimit(one, quantity, limit, value || null))
            }
          />
        );
        const end = (label: string, end: "from" | "to") => (
          <Entry
            label={label}
            short
            value={one[end]}
            hint="A time in the step, such as 1.5 s"
            read={(text) => optional("s")(text) || null}
            commit={(value) => replace(i, { ...one, [end]: value })}
          />
        );
        return (
          // With another number of them, this can be another one.
          <fieldset key={`${expected.length} ${i}`}>
            <legend>Expected value {i + 1}</legend>
            {end("From", "from")}
            {limit("Lowest voltage", "voltage", "min")}
            {limit("Lowest current", "current", "min")}
            {end("To", "to")}
            {limit("Highest voltage", "voltage", "max")}
            {limit("Highest current", "current", "max")}
            <button type="button" onClick={() => replace(i)}>
              Delete
            </button>
          </fieldset>
        );
      })}
      <p className="note">
        Every measurement in this time must be within the limits. Leave time for
        the values to settle after a change.
      </p>
      <button type="button" onClick={add}>
        Add expected value
      </button>
    </>
  );
}

/** What a model says about amplifiers, which only the test file can change. */
function Amplifiers(props: { models: Models; commit: (models: Models) => void }) {
  const { models, commit } = props;
  return amplifiers(models).map(([name, { signal, hi, lo, gain }]) => (
    <p key={name} className="amplifier">
      <strong>{name}</strong>: amplifier from {hi} to {lo}, {gain} times the signal{" "}
      {signal}{" "}
      <button type="button" onClick={() => commit(withoutModel(models, name))}>
        Delete amplifier {name}
      </button>
    </p>
  ));
}

/**
 * The device under test at a signal in a simulation, also with faults.
 *
 * @relation(TST-011, TST-013, scope=function)
 */
function Simulated(props: {
  step: Step;
  signal: Signal;
  editStep: (update: (step: Step) => Step) => void;
}) {
  const { step, signal, editStep } = props;
  const variants = Object.entries(step.variants ?? {});
  const amplifies = amplifiers(step.model ?? {}).length > 0;
  return (
    <>
      <h3>Device under test in a simulation</h3>
      <label className="check">
        <input
          type="checkbox"
          checked={step.model !== undefined}
          // This editor could not add them again.
          disabled={amplifies}
          onChange={({ target }) =>
            editStep(({ model: _, ...step }) =>
              target.checked ? { ...step, model: {} } : step,
            )
          }
        />
        This step has a model, for all signals
      </label>
      {step.model ? (
        <Entry
          label="Resistance here, empty if nothing is connected"
          short
          value={loadOf(step.model, signal) ?? ""}
          hint="A value in Ohm, or empty"
          read={optional("Ohm")}
          commit={(value) =>
            editStep((step) => ({
              ...step,
              model: withLoad(step.model ?? {}, signal, value || null),
            }))
          }
        />
      ) : (
        <p className="note">
          Without a model, a simulation measures but does not evaluate the
          expected values.
        </p>
      )}
      <Amplifiers
        models={step.model ?? {}}
        commit={(model) => editStep((step) => ({ ...step, model }))}
      />
      {amplifies && (
        <p className="note">Amplifiers are added and changed in the test file.</p>
      )}
      {/* Also without a model, which is an error that must be visible. */}
      {(step.model || variants.length > 0) && (
        <>
          <h3>Other models, such as a fault</h3>
          {variants.map(([name, { must, model }], i) => (
            <fieldset key={`${variants.length} ${i}`}>
              <legend>Model {i + 1}</legend>
              <Entry
                label="Name"
                short
                value={name}
                hint="A name that no other model has"
                read={(text) => {
                  const other = text.trim();
                  const taken = variants.some(([name], j) => j !== i && name === other);
                  return other === "" || taken ? null : other;
                }}
                commit={(value) =>
                  editStep((step) => withVariant(step, name, { name: value }))
                }
              />
              <label>
                The step must
                <select
                  value={must}
                  onChange={({ target }) =>
                    editStep((step) =>
                      withVariant(step, name, {
                        must: target.value as Variant["must"],
                      }),
                    )
                  }
                >
                  <option value="fail">fail</option>
                  <option value="pass">pass</option>
                </select>
              </label>
              <Entry
                label="Resistance here"
                short
                value={loadOf(model, signal) ?? ""}
                hint="A value in Ohm, or empty"
                read={optional("Ohm")}
                commit={(value) =>
                  editStep((step) =>
                    withVariant(step, name, {
                      model: withLoad(model, signal, value || null),
                    }),
                  )
                }
              />
              <Amplifiers
                models={model}
                commit={(model) => editStep((step) => withVariant(step, name, { model }))}
              />
              <button
                type="button"
                onClick={() =>
                  editStep((step) => withVariant(step, name, null))
                }
              >
                Delete
              </button>
            </fieldset>
          ))}
          <p className="note">
            A simulation also runs the step with each of them. So it shows
            whether the expected values find the fault.
          </p>
          <button type="button" onClick={() => editStep(withNewVariant)}>
            Add model
          </button>
        </>
      )}
    </>
  );
}
