# Driver protocol

> 🇩🇪 Deutsche Fassung: [driver-protocol_de.md](driver-protocol_de.md)

A driver is a program of its own, in any language. The service starts it, and
both exchange Protobuf messages over ZeroMQ. The messages are defined and
explained in
[`driver.proto`](../proto/denlab/driver/v1/driver.proto). The protocol is not
stable yet.

> [!WARNING]
> A driver runs with the rights of the service. Only enter commands in the
> setup that you trust. The service does not accept programs over the network.

## Start

The setup names the command of the driver. Relative paths start at the folder
of the setup file.

```yaml
instruments:
  supply:
    class: PowerSupply
    driver: [python3, my_driver.py]
```

The service adds one more argument:

- `run`: connect to the service and work until `Stop`.
- `switch-off`: the switch-off function. Open the connection to the instrument,
  switch off all its outputs, read them back and end, with exit code 0 only if
  all are off. This must work without the service, and also after the driver
  itself was ended in the middle of its work. It is the last resort, so try
  again for about 2 seconds if it fails. The service ends it after 5 seconds.
- `check`: only if the driver sets `checks_values` in `Hello`, which is
  recommended. It says whether set values are valid, for example while somebody
  edits a test. Read a list such as `[{"volt": 12.0, "ampere": 1.0}]` from the
  standard input, where values that are not set are missing. Write a list with a
  reason in English for every entry that is not valid, and `null` for the others,
  as JSON to the standard output. Do not open the connection to the instrument:
  it may be missing or in use. The service waits 5 seconds.

| Variable | Content |
| --- | --- |
| `DENLAB_DRIVER_ENDPOINT` | ZeroMQ address of the service (only for `run`) |
| `DENLAB_DRIVER_TOKEN` | secret by which the service recognises the driver; it must be the identity of the DEALER socket (only for `run`) |
| `DENLAB_DRIVER_CONFIG` | JSON with `name` and `class` of the instrument (or `functions`, a list with `name` and `class` of those that the setup uses), `state_dir` for files of the driver, `connection` and `simulation` as in the setup, `outputs` with the names of the outputs that the setup uses, if it names any |

## Course

1. The driver sends `Hello`. The service answers `Welcome`, or `Reject` if the
   version of the protocol or the class does not fit.
2. The driver connects to its instrument **without changing anything** and
   answers `Connected` or `Failed`.
3. The service reads the instrument about 10 times per second. The driver
   answers every request, within 1 second. Otherwise it counts as failed.

The class `Oscilloscope` only gets `Read`, which asks whether the instrument still
answers, and `Capture`. A capture may take 6 seconds longer than the time to wait
for the trigger and 10 divisions. A capture of a test must begin within 0.2
seconds, so `Read` should be clearly faster than that. A driver that hangs during a capture is only noticed after that. An oscilloscope has no output: the rules about switching off do
not apply, and the service does not start `switch-off`.

## Rules for every driver

- **Sign of life:** if no message arrives for the time in `Welcome`, the driver
  switches off all its outputs by itself and ends. This has to work while the
  instrument does not answer, so watch it in a thread of its own.
- **Switching off has priority** over all requests that are still waiting, and
  must be confirmed within 200 ms. Otherwise the service ends the driver and
  starts `switch-off`.
- **Read back set values.** Before switching on, compare them with the values
  in `SwitchOn`, and do not switch on if they differ.
- **State the ratings** of the instrument if you know them: those of the model in
  `Hello`, and in `Connected` those values in which the actual instrument
  differs. The service then rejects set values outside of them, also while somebody edits a
  test without the instrument.
- **State what DenLab cannot do** with an output, in the same ratings: `volts` if
  only certain voltages are possible, `fixed_volt` and `fixed_ampere` for what
  cannot be set, `unmeasured_volt` and `unmeasured_ampere` for what is not
  measured. Unknown values in the state are "not a number". The service does not
  send `Set` for a fixed value. In `SwitchOn`, it can be "not a number": then do
  not compare it. If the
  current is fixed, also state whether the instrument has OCP (`has_ocp`) and OPP
  (`has_opp`): otherwise its highest current and power must be within the limits.
- **OVP, OCP and OPP** are set when switching on, not when connecting.
- **Lost connection:** answer `Failed` with `connection_lost`. The service then
  switches off the other outputs too.

## Several outputs

The outputs of an instrument can have names. The driver then

- sends version 2 of the protocol in `Hello` and all outputs with their ratings,
  also those that the setup does not use. The service rejects the driver if the
  setup names another output or none at all.
