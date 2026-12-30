import {
  BaseEdge,
  ConnectionMode,
  Controls,
  Handle,
  Position,
  ReactFlow,
  useReactFlow,
  type Edge,
  type EdgeProps,
  type Node,
  type NodeProps,
} from "@xyflow/react";
import "@xyflow/react/dist/style.css";
import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";

import {
  ADAPTER_WIDTH,
  DEVICE,
  DUT_WIDTH,
  INPUTS,
  layout,
  SIGNAL_OUTPUT,
  split,
  type Cable,
  type Side,
  type Pad,
} from "./layout";
import { AnyPanel } from "./AnyPanel";
import { CONNECTION, Field } from "./Panel";
import { show } from "./quantity";
import { hasOutput, type Instrument, type Setup } from "./service";
import { describe, describeBriefly, useGenerator } from "./signal";
import { Curve, SignalFields } from "./SignalPanel";
import { direction, limitLamp, useSupply, type Output } from "./supply";

type DeviceNode = Node<
  {
    instrument: Instrument;
    open: (name: string) => void;
    choose?: (name: string) => void;
    /** Colour of its instrument, if this has several devices on the bench. */
    group: number | null;
  },
  "device" | "scope" | "generator"
>;
type DutNode = Node<
  { name: string; pads: Pad[]; taps: Pad[]; supplies: Instrument[]; planned?: boolean },
  "dut"
>;
type AdapterNode = Node<{ name: string; pads: Pad[]; side: Side }, "adapter">;
type AroundEdge = Edge<{ left: number; right: number; y: number }, "around">;

/**
 * The setup as a test bench: device under test in the middle, sources on its
 * left, measuring instruments on its right, test adapter in between. Shows live
 * values, the basic functions are on the devices.
 *
 * @relation(MOD-010, ARCH-007, TST-038, scope=function)
 */
