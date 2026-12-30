import { Panel } from "./Panel";
import { ScopePanel } from "./ScopePanel";
import type { Instrument } from "./service";
import { SignalPanel } from "./SignalPanel";

const PANELS = {
  PowerSupply: Panel,
  SourceMeasureUnit: Panel,
  Oscilloscope: ScopePanel,
  FunctionGenerator: SignalPanel,
};

/** The panel for the class of the instrument. */
export function AnyPanel({ instrument }: { instrument: Instrument }) {
  const ClassPanel = PANELS[instrument.class];
  return <ClassPanel instrument={instrument} />;
}