- answers every request with `PowerSupplyStates`, which contains all outputs.
- finds the name in `output` of `Set`, `SwitchOn`, `SwitchOff` and `Simulate`,
  and as `"output": "ch1"` in the list for `check`.
- switches off **all** outputs of the instrument, also those that the setup does
  not use, if `output` is empty in `SwitchOff`, without a sign of life and in the
  function `switch-off`. If one of them fails, it still tries the others.
- lets `SwitchOff` for one output only replace waiting `Set` and `SwitchOn` for
  the same output.

A driver for an instrument with one output leaves all this out and sends version
1, so it also works with an older service.

## All outputs together

If the instrument cannot deliver the highest power at all outputs at the same time,
state its highest total power in `instrument.max_watt` of `Hello`, and
`limits_power` if it keeps this power by itself. DenLab otherwise rejects set
values and switching on above it. Also state the terminals of different outputs
that are connected inside the instrument in `connected`, such as `ch1.-` and
`ch2.-`. DenLab warns if the setup has them in different nets. `Connected` can
state other values for the actual instrument.

## Outputs that cannot be switched

If an output cannot be switched remotely, state `unswitchable` in its ratings, in
`Hello` already, and send version 3 of the protocol, also if the outputs have no
names. The driver then leaves this output out when it switches off, also in the
function `switch-off`, and does not count it as an output that is still on.

## Outputs that are switched off

State in `when_off` of the ratings what an output of a power supply does while it is
switched off: `WHEN_OFF_DISCONNECTED`, `WHEN_OFF_ZERO_VOLT` if it holds 0 V, which
short-circuits a connected battery, or `WHEN_OFF_OTHER`. Unless it is disconnected,
DenLab shows it, also after `denlab all-off`. If you do not know it, leave it out:
DenLab then shows that the output may not be disconnected.

If the instrument measures while the output is off, report these values. If the
output must not be switched on while a voltage from outside is applied to it, state
`no_external_voltage`. DenLab then refuses to switch on above 0.1 V, or if the
voltage is missing. A capacitor that is still charged counts too. If the instrument
does not measure the voltage at the terminals while the output is off, for example
because its relay is open, state `unmeasured_when_off`. DenLab then only shows the
restriction. An output that holds 0 V never sees such a voltage, so check the current
in the driver.

## Outputs that only switch together

If the instrument can only switch several outputs together, the ratings of each of
them name all others in `switched_with`, in `Hello` already, and the driver sends
version 4 of the protocol. `SwitchOn` then contains the others in `together`: the
driver sets the thresholds of all, compares the set values of all and then
switches once. `SwitchOff` for one of them switches off all, and it also replaces
a waiting `SwitchOn` that has this output in `together`.

## Source measure units

The class `SourceMeasureUnit` is for a power supply whose outputs can have a negative
voltage, absorb power or both. All rules for a power supply apply. In addition:

- A voltage is positive if `+` has the higher potential, a current if it flows out
  of `+`. The driver converts the values if the instrument does it differently.
- In the ratings, `min_volt` can be negative. `max_ampere_in` and `max_watt_in` are
  the highest current into `+` and the highest power that it can absorb. The service
  rejects a driver of another class that states one of them. The set current must
  be within both ratings. `max_watt_in` is only shown so far.
- State whether the instrument has OPP (`has_opp`). While an output absorbs power, a
  source determines its voltage. Without OPP, the service therefore checks the power
  with the voltage limit instead of the set voltage.
- The set current has no sign and applies to both directions. If the instrument has
  separate values for them, the driver sets both.
- `SwitchOn` also contains `ovp_negative_volt`, without the sign, and `ocp_in_ampere`
  for the current into `+`. The driver sets them as far as the instrument has them.
  With 0 V, no negative voltage may appear.
- State `has_uvp` if the instrument itself can switch off below a voltage while the
  output absorbs power, such as at the end of discharging. `SwitchOn` then contains this
  voltage in `uvp_volt`, without the sign, if the setup states one. The driver must set
  it. Do not state `has_uvp` if this only works while the driver is connected.
- State `holds_current` if the output can hold a set current and the instrument has
  separate limits for positive and negative voltages then. `Set` can then contain `held`
  instead of `volt` and `ampere`: a current with a sign, a highest and a lowest voltage.
  The driver sets all three and reports them in `held` as read back, also while the
  output is off. `set_volt` and `set_ampere` are then "not a number". A `Set` without
  `held` changes back to a set voltage. The driver refuses such a change while the output
  is on. `SwitchOn` contains `held` with the checked values, which the driver compares.