export function Bench(props: {
  instruments: Instrument[];
  setup: Setup;
  /** The values are settings of a test and not measured. */
  planned?: boolean;
  /** Called when an instrument is used. */
  choose?: (name: string) => void;
  /** Instead of the panel. */
  details?: (instrument: Instrument) => ReactNode;
}) {
  const { instruments, setup, planned, choose } = props;
  const container = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState<string | null>(null);
  const names = JSON.stringify(
    instruments.map(({ name, class: kind }) => ({ name, class: kind })),
  );
  // Values change ten times per second, the arrangement does not.
  const plan = useMemo(() => layout(JSON.parse(names), setup), [names, setup]);
  const part = (name: string) => instruments.find((i) => i.name === name)!;

  const groups = [...new Set(instruments.map((i) => i.instrument))].filter(
    (name) => instruments.filter((i) => i.instrument === name).length > 1,
  );
  const group = (name: string) => {
    const index = groups.indexOf(part(name).instrument);
    return index < 0 ? null : index;
  };
  const joined = new Set(
    Object.values(setup.connections)
      .filter((net) => net.some((terminal) => terminal.startsWith("dut.")))
      .flatMap((net) => net.map((terminal) => split(terminal).part)),
  );
  // By default, parts that cannot be moved do not react to the pointer.
  const fixed = { className: "nopan", style: { pointerEvents: "all" } } as const;
  const nodes: (DeviceNode | AdapterNode | DutNode)[] = [
    ...plan.devices.map(({ name, x, y }): DeviceNode => ({
      id: name,
      type: NODE_TYPE[part(name).class],
      ...fixed,
      position: { x, y },
      width: DEVICE.width,
      height: DEVICE.height,
      data: { instrument: part(name), open: setOpen, choose, group: group(name) },
    })),
    ...(["left", "right"] as const).flatMap((side): AdapterNode[] => {
      const board = side === "left" ? plan.adapter : plan.adapterRight;
      if (!board) return [];
      return [
        {
          id: nodeOf("adapter", side),
          type: "adapter",
          ...fixed,
          position: { x: board.x, y: board.y },
          width: ADAPTER_WIDTH,
          height: board.height,
          data: {
            name: setup.adapter.name || "Test adapter",
            pads: board.pads,
            side,
          },
        },
      ];
    }),
    {
      id: "dut",
      type: "dut",
      ...fixed,
      position: { x: plan.dut.x, y: plan.dut.y },
      width: DUT_WIDTH,
      height: plan.dut.height,
      data: {
        name: setup.dut.name || "Device under test",
        pads: plan.dut.pads,
        taps: plan.dut.taps,
        supplies: instruments.filter((i) => hasOutput(i) && joined.has(i.name)),
        planned,
      },
    },
  ];
  const edges: Edge[] = plan.cables.map((cable) => {
    const { id, net, from, to, plus, signal, below } = cable;
    return {
      id,
      ...(below && { type: "around", data: below }),
      ...ends(cable),
      className: signal ? "signal" : plus ? "plus" : "minus",
      ariaLabel: `${net}: ${from.part}.${from.terminal} to ${to.part}.${to.terminal}`,
    };
  });
  const details = instruments.find(({ name }) => name === open);

  return (
    <>
      {plan.cables.length === 0 && (
        <p className="note">
          The setup file has no connections yet. They are described in the
          documentation of the setup file.
        </p>
      )}
      <ReactFlow
        ref={container}
        // Fits everything into the window again when a part is added.
        key={`${names} ${plan.adapter?.height} ${plan.adapterRight?.height} ${plan.dut.height}`}
        nodes={nodes}
        edges={edges}
        nodeTypes={NODE_TYPES}
        edgeTypes={EDGE_TYPES}
        connectionMode={ConnectionMode.Loose}
        nodesDraggable={false}
        nodesConnectable={false}
        nodesFocusable={false}
        edgesFocusable={false}
        elementsSelectable={false}
        deleteKeyCode={null}
        zoomOnDoubleClick={false}
        minZoom={0.2}
        maxZoom={1.5}
        fitView
        fitViewOptions={FIT}
      >
        <FitAgain container={container} />
        <Controls showInteractive={false} />
      </ReactFlow>
      {details && (
        <Details
          key={details.name}
          name={details.name}
          close={() => setOpen(null)}
        >
          {props.details?.(details) ?? <AnyPanel instrument={details} />}
        </Details>
      )}
    </>
  );
}

/** The test adapter has one board on each side that it is needed on. */
const nodeOf = (part: string, side: Side) =>
  part === "adapter" && side === "right" ? "adapter right" : part;

/** Where a cable begins and ends. The device under test has contacts on both
 * edges, and the adapter has two for every net. */
function ends({ net, from, to, side, below }: Cable) {
  // Such a cable comes from the right to a board on the left.
  const across = side === "right" && to.part === "adapter" && !!below;
  const handle = ({ part, terminal }: Cable["to"], contact: "in" | "out") =>
    part === "adapter"
      ? `${contact} ${net}`
      : part === "dut" && side === "right"
        ? `right ${terminal}`
        : terminal;
  return {
    source: nodeOf(from.part, side),
    sourceHandle: handle(from, "out"),
    target: across ? to.part : nodeOf(to.part, side),
    targetHandle: handle(to, across ? "out" : "in"),
  };
}

const FIT = { padding: "3%", maxZoom: 1 } as const;

/** Shows the whole bench again when it gets more or less space, for example
 * because the result of a test appears above it. */
function FitAgain(props: { container: RefObject<HTMLDivElement | null> }) {
  const { container } = props;
  const { fitView } = useReactFlow();
  useEffect(() => {
    const observer = new ResizeObserver(() => void fitView(FIT));
    observer.observe(container.current!);
    return () => observer.disconnect();
  }, [container, fitView]);
  return null;
}

