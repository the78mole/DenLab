import { useEffect, useState } from "react";

import { post, useAnswer, type Recording } from "./service";

/** Seconds as `0:42` or `1:02:03`. */
export function duration(seconds: number): string {
  const whole = Math.max(0, Math.floor(seconds));
  const two = (value: number) => String(value).padStart(2, "0");
  const [h, m, s] = [Math.floor(whole / 3600), Math.floor(whole / 60) % 60, whole % 60];
  return h > 0 ? `${h}:${two(m)}:${two(s)}` : `${m}:${two(s)}`;
}

const between = (start: string, end: number) =>
  duration((end - Date.parse(start)) / 1000);

/**
 * Starts and ends the recording. It is the same for all clients.
 *
 * @relation(OPS-006, scope=function)
 */
export function Recorder({ running }: { running: Recording | null }) {
  const [now, setNow] = useState(Date.now);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const id = running?.id;
  useEffect(() => {
    if (!id) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [id]);
  async function toggle() {
    setBusy(true);
    setError(null);
    try {
      await post(`recordings/${running ? "stop" : "start"}`);
    } catch (reason) {
      setError((reason as Error).message);
    }
    setBusy(false);
  }
  const problem =
    running?.error != null
      ? `Nothing is recorded any more: ${running.error}`
      : error;
  return (
    <div className="recorder">
      <button
        type="button"
        aria-label={running ? "Stop recording" : undefined}
        disabled={busy}
        onClick={toggle}
      >
        <span className={running ? "dot running" : "dot"} aria-hidden="true" />
        {running ? `Stop ${between(running.started, now)}` : "Record"}
      </button>
      {problem && (
        <p className="warning" role="alert">
          {problem}
        </p>
      )}
    </div>
  );
}

interface Entry {
  id: string;
  started: string;
  stopped: string | null;
  size: number;
}

/**
 * All recordings with links to download them and to make a test of them.
 *
 * @relation(OPS-006, scope=function)
 */
export function Recordings(props: { makeTest: (id: string) => void }) {
  const { answer, error } = useAnswer<{
    running: Recording | null;
    recordings: Entry[];
  }>("recordings", true);
  if (error) return <p className="warning">{error}</p>;
  if (!answer) return null;
  if (answer.recordings.length === 0) {
    return (
      <p className="note">
        No recordings yet. <b>Record</b> writes down the measurements of all
        instruments and what is done, also on the command line.
      </p>
    );
  }
  return (
    <table className="recordings">
      <thead>
        <tr>
          <th>Started</th>
          <th>Duration</th>
          <th>Size</th>
          <th>Download</th>
          <th>Test</th>
        </tr>
      </thead>
      <tbody>
        {answer.recordings.map(({ id, started, stopped, size }) => (
          <tr key={id}>
            <td>{new Date(started).toLocaleString()}</td>
            <td>
              {stopped
                ? between(started, Date.parse(stopped))
                : id === answer.running?.id
                  ? "running"
                  : "interrupted"}
            </td>
            <td>{Math.ceil(size / 1000)} kB</td>
            <td>
              {["csv", "json"].map((format) => (
                <a
                  key={format}
                  href={`api/v1/recordings/${id}/${format}`}
                  aria-label={`Download ${id} as ${format.toUpperCase()}`}
                  download
                >
                  {format.toUpperCase()}
                </a>
              ))}
            </td>
            <td>
              <button
                type="button"
                className="link"
                aria-label={`Make test of ${id}`}
                disabled={id === answer.running?.id}
                onClick={() => props.makeTest(id)}
              >
                Make test
              </button>
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}