- The instrument must measure voltage and current. If it does not, the
  service refuses to switch on. If a value is missing or cannot be read for 1 s, it
  switches off, because a source could be discharged unnoticed.
- State `WHEN_OFF_DISCONNECTED` if it is true. Otherwise, the service refuses to
  switch on with a battery.

## Function generators

The class `FunctionGenerator` gets the same requests as `PowerSupply`, with
`Generate` instead of `Set`. The rules about switching off and the sign of life
apply too. The driver

- states what its outputs can do in `signals` of the ratings, at least the
  impedance `output_ohm`. Without it, the setup cannot state a load.
- **converts all voltages to those at the terminals without a load.** An instrument
  that is set to a load of 50 Ohm generates twice the voltage that it shows.
- answers every request with the signal that it has read from the instrument, also
  while the output is off. It reports a signal that the protocol does not know, such
  as noise, with `SHAPE_UNSPECIFIED`.
- rounds a value to the nearest step of the instrument, and refuses one that is
  outside of its range or a shape that it does not have.
- chooses the order of its commands so that, while the output is on, **no value on
  the way is outside of the old and the new signal**. For example, it lowers the
  amplitude first and then raises the offset.
- answers `Generate` within 1 second, also with many samples.
- compares the signal with the one in `SwitchOn` before switching on. If the
  instrument has a protection against a voltage that is too high, `ovp_volt` is the
  highest value for both polarities.

In Rust, the trait `PowerSupplies` has the method `generate` for this. The library for
Python does not support this class yet.

## Several functions

An instrument can have several functions, such as a power supply and an
oscilloscope in one case. The driver then

- sends version 5 of the protocol and in `functions` of `Hello` all functions with
  their name and class, also those that the setup does not use. `instrument_class`
  stays empty. The service rejects the driver if the setup names none, another one
  or another class.
- names every output after its function: `supply` if the function has only one,
  otherwise `supply.ch1` and so on. This name is in `outputs` of `Hello` and
  wherever a message or `check` names an output, also in `outputs` of
  `DENLAB_DRIVER_CONFIG`.
- answers `Read` and all requests for an output with `PowerSupplyStates` for the
  outputs of all functions. The list is empty if there are none.
- finds the name of the oscilloscope in `function` of `Capture`.
- **answers all other requests while it waits for a trigger**, as fast as always.
  If the instrument cannot switch off meanwhile, the driver aborts the capture and
  answers it with `Failed`.
- names in `connected` also the terminals of the oscilloscope, such as `scope.GND`
  if this is connected to `supply.-`.
- answers a request that is not possible because of another function with `Failed`
  and the reason.
- names in `trigger_connections` of `Hello` which output can start another output or
  a capture inside the instrument, with the delay and its variation, if they are
  known. DenLab only uses this in simulations so far, to say which trigger a test
  would have.

If the driver switches off all outputs, this applies to all functions. In Rust, the
library has the trait `Combined` for this. The library for Python does not support
several functions yet.

## Coupled outputs

Some instruments can connect their outputs in series or in parallel, or let one
output follow another one (tracking). A set value then also changes the other
output, whose limits nobody has checked. State in `coupling` of `Hello` whether
the driver notices that:

- `COUPLING_DETECTED`: every answer names the coupled outputs in `coupled_with`,
  also while they are off. Directly before `Set` and `SwitchOn`, the driver reads
  this from the instrument and answers with `Failed` if the output is coupled. It
  still switches off coupled outputs.
- `COUPLING_IMPOSSIBLE`: the instrument cannot couple its outputs.
- Otherwise, DenLab shows a warning for every output, already before anything is
  switched on.

Two libraries do most of this. [Templates](../drivers/templates/README.md) show how
to write a driver with them:

- Python: [`drivers/python`](../drivers/python/README.md), with the driver for
  the FNIRSI DPS-150 as example
- Rust: [`core/src/driver.rs`](../core/src/driver.rs), with
  [`core/src/mock.rs`](../core/src/mock.rs) as example. For an oscilloscope, see
  [`drivers/hantek-6254bc`](../drivers/hantek-6254bc/README.md)

## Simulate errors

The driver `simulated` stores its instrument in `simulated/NAME.json` in the
state folder, or every output in `simulated/NAME.OUTPUT.json`. While `simulated/NAME.fault` exists next to it, the instrument
fails: `hang`, `lost`, `crash`, `ignore-set`, `trip` or, for an oscilloscope,
`lost-capture` or `crash-capture` as content of the file.