function Details(props: {
  name: string;
  close: () => void;
  children: ReactNode;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  // Not modal: "All Outputs Off" must stay within reach.
  useEffect(() => {
    const opener = document.activeElement;
    dialog.current?.show();
    // The dialog is removed instead of closed, so the browser does not do that.
    // Without a focus, it was in the dialog. Otherwise other details were opened.
    return () => {
      const lost = document.activeElement === document.body;
      if (lost && opener instanceof HTMLElement) opener.focus();
    };
  }, []);
  return (
    <dialog
      ref={dialog}
      aria-label={`Details of ${props.name}`}
      onClose={props.close}
      onKeyDown={(event) => event.key === "Escape" && props.close()}
    >
      <button type="button" onClick={props.close}>
        Close
      </button>
      {props.children}
    </dialog>
  );
}

const NODE_TYPE = {
  PowerSupply: "device",
  SourceMeasureUnit: "device",
  FunctionGenerator: "generator",
  Oscilloscope: "scope",
} as const;

const JACKS = [
  { terminal: "+", top: 130, kind: "plus" },
  { terminal: "-", top: 170, kind: "minus" },
];
const SIGNAL_JACKS = [
  { terminal: SIGNAL_OUTPUT, top: 130, kind: "signal" },
  { terminal: "GND", top: 170, kind: "minus" },
];

/** Joins the devices of one instrument, which may be far apart.
 *
 * @relation(TST-038, scope=function)
 */
function Group({ data }: { data: DeviceNode["data"] }) {
  const { group, instrument } = data;
  if (group === null) return null;
  return (
    <p className="group" data-colour={group % 4}>
      Part of {instrument.instrument}
      <span>{CONNECTION[instrument.connection]}</span>
    </p>
  );
}

/** Stylised oscilloscope. It only says whether the instrument is there. */
function Scope({ data }: NodeProps<DeviceNode>) {
  const { instrument, open } = data;
  const { name, info, connection } = instrument;
  const messages = [instrument.error, ...instrument.warnings].filter(Boolean);
  return (
    <article
      className="device scope"
      aria-label={name}
      onDoubleClick={(event) => {
        if (!(event.target as HTMLElement).closest("button")) open(name);
      }}
    >
      <Group data={data} />
      <header>
        <h2>{name}</h2>
        <span>{info?.model}</span>
        <button type="button" className="link nodrag" onClick={() => open(name)}>
          Details
        </button>
      </header>
      <div className="case">
        <ul aria-hidden="true">
          {INPUTS.map((terminal, i) => (
            <li key={terminal} style={{ top: INPUT_TOP + i * INPUT_STEP }}>
              {terminal}
            </li>
          ))}
        </ul>
        <div className="screen">
          <strong data-tripped={connection !== "connected"}>
            {CONNECTION[connection]}
          </strong>
          <small>
            Captures with <code>denlab capture</code>
          </small>
        </div>
      </div>
      {messages.length > 0 && (
        <p className="message" role="alert">
          {messages.join(" ")}
        </p>
      )}
      {INPUTS.map((terminal, i) => (
        <Handle
          key={terminal}
          id={terminal}
          type="source"
          position={Position.Left}
          className={terminal === "GND" ? "jack minus" : "jack signal"}
          style={{ top: INPUT_TOP + i * INPUT_STEP }}
        />
      ))}
    </article>
  );
}

const INPUT_TOP = 80;
const INPUT_STEP = 40;

/** What every device with an output has. The parts of its class are the children. */
function OutputDevice(props: {
  data: DeviceNode["data"];
  output: Output;
  jacks: typeof JACKS;
  children: [display: ReactNode, form: ReactNode];
}) {
  const { data, output, jacks } = props;
  const { instrument, open, choose } = data;
  const { name, info, state } = instrument;
  const { notes } = instrument;
  const [display, form] = props.children;
  const messages = [
    output.error,
    instrument.error &&
      `${instrument.error}${state ? "" : ". The output may still be on."}`,
    state?.tripped && `${state.tripped} has switched off the output.`,
    ...instrument.warnings,
  ].filter(Boolean);

  return (
    <article
      className="device"
      aria-label={name}
      onFocus={() => choose?.(name)}
      onPointerDown={() => choose?.(name)}
      onDoubleClick={(event) => {
        const target = event.target as HTMLElement;
        if (!target.closest("button, input")) open(name);
      }}
    >
      <Group data={data} />
      <header>
        <h2>{name}</h2>
        <span>{info?.model}</span>
        <button type="button" className="link nodrag" onClick={() => open(name)}>
          Details
        </button>
      </header>
      <div className="case">
        {display}
        {output.switchable ? (
          <div className="switch" role="group" aria-label="Output">
            <button
              type="button"
              className="nodrag"
              aria-pressed={state?.output_on === true}
              disabled={!output.canSwitchOn && !state?.output_on}
              title={
                output.entered
                  ? "Set or discard the entered values first"
                  : undefined
              }
              // Pressing the lit button again must not do anything.
              onClick={() => output.canSwitchOn && output.on()}
            >
              On
            </button>
            <button
              type="button"
              className="nodrag"
              aria-pressed={state?.output_on === false}
              onClick={output.off}
            >
              Off
            </button>
            {output.together && <small>Together with {output.together}</small>}
          </div>
        ) : (
          <p className="always">May be on, cannot be switched</p>
        )}
        {form}
        {notes.map((note) => (
          <small key={note}>{note}</small>
        ))}
      </div>
      {messages.length > 0 && (
        <p className="message" role="alert">
          {messages.join(" ")}
        </p>
      )}
      {jacks.map(({ terminal, top, kind }) => (
        <Handle
          key={terminal}
          id={terminal}
          type="source"
          position={Position.Right}
          className={`jack ${kind}`}
          style={{ top }}
        />
      ))}
    </article>
  );
}

/** What the display says about an output that has no state or has tripped. */
function Status({ instrument, normal }: { instrument: Instrument; normal: string }) {
  const { state, connection } = instrument;
  const text = state
    ? (state.tripped ?? normal)
    : connection === "connecting"
      ? "Connecting"
      : "Unknown";
  return <strong data-tripped={!state || !!state.tripped}>{text}</strong>;
}

/** Stylised power supply with its basic functions. */
function Device({ data }: NodeProps<DeviceNode>) {
  const { instrument } = data;
  const { state } = instrument;
  const supply = useSupply(instrument);
  const normal = [state?.regulation, direction(instrument)?.toLowerCase(), limitLamp(instrument)?.toLowerCase()].filter(Boolean).join(", ");
  return (
    <OutputDevice data={data} output={supply} jacks={JACKS}>
      <div className="lcd">
        <p>
          <span data-testid="volt">{show(state?.volt, 3)}</span> V
        </p>
        <p>
          <span data-testid="ampere">{show(state?.ampere, 3)}</span> A
        </p>
        <Status instrument={instrument} normal={normal} />
      </div>
      <form className="nodrag" onSubmit={supply.set}>
        <Field
          label="Voltage"
          unit="V"
          entry={supply.volt}
          current={state?.set_volt}
          invalid={supply.voltInvalid}
          fixed={supply.voltFixed}
          hint={supply.voltHint}
          onChange={supply.enterVolt}
        />
        <Field
          label="Current"
          unit="A"
          entry={supply.ampere}
          current={state?.set_ampere}
          invalid={supply.ampereInvalid}
          fixed={supply.ampereFixed}
          hint={supply.ampereHint}
          onChange={supply.enterAmpere}
        />
        <button disabled={supply.busy || !supply.entered || !state || !supply.valid}>
          Set
        </button>
      </form>
    </OutputDevice>
  );
}

/**
 * Stylised function generator with its basic functions. The others are in the
 * details.
 *
 * @relation(INS-031, TST-037, TST-038, scope=function)
 */
function Generator({ data }: NodeProps<DeviceNode>) {
  const { instrument } = data;
  const generator = useGenerator(instrument);
  const { signal } = generator;
  const error =
    generator.error ??
    (generator.needsFile
      ? "A change needs the file with the own waveform again. Choose it in the details."
      : null);
  return (
    <OutputDevice data={data} output={{ ...generator, error }} jacks={SIGNAL_JACKS}>
      <div className="lcd signal-lcd">
        <Curve signal={signal} samples={generator.waveform} />
        <Status
          instrument={instrument}
          normal={signal ? describe(signal) : "Unknown signal"}
        />
      </div>
      <form className="nodrag" onSubmit={generator.set}>
        <SignalFields generator={generator} />
        <button disabled={!generator.canSet}>Set</button>
      </form>
    </OutputDevice>
  );
}

/** Stylised circuit board. */
function Dut({ data }: NodeProps<DutNode>) {
  // Whether current flows depends on the whole circuit, so it only tells what
  // the outputs do.
  const on = data.supplies.some((supply) => supply.state?.output_on);
  const unknown = data.supplies.some((supply) => !supply.state);
  return (
    <article
      className={data.taps.length > 0 ? "dut tapped" : "dut"}
      aria-label="Device under test"
    >
      <h2>{data.name}</h2>
      <div className="chip" aria-hidden="true" />
      <ul>
        {data.supplies.map(({ name, state }) => (
          <li key={name}>
            {name}:{" "}
            {!state
              ? "unknown"
              : state.output_on
                ? state.signal
                  ? describeBriefly(state.signal)
                  : `${show(state.volt, 2)} V, ${data.planned ? "up to " : ""}${show(state.ampere, 3)} A`
                : "off"}
          </li>
        ))}
      </ul>
      <p className="led" data-on={on}>
        {on ? "Output on" : unknown ? "Unknown" : "Outputs off"}
      </p>
      {data.pads.map(({ terminal, top }) => (
        <div key={terminal}>
          <span className="pad" style={{ top }}>
            {terminal}
          </span>
          <Handle
            id={terminal}
            type="source"
            position={Position.Left}
            className="gold"
            style={{ top }}
          />
        </div>
      ))}
      {data.taps.map(({ terminal, top }) => (
        <div key={terminal}>
          <span className="pad right" style={{ top }}>
            {terminal}
          </span>
          <Handle
            id={`right ${terminal}`}
            type="source"
            position={Position.Right}
            className="gold"
            style={{ top }}
          />
        </div>
      ))}
    </article>
  );
}

/** Stylised test adapter. It passes every net on to the device under test. */
function Adapter({ data }: NodeProps<AdapterNode>) {
  return (
    <article className="adapter" aria-label="Test adapter">
      <h2>{data.name}</h2>
      {data.pads.map(({ id, terminal, top }) => (
        <div key={id}>
          <span className="pad" style={{ top }}>
            {terminal}
          </span>
          <Handle
            id={`in ${id}`}
            type="source"
            position={data.side === "left" ? Position.Left : Position.Right}
            className="gold"
            style={{ top }}
          />
          <Handle
            id={`out ${id}`}
            type="source"
            position={data.side === "left" ? Position.Right : Position.Left}
            className="gold"
            style={{ top }}
          />
        </div>
      ))}
    </article>
  );
}

/** Cable that does not use the boards in between and runs below them. */
function Around(props: EdgeProps<AroundEdge>) {
  const { sourceX, sourceY, targetX, targetY, data } = props;
  const { left, right, y } = data!;
  const bend = 100;
  // From the left to the right, or the other way round.
  const [near, far, way] = sourceX < targetX ? [left, right, bend] : [right, left, -bend];
  return (
    <BaseEdge
      id={props.id}
      path={
        `M ${sourceX},${sourceY} ` +
        `C ${sourceX + way},${sourceY} ${near - way},${y} ${near},${y} ` +
        `L ${far},${y} ` +
        `C ${far + way},${y} ${targetX - way},${targetY} ${targetX},${targetY}`
      }
    />
  );
}

const NODE_TYPES = { device: Device, generator: Generator, scope: Scope, adapter: Adapter, dut: Dut };
const EDGE_TYPES = { around: Around };
