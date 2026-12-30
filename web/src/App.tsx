import { useEffect, useState } from "react";

import { AnyPanel } from "./AnyPanel";
import { Bench } from "./Bench";
import { Tests, useEditor } from "./Editor";
import { Recorder, Recordings } from "./Recordings";
import {
  isSupply,
  post,
  useLive,
  useServiceInfo,
  useSetup,
  type OffResults,
} from "./service";
import { SignalDraftsContext, type SignalDrafts } from "./signal";
import { DraftsContext, type Drafts } from "./supply";
import { TestStatus } from "./TestRun";

const VIEWS = {
  bench: "Test bench",
  panels: "Panels",
  recordings: "Recordings",
  tests: "Tests",
};
type View = keyof typeof VIEWS;

/**
 * Web UI: the setup as a test bench, or a panel for every instrument.
 *
 * @relation(ARCH-003, OPS-004, scope=function)
 */
export function App() {
  const live = useLive();
  const instruments = live?.instruments ?? null;
  const supplies = instruments?.filter(isSupply) ?? [];
  const service = useServiceInfo(instruments !== null);
  const { answer: setup, error } = useSetup(instruments !== null);
  const drafts = useState<Drafts>({});
  const signalDrafts = useState<SignalDrafts>({});
  const editor = useEditor();
  const [chosen, setChosen] = useState<View | null>(null);
  // The panels are easier to use on a small screen.
  const connected = !!setup && Object.keys(setup.connections).length > 0;
  const wanted: View =
    chosen ?? (connected && window.innerWidth >= 900 ? "bench" : "panels");
  const view = wanted === "bench" && !setup ? "panels" : wanted;
  const benchShown =
    view === "bench" || (view === "tests" && !!setup && editor.open !== null);
  return (
    <DraftsContext value={drafts}>
    <SignalDraftsContext value={signalDrafts}>
      <header className="top">
        <h1>DenLab</h1>
        {service && (
          <p>
            {setup?.station.name && <strong>{setup.station.name} </strong>}
            {service.setup}
            {service.setup_changed &&
              " (changed since the start of the service, restart it to apply)"}
          </p>
        )}
        <div className="views" role="group" aria-label="View">
          {(Object.keys(VIEWS) as View[]).map((name) => (
            <button
              key={name}
              type="button"
              aria-pressed={view === name}
              disabled={name === "bench" && !setup}
              onClick={() => setChosen(name)}
            >
              {VIEWS[name]}
            </button>
          ))}
        </div>
        {live && <Recorder running={live.recording} />}
        <AllOff someOn={!!instruments?.some((i) => i.state?.output_on && !i.ratings?.unswitchable)} />
      </header>
      {error && !setup && (
        <p className="warning">The test bench is not available: {error}</p>
      )}
      {live?.test && <TestStatus run={live.test} />}
      <main className={instruments && benchShown ? "bench" : ""}>
        {instruments === null ? (
          <p className="warning" role="alert">
            No connection to the service. The state of all outputs is unknown.
            Any command of <code>denlab</code>, such as{" "}
            <code>denlab status</code>, starts the service.
          </p>
        ) : view === "bench" && setup ? (
          <Bench instruments={instruments} setup={setup} />
        ) : view === "recordings" ? (
          // A new list when a recording starts or ends.
          <Recordings
            key={live?.recording?.id}
            makeTest={(id) => {
              void editor.convert(id);
              setChosen("tests");
            }}
          />
        ) : view === "tests" ? (
          <Tests
            editor={editor}
            instruments={supplies}
            setup={setup}
            running={live?.test?.progress === "running"}
            // There are the live values.
            started={() => setChosen("bench")}
          />
        ) : (
          instruments.map((instrument) => (
            <AnyPanel key={instrument.name} instrument={instrument} />
          ))
        )}
      </main>
    </SignalDraftsContext>
    </DraftsContext>
  );
}

const DONE = "All outputs are off.";
const OTHERS = "All other outputs are off.";

/** @relation(SAF-004, SAF-006, SAF-018, scope=function) */
function AllOff({ someOn }: { someOn: boolean }) {
  const [message, setMessage] = useState<string | null>(null);
  // Someone has switched an output on again.
  useEffect(() => {
    if (someOn) setMessage((now) => (now?.startsWith(DONE) || now?.startsWith(OTHERS) ? null : now));
  }, [someOn]);
  // It would become wrong unnoticed, for example if the connection is lost. What the
  // outputs do while they are off stays.
  useEffect(() => {
    if (!message?.startsWith(DONE)) return;
    const timer = setTimeout(() => setMessage(message.slice(DONE.length).trim() || null), 5000);
    return () => clearTimeout(timer);
  }, [message]);
  async function off() {
    setMessage(null);
    try {
      const { outputs, not_switchable, not_disconnected } = await post<OffResults>("all-off");
      const on = outputs.filter((output) => !output.off);
      const problems = [
        ...on.map(({ name, detail }) => `${name} may still be on: ${detail}`),
        ...not_switchable.map(
          (name) => `DenLab cannot switch ${name}, which may still be on.`,
        ),
      ];
      if (on.length === 0 && problems.length > 0) {
        problems.unshift(OTHERS);
      }
      if (problems.length === 0) problems.push(DONE);
      const connected = not_disconnected.map(({ name, detail }) => `${name} ${detail}.`);
      setMessage([...problems, ...connected].join("\n"));
    } catch (reason) {
      const { message } = reason as Error;
      setMessage(`Outputs may still be on. ${message}`);
    }
  }
  return (
    <div className="all-off">
      <button type="button" className="off" onClick={off}>
        All Outputs Off
      </button>
      <small>No emergency stop. It does not replace protection in hardware.</small>
      <p role="status">{message}</p>
    </div>
  );
}
