# Command line and service

> 🇩🇪 Deutsche Fassung: [cli_de.md](cli_de.md)

`denlab` is one program: it is the command line and, with `denlab serve`, the
service with the [web UI](#web-ui). Only the service talks to the instruments. A
command that needs it starts it in the background.

> [!WARNING]
> "All Outputs Off" is **no emergency stop**. It needs a working computer,
> connection and instrument and does not replace protection in hardware. Where
> people are at risk, separate hardware must switch off.

## Try it without an instrument

```sh
export DENLAB_SETUP=examples/simulated.yaml
denlab set supply --voltage "5 V" --current "1 A"
denlab on supply
denlab measure supply --json
denlab all-off
denlab stop
```

## Commands

| Command | Effect |
| --- | --- |
| `denlab status [NAME]` | shows the state of all instruments or of one |
| `denlab measure NAME` | measures voltage and current now |
| `denlab set NAME --voltage "5 V" --current "100 mA"` | sets one or both values |
| `denlab hold NAME --current "1 A" --highest-voltage "5 V"` | sets a current instead of a voltage, only for a [source measure unit](#source-measure-unit-in-the-setup) |
| `denlab generate NAME --frequency "1 kHz" --amplitude "2 V"` | sets the signal of a [function generator](#function-generator) |
| `denlab on NAME`, `denlab off NAME` | switches the output |
| `denlab all-off` | switches off all outputs of all instruments in the setup |
| `denlab capture NAME --channel 1 --time "500 us"` | [captures signals](#oscilloscope) with an oscilloscope |
| `denlab release NAME` | unlocks the controls on the instrument |
| `denlab record start`, `denlab record stop` | starts and ends a [recording](#recordings) of all instruments |
| `denlab record list` | shows all recordings |
| `denlab record export [ID] -o FILE` | writes a recording as CSV or JSON, the newest one without `ID` |
| `denlab test from-recording [ID] -o FILE` | makes a [test](#test-file) of a recording |
| `denlab test check FILE` | checks a test file with the setup |
| `denlab test run FILE` | [runs a test](#running-a-test) and waits for its end, with `--real` also on real instruments |
| `denlab test stop` | stops the running test and switches off its outputs |
| `denlab test schema` | shows the JSON Schema of the test file |
| `denlab check` | checks the setup file |
| `denlab schema` | shows the JSON Schema of the setup file |
| `denlab serve` | runs the service in this terminal, with `--no-web` without web UI |
| `denlab stop` | switches off all outputs and stops the service |

For an instrument with [several outputs](#several-outputs), `NAME` is one of
them, such as `supply.ch1`. `status`, `measure`, `off` and `release` also accept
the instrument. For one with [several functions](#several-functions), it is a name
such as `combo.scope` or `combo.supply.ch1`.

| Option | Variable | Meaning |
| --- | --- | --- |
| `--json` | | result as JSON |
| `--setup FILE` | `DENLAB_SETUP` | setup file, otherwise `denlab.yaml` in the current folder |
| `--port PORT` | `DENLAB_PORT` | port of the service on this computer, otherwise 7370 |
| | `DENLAB_STATE_DIR` | folder for recordings, the log of the service and files of the drivers |

## Web UI

While the service is running, it offers the web UI at <http://localhost:7370>
on this computer. **Test bench** shows the device under test, the instruments
and their connections with live values: power supplies and function generators on
the left, oscilloscopes on the right. The instruments can be operated there, a
double click opens all settings. **Panels** shows a panel for every instrument:

![Test bench in the web UI with two simulated power supplies and the device under test](images/test-bench.png)

- It shows measurements, CV or CC, a protection that has tripped, and warnings.
  They follow the instrument without reloading, also when the command line or
  someone else has changed something.
- Set values can be entered as `5`, `3,3 V` or `100 mA` and apply with **Set**
  or Enter. **On** is only possible when no entered value is waiting.
- **Off** and **All Outputs Off** are always possible, also while another
  command is still running.
- Without a connection to the service, the panels disappear, because the state
  of the outputs is unknown. They come back by themselves.

- **Record** starts a [recording](#recordings), **Recordings** lists all of them
  with downloads as CSV and JSON.

### Editing a test

**Tests** lists the [tests](#test-file) in the folder `tests` next to the setup
file. **New test** starts an empty one, and **Make test** under **Recordings**
makes one of a recording. A test opens as a test bench with a timeline:

![Editor for tests with the test bench and one timeline for all instruments](images/timeline.png)

- **Nothing is set on an instrument** while a test is edited.
- The bench shows the settings at the selected time. Move it with the slider, the
  field **Time**, the marks or the arrows, which go to the next event.
- A change on an instrument becomes an event at this time. The timeline shows
  the events there, and deletes them.
- **Linear ramp** changes the values evenly from the last event to this one. For
  a ramp from 12 V at 10 s to 24 V at 20 s, set 12 V at 10 s (or use **Hold
  values**), then 24 V at 20 s, and choose **Linear ramp** there.
- A double click on an instrument shows all its events in this step. There you
  also enter the **expected values** and the **model** of the device under test
  at this instrument, see [test file](#test-file). DenLab fills in neither of
  them from the settings. With a model, you can also add others, such as one with
  a fault, and state whether the step must pass or fail with it.

  ![Expected values and the model of the device under test in the editor](images/expected-values.png)

- **Add wait point** is there too. The step waits at the selected time until a
  measured value is within its limits. The timeline shows wait points as yellow
  bars.

  ![Wait point in the editor](images/wait-point.png)

- The timeline shows [captures](#waveforms-and-captures) of an oscilloscope as
  green dots, and a double click on it shows what they expect. They and models of
  an amplifier can only be added and changed in the file. The editor shows and
  keeps them, and can delete them.

  ![Capture of an oscilloscope in the editor](images/capture-in-test.png)

- **Starts** in the details of a supply or generator says whether its signal starts
  [together with another one](#triggers-between-instruments). If you move that one,
  it moves too. Above the test bench, the editor says which trigger there is.

  ![Start of a signal in the editor](images/trigger-in-test.png)

- DenLab checks the test against the setup and its limits after every change and
  says why it cannot run. The drivers also check whether
  their instruments accept the values, without setting them and also if the
  instrument is not connected. The editor names the instruments whose drivers
  cannot do that.
- **Save** writes the file, also if the test cannot run yet. Comments in the file
  are lost. If somebody else has changed the file, save under another name.
- **Run** starts the test as it is shown, also if it is not saved, and changes to
  the test bench with the live values. With real instruments, DenLab asks before
  every run.

While a test is running, also one from the command line, every view shows it with
**Stop test**. Its result stays until it is closed:

![Result of a test in a simulation above the test bench](images/test-result.png)

## Oscilloscope

An instrument of the class `Oscilloscope` captures signals:

```sh
denlab capture scope --channel 1 --channel "2=500 mV" --time "500 us" --trigger "1.5 V" -o capture.csv
```

- `--channel` can be stated several times. The scale is the voltage per
  division, 1 V if not stated. `--time` is the time per division. The driver
  rejects values that the instrument does not have.
- With `--trigger`, the capture starts when the signal crosses this level on the
  rising edge, or on the falling one with `--falling`. `--trigger-channel`
  chooses another channel than the first one. Without a trigger within 2 s, or
  within `--timeout` up to 10 s, the command fails.
- `-o` writes all samples as CSV, or as JSON if the name ends with `.json`. In
  CSV, the time counts from the trigger. An existing file is not overwritten.
- If a signal is outside the range, there is a warning, and `clipped` in JSON.
- The voltages are those at the input of the oscilloscope. With a 10:1 probe,
  multiply them by 10.

A capture changes no output and is also possible while a test is running, unless
the test uses the oscilloscope for its own [captures](#waveforms-and-captures).
It is not part of a [recording](#recordings) yet, and the web UI only shows whether the
oscilloscope is connected.

## Function generator

An instrument of the class `FunctionGenerator` generates waveforms:

```sh
denlab generate generator --shape square --frequency "1 kHz" --amplitude "2 V" --offset "500 mV"
denlab on generator
```

- `--shape` is `sine`, `square`, `triangle` or `ramp`, and `sine` if not stated.
- `--amplitude` is the **peak value**: this signal goes from -1.5 V to 2.5 V.
- `--samples FILE` generates an own waveform instead of a shape. The file has one
  number between -1 and 1 per line for one period, up to 100,000 of them. The
  amplitude scales them.
- `--periods 5` generates five periods after switching on. The output then stays
  on. Without it, the signal is continuous.
- Every command sets the whole signal, also while the output is on. What is not
  stated has its default value, not the last one.
- The driver rejects values that are outside of the range of the instrument.

**All voltages are those without a load**, unless the [setup](#function-generator-in-the-setup)
states the load. Many generators show the voltage with a load of 50 Ohm instead:
without this load, it is twice as high.

![Test bench with a function generator, a power supply, an amplifier and an oscilloscope](images/function-generator.png)

The panel in the web UI has all settings, also the file with an own waveform. The
test bench shows frequency and amplitude. DenLab shows the signal that is set on
the instrument. It does not measure it.

A [recording](#recordings) contains the signal, but a test that DenLab makes of
it does not. [Tests](#waveforms-and-captures) can use a function generator.

## Recordings

```sh
denlab record start
denlab on supply
denlab off supply
denlab record stop
denlab record export -o test.csv
```

A recording contains every measurement of all instruments, about 10 per second
each, and what was done with them, no matter whether on the command line or in
the web UI. There is one at a time. Stopping the service switches off all
outputs and then ends the recording.

- **CSV** is a table of the measurements: time in UTC, seconds since the start,
  instrument, whether the output is on, measured values and set values with the
  unit in the name of the column, CV or CC, and a protection that has tripped. For a function generator, it has
  the signal instead of voltage and current.
- **JSON** also contains the events, such as `set`, `on`, `off` or
  `disconnected`, with time, set values and the `result`: `ok`, `failed` with
  the reason, or `unknown` if the recording ended first. The units are in `units`, and the setup file and the
  instruments are included.
- `sha256` of the setup file is the version of the setup. In CSV it is in every
  row.

![Recordings in the web UI with downloads as CSV and JSON](images/recordings.png)

`export` does not overwrite a file. Without `-o` it writes to the terminal, and
without `--format` it writes CSV, or JSON if the name of the file ends with
`.json`.

The service writes each measurement at once, so a recording can also be read
while it is running or after the service was ended by force. If the computer
fails, about the last second can be missing. The files are in
the folder that `denlab record list` shows. One hour takes about 10 MB for each
instrument. Only your user account can read them. DenLab does not delete recordings, but you can delete the files.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | carried out, for a set value or a switch: confirmed by the instrument |
| 1 | other error |
| 2 | wrong call, value without a unit or unknown instrument |
| 3 | the setup file or the test file is missing or not valid |
| 4 | rejected by DenLab, for example because of a limit |
| 5 | not carried out by the instrument, or its state is unknown |
| 6 | the service does not start, does not answer or runs with another setup |
| 7 | a test has run, but a measured value was not as expected |

After `denlab off`, `all-off` and `stop`, code 0 also means that the
switch-off function of a driver was used because the driver did not respond or
did not confirm that the output is off. The answer names the reason.

## Setup file

The setup is YAML or JSON.
[`schema/setup.schema.json`](../schema/setup.schema.json) describes it, and
editors can use this schema.

```yaml
instruments:
  supply:
    class: PowerSupply
    driver: simulated
    limits:
      voltage: 12 V   # 60 V if not stated
      current: 1 A    # no limit if not stated
      power: 10 W     # no limit if not stated
    simulation:       # only for the driver "simulated"
      load: 10 Ohm
      ratings:        # what the instrument can do, unknown if not stated
        voltage: 30 V
        current: 5 A
        power: 100 W
```

All other parts are optional. They describe what is connected, and the web UI
draws it:

```yaml
station:            # the place with the instruments
  name: Bench 2
adapter:            # test adapter, such as a needle bed or a cable harness
  name: Needle bed revision B
dut:
  name: Relay board
connections:        # nets by name, each joins two or more terminals
  supply: [supply.+, adapter.X1, adapter.P7, dut.VIN]
  ground: [supply.-, dut.GND]
```

A power supply has the terminals `+` and `-`, a function generator `OUT` and `GND`,
an oscilloscope `CH1` to `CH4` and `GND`. The names of the terminals of the
test adapter and of the device under test are free. The test adapter only passes
signals on: its terminals in a net are joined. A terminal belongs to one net
only.

![Test bench with a needle bed between two power supplies and the device under test](images/test-adapter.png)

#### Several outputs

If an instrument has several outputs, the setup names those that it uses.
Every one has its own limits and terminals:

```yaml
instruments:
  supply:
    class: PowerSupply
    driver: simulated
    outputs:            # instead of limits
      ch1: {limits: {voltage: 12 V}}
      ch2: {limits: {voltage: 5 V, current: 1 A}}
    simulation:         # only for the driver "simulated"
      outputs:          # all outputs of the instrument, otherwise those above
        ch1: {load: 10 Ohm}
        ch2: {ratings: {voltage: 6 V}}
        ch3: {}
connections:
  vin: [supply.ch1.+, dut.VIN]
  logic: [supply.ch2.+, dut.VDD]
  ground: [supply.ch1.-, supply.ch2.-, dut.GND]
```

![Test bench with two outputs of one power supply; a third one is on that the setup does not name](images/several-outputs.png)

The driver determines the names. If the setup does not fit, the state of the
instrument shows the names that are possible. In commands, tests and recordings,
and in the web UI, an output is called `supply.ch1`.

Some outputs have a fixed voltage or only certain ones, and some are not
measured. The driver states this. DenLab then rejects every other voltage, also
in a test, and shows the measurements as unknown. A test must state the fixed
values, so it cannot use an output that does not tell its selected voltage. DenLab does not switch on an output that can exceed its limit: if a
switch on the instrument selects the voltage and the instrument does not tell
which one, the highest one counts. A fixed current must be within the limit,
unless the instrument has OCP. An unknown one counts as above the limit. The same
applies to the power. The simulation can do this too:

```yaml
    simulation:
      outputs:
        logic:
          ratings:
            voltages: [3.3 V, 5 V]    # only these, instead of voltage
            current: 3 A
            fixed_voltage: true       # selected on the instrument
            fixed_current: true       # always limited to 3 A
            not_measured: true
            without_thresholds: true  # neither OCP nor OPP
```

![Test bench with a power supply that has an adjustable output, a fixed one that is not measured, and one with two possible voltages](images/fixed-voltage.png)

An output that DenLab cannot switch may always be on, and DenLab shows it like
that. It cannot be used in a test. `denlab all-off` and `denlab stop` list it
separately (`not_switchable` in JSON), and the exit code is only about the other
outputs. If its fixed values can exceed its limits, there is a warning as long as
the setup is loaded. Provide a switch in hardware for it. In the simulation, it
is `not_switchable: true` in the ratings.

![Test bench after switching off all outputs; DenLab cannot switch one of them](images/not-switchable.png)

Some outputs are not disconnected while they are off, but hold 0 V, for example. A
connected battery is then short-circuited. `denlab status`, the web UI and `denlab
all-off` (`not_disconnected` in JSON) show this, also if the driver does not know it.
In the simulation, it is `when_off: zero_volt` in the ratings. Otherwise, a simulated output that is off
measures the voltage of its `source`. With
`no_external_voltage: true`, DenLab does not switch on an output that already measures
a voltage from outside.

Some instruments can only switch several outputs together. DenLab shows which ones
these are, and `on` and `off` for one of them apply to all. It only switches them
on if the setup names all of them and the set values of all are within their
limits. If one does not stay on, `on` switches all of them off again. A test that
switches on one of them must use all of them and switch them at the same times; it
sets the values of all before it switches them on. In the simulation, the ratings
of each one name the others, such as `switched_with: [ch2]`.

![Test bench with two outputs that only switch together](images/switch-together.png)

If the driver states a highest power for all outputs together, DenLab adds up the
highest power that the set values of all outputs allow that are on, also of those
that the setup does not name. It rejects `on`, `set` and a test above it. There is
also a warning if terminals that are connected inside the instrument are in
different nets of the setup. In the simulation:

```yaml
    simulation:
      total_power: 100 W
      connected_terminals: [[ch1.-, ch2.-]]
      outputs: {ch1: {}, ch2: {}}
```

Outputs can also be coupled on the instrument itself: in series, in parallel or by
tracking. A set value for one then changes another one, too. DenLab neither sets
nor switches on such outputs, and warns if they become coupled while one of them
is on. Switching off always works. If a driver cannot tell whether outputs are
coupled, there is a warning; check it on the instrument then. In the simulation,
write `"coupled_with":["ch2"]` into the file of an output, see
[driver protocol](driver-protocol.md#simulate-errors).

![Test bench with two outputs that were coupled while one of them is on](images/coupled.png)

DenLab does not set an output that the setup does not name and does not switch
it on. If it is on, there is a warning. `denlab off supply.ch1` switches off one
output. `denlab off supply` and `denlab all-off` switch off all outputs of the
instrument, also those that the setup does not name. The same happens in
[every case of doubt](#what-the-service-does-by-itself), for example when a test
is aborted or the driver does not confirm that a single output is off.
`release` always unlocks the controls of the whole instrument.

#### Several functions

Some instruments are several ones in one case, for example a power supply and an
oscilloscope. The setup names the functions that it uses, each with its class and
its own limits, outputs and terminals:

```yaml
instruments:
  combo:                      # one instrument, one driver, one connection
    driver: simulated
    functions:                # instead of class, limits and outputs
      supply:
        class: PowerSupply
        outputs:
          ch1: {limits: {voltage: 12 V, current: 1 A}}
          ch2: {limits: {voltage: 5 V, current: 1 A}}
      scope:
        class: Oscilloscope
    simulation:               # only for the driver "simulated"
      functions:              # all functions of the instrument, otherwise those above
        supply: {class: PowerSupply, outputs: {ch1: {load: 10 Ohm}, ch2: {}}}
        scope: {class: Oscilloscope}
connections:
  vin: [combo.supply.ch1.+, dut.VIN]
  logic: [combo.supply.ch2.+, combo.scope.CH2, dut.VDD]
  output: [combo.scope.CH1, dut.OUT]
  ground: [combo.supply.ch1.-, combo.supply.ch2.-, combo.scope.GND, dut.GND]
```

![Test bench with a combined instrument: its power supply on the left, its oscilloscope on the right](images/several-functions.png)

Every function works like an instrument of its class and is called, for example,
`combo.scope`. They share the driver and the connection: if it is lost, this
applies to all of them. `denlab off combo.supply` switches off one function,
`denlab off combo` and [every case of doubt](#what-the-service-does-by-itself) all
outputs of the instrument, also those of a function that the setup does not name.

While the oscilloscope waits for a trigger, the other functions can be operated and
switched off. The driver determines the names and classes. If the setup does not
fit, the state of the instrument shows which ones are possible. DenLab does not
operate a function that the setup does not name.

The highest power of all outputs together applies to all functions. The names in
`connected_terminals` and `coupled_with` then begin with the function, such as
`connected_terminals: [[supply.ch1.-, scope.GND]]`.

[`examples/combined.yaml`](../examples/combined.yaml) is a setup to try.

#### Oscilloscope in the setup

An oscilloscope has no output, so it cannot have limits. The simulated one sees
a square wave of 0 V to 2 V, with 1 kHz on channel 1, 2 kHz on channel 2 and so
on:

```yaml
instruments:
  scope:
    class: Oscilloscope
    driver: simulated   # or a command, see drivers/hantek-6254bc
```

#### Function generator in the setup

```yaml
instruments:
  generator:
    class: FunctionGenerator
    driver: simulated
    limits: {voltage: 5 V}  # 42 V if not stated
    load: 50 Ohm            # what is connected, if it is known
    simulation:             # only for the driver "simulated"
      ratings: {voltage: 20 V, frequency: 25 MHz, output_impedance: 50 Ohm}
```

- The voltage limit applies to **the highest and the lowest value of the signal**,
  so to offset and amplitude together: with 5 V, an amplitude of 3 V is possible
  with an offset of up to 2 V. For an own waveform, the amplitude counts too, even
  if its samples do not reach it.
- There are no limits for current and power, because DenLab can neither set nor
  measure them on a generator.
- With `load`, all voltages of this output are those with this load, also the limit.
  DenLab converts them with the output impedance that the driver states. If the
  load is missing in reality, the voltage is higher than the limit, with 50 Ohm
  twice as high. So state it only if it is always connected.
- A generator can have [several outputs](#several-outputs) and can be
  [one of several functions](#several-functions) of an instrument. The names of the
  terminals are then for example `combo.generator.OUT`.

The simulated oscilloscope does not see the signal of the simulated generator yet.
[`examples/generator.yaml`](../examples/generator.yaml) is a setup to try.

#### Source measure unit in the setup

A source measure unit (SMU) is a power supply whose outputs can also have a negative
voltage, absorb power or both. Its class is `SourceMeasureUnit`. It works like a
power supply everywhere, also in the web UI and in a test, and has more limits:

```yaml
instruments:
  smu:
    class: SourceMeasureUnit
    driver: simulated
    limits:
      voltage: 15 V
      negative_voltage: 5 V  # allows down to -5 V; no negative voltage if not stated
      current: 2 A           # out of +
      current_in: 1 A        # into +, the same as current if not stated
      power: 20 W            # for delivering and for absorbing
      lowest_voltage: 10.5 V # of the source, while the output absorbs power
    simulation:
      load: 1 Ohm            # internal resistance of the source
      source: 12 V           # for example a battery
      ratings: {voltage: 20 V, negative_voltage: 20 V, current: 3 A, current_in: 3 A, power_in: 12 W}
```

- `denlab set smu --voltage "-5 V"` sets a negative voltage. In a test, voltages
  cannot be negative yet.
- A measured current is negative if it flows into `+`. `denlab status` and the web UI
  show whether the output delivers or absorbs power.
- The set current is the highest one in both directions. DenLab cannot set
  the two directions separately yet, so a set current must be within both limits.
- While the output absorbs power, the source determines the voltage, which can be
  higher than the set one. If the instrument has no OPP, DenLab therefore checks the
  power limit with the voltage limit. State a voltage limit that fits your source.
- When switching on, the driver sets OVP and OCP for both signs, as far as the
  instrument has them.

**Set a current instead of a voltage**, for example to charge a battery or to test a
diode, with `denlab hold`:

```sh
denlab hold smu --current "500 mA" --highest-voltage "14 V"
denlab on smu
denlab hold smu --current "-500 mA"   # into +: discharges a battery
```

- The output changes its voltage to reach the current. It stays between the lowest
  voltage, 0 V if you do not state `--lowest-voltage`, and the highest one. **If nothing is
  connected, the voltage reaches one of them.** The driver sets both in the instrument.
- Both voltages must be within the limits in the setup. DenLab refuses a set
  current if the instrument only has one limit for both polarities.
- While the output is on, a voltage that you do not state stays as it is.
- `denlab set` changes back to a set voltage. DenLab only changes between them while the
  output is off.
- A current into `+` needs a `lowest_voltage`, see below.
- `denlab status` and the web UI show whether the output has reached a limit. Tests cannot
  use set currents yet, and the web UI only shows them.

**A battery that is discharged too far is damaged and can catch fire later.** So
state its `lowest_voltage`, without the sign. DenLab then

- switches off the output if the measured voltage is lower while the output absorbs
  power, about 0.1 s after the instrument has measured it. A lower one is fine while
  the output charges the battery.
- refuses a set voltage below `lowest_voltage` if the output stays on after a lost
  connection and the instrument does not stop discharging by itself. At or above it,
  the set voltage ends the discharge anyway.
- refuses a set current into `+` in the same case, because it would discharge the battery
  down to 0 V, and one out of `+` whose highest voltage is below `lowest_voltage`.
- refuses to switch on if the output is not disconnected while it is off, because it
  could then discharge the battery.
- switches off if it cannot read voltage and current for 1 s.

Without a `lowest_voltage`, DenLab switches off the output as soon as it absorbs power,
also if it was already on when DenLab connected. This also happens with a capacitor that
is discharged because you lower the set voltage. It can happen at the
end of charging too. A current of up to 1 % of the set one, but at least 0.1 mA and at
most 10 mA, does not count, because no instrument measures 0 A exactly. DenLab also
refuses a set current into `+` then. The reason is shown until you switch on again.

To try this without a battery that can be damaged, a simulated instrument has
`undervoltage_protection: true` in its `ratings`: it then stops discharging by itself.

You can allow each of these with `allow` in the `limits`, if you know that it is safe:

| `allow` | What DenLab then no longer refuses |
| --- | --- |
| `absorb_without_lowest_voltage` | absorbing power down to 0 V, only for a source that this cannot damage, such as a capacitor |
| `not_disconnected_when_off` | switching on although the output is not disconnected while it is off |
| `discharge_without_own_protection` | a set voltage below `lowest_voltage` or a set current that could discharge a source too far although nothing stops the discharge if the connection is lost |

![Test bench with a source measure unit that absorbs the power of a battery](images/source-measure-unit.png)

[`examples/smu.yaml`](../examples/smu.yaml) is a setup to try.

#### Real instruments

A driver for a real instrument is a command, for example
`driver: [denlab-fnirsi-dps-150]` (see
[Drivers in Python](../drivers/python/README.md)). `connection` tells it which
instrument to use, with exactly one of these:

```yaml
    connection:
      serial_number: "0123456789AB"  # regardless of the port
      # usb_slot: 1-4.2              # without a unique serial number
      # port: /dev/ttyUSB0           # or COM3
```

The power is checked as set voltage times set current, the highest power that
the values allow. A driver can state the ratings of its instrument, which
`denlab status` shows. DenLab then also rejects set values outside of them,
even if the limits in the setup are higher. A changed file applies after `denlab stop`.

## Test file

> [!NOTE]
> The format may still change.

A test describes signals at the terminals of the device under test, not commands
for an instrument. It is YAML or JSON, described by
[`schema/test.schema.json`](../schema/test.schema.json):

```yaml
name: Relay board, power-up
steps:
  - name: Input voltage rises
    duration: 30 s
    signals:
      input:
        type: dc_supply
        hi: dut.VIN
        lo: dut.GND
        events:
          - {at: 0 s, voltage: 12 V, current_limit: 1 A, output: true}
          - {at: 10 s, voltage: 12 V}
          - {at: 20 s, voltage: 24 V, transition: linear}
          - {at: 25 s, output: false}
    expected:
      - {signal: input, from: 21 s, to: 24 s, voltage: {min: 23.8 V, max: 24.2 V}, current: {max: 600 mA}}
    model:
      board: {type: load, hi: dut.VIN, lo: dut.GND, resistance: 48 Ohm}
    variants:
      board too thirsty: {must: fail, model: {board: {type: load, hi: dut.VIN, lo: dut.GND, resistance: 30 Ohm}}}
```

- **Terminals:** `hi` and `lo` are the positive and the negative terminal, as in
  STD (IEEE 1641). DenLab finds the instrument through the `connections` of the
  setup. If several can provide the signal, `instrument: NAME` chooses one, or
  one output such as `supply.ch1`.
- **Events:** each states what changes at its time, everything else stays as it
  is. With `transition: linear`, voltage and current limit change evenly from
  the last event that states them. In the example, the voltage rises from 12 V at
  10 s to 24 V at 20 s.
- **Wait points** (`wait_until`): the step waits until a measured value is within
  its range, for example until the supply voltage has been reached. See
  [Waiting for a value](#waiting-for-a-value).
- **Expected values:** every measurement between `from` and `to` must be within
  `min` and `max`, and there must be at least one. The voltage is that at the
  instrument. Leave time for the values to settle after a change. If a source
  measure unit measures a negative value, `max` applies to its absolute value.
- **Model:** says how the device under test behaves in a simulation, so far as a
  resistor (`load`) or as an [amplifier](#waveforms-and-captures). `model: {}` means that nothing is connected. Without a model,
  a simulation is a dry run: DenLab measures, but does not evaluate the expected
  values. It never derives them from the model.
- **Variants** are other models, for example of a device under test with a fault.
  A simulation runs the step again with each of them, so it takes longer. `must`
  says whether the step has to `pass` or to `fail` with this model. If the
  expected values do not find the fault, the whole test has failed. A step with
  variants needs a model and expected values of its own. A fault that trips a
  protection, such as a short circuit, aborts the test and does not count as found.

  ![Result: the expected values do not find an open connection](images/test-variants.png)

- **Steps** begin with all outputs off, and all are switched off at their end.

`denlab test check` also checks the limits of the setup, during a ramp too.

`denlab test from-recording` makes a test with one step of a
[recording](#recordings), which can then be changed. It contains what was done
with every instrument whose output was on. It does not contain measurements,
because only you can say which values are expected. What is missing is a comment
at the beginning of the file, such as a rejected set value or a protection that
has tripped. JSON has no comments, there it is only shown.

### Waiting for a value

Often, only the order matters: switch on, wait until the voltage has been
reached, then go on. A wait point does that:

```yaml
    wait_until:
      - {at: 5 s, signal: input, voltage: {min: 11.5 V}, for: 200 ms, timeout: 10 s}
```

- `voltage` or `current` states the range, with `min`, `max` or both. With `for`,
  all measurements must be within it for that time, and at least two of them.
  Without it, one is enough. If the condition is already met, the step goes on
  after the next measurement. As for expected values, `max` applies to the absolute
  value.
- **While the step waits, its time stands still** and the outputs keep their
  values. Events at the same time as the wait point come first, all later ones
  only after it. A linear ramp must not go across a wait point.
- Expected values are also checked during the wait if the wait point is between
  their `from` and `to`. Those that begin or end exactly at the wait point are
  only checked after or before it.
- `timeout` is the longest waiting time. If the condition is not met by then, the
  step has failed, DenLab switches off, and the test is aborted. With one of the
  `variants`, that counts as a fault that was found, and the test goes on.
- Without a model, there is nothing to wait for in a simulation. DenLab skips the
  wait point then and says so.
- DenLab looks at the measurements for that, about 5 per second. It is not meant
  for an exact start of two signals.

### Waveforms and captures

A signal of the type `waveform` comes from a function generator, and an
oscilloscope captures what the device under test makes of it:

```yaml
    signals:
      input:
        type: waveform
        hi: dut.IN
        lo: dut.GND
        events:
          - {at: 200 ms, shape: sine, frequency: 1 kHz, amplitude: 500 mV, output: true}
    captures:
      gain:
        at: 500 ms
        time_per_div: 500 us
        trigger: {channel: input, level: 0 V}
        channels:
          input: {hi: dut.IN, lo: dut.GND, volt_per_div: 500 mV}
          output:
            hi: dut.OUT
            lo: dut.GND
            volt_per_div: 1 V
            expected: {peak_to_peak: {min: 3.8 V, max: 4.2 V}, frequency: {min: 990 Hz, max: 1010 Hz}}
    model:
      input: {type: load, hi: dut.IN, lo: dut.GND, resistance: 50 Ohm}
      output: {type: amplifier, signal: input, hi: dut.OUT, lo: dut.GND, gain: 4}
```

- **Waveform:** `shape` is `sine`, `square`, `triangle` or `ramp`, and `amplitude`
  the **peak value**. `offset` is 0 V if not stated. The events work as those of a
  power supply, but without ramps. A function generator measures nothing, so its
  signal has no expected values and no wait points.
- **Capture:** begins `at` its time, after the events at that time. DenLab finds
  the oscilloscope and its inputs through the `connections`. The step goes on
  while the oscilloscope waits for its trigger, at most for `timeout`, 2 s if not
  stated. `edge: falling` triggers on the falling edge. The step must be long
  enough for `timeout`, 10 divisions and 0.5 s for the answer, and must not wait
  for a value during that time. If somebody else is using the oscilloscope and the
  capture cannot begin within 0.2 s, its values are missing.
- **Expected values** of a channel are ranges for `minimum`, `maximum`,
  `peak_to_peak`, `mean`, `rms` and `frequency`. DenLab only finds the frequency
  if at least one whole period is on the screen. Otherwise, the frequency has
  failed like any other wrong value, so it also finds a dead output.
- If there was no trigger, or the signal was outside of the screen, the values are
  missing and the step has failed. With one of the `variants`, that does **not**
  count as a fault that was found, because nothing was measured.
- **Model:** an `amplifier` outputs the voltage of `signal`, times `gain`. A gain
  below 1 is an attenuator, a negative one inverts, and 0 is a dead output. The
  resistor at the input matters as well: the signal is lower or higher if the
  model has another load than the setup states.
- In a simulation, every signal is as if it had been there for a long time. The
  capture only shows how an output is switched on with a
  [trigger](#triggers-between-instruments).
- Without a model, there is nothing to capture in a simulation. DenLab skips the
  capture then and says so.

DenLab does not store the curves yet. With real instruments, captures in a test
have not been tried yet. [`examples/amplifier-test.yaml`](../examples/amplifier-test.yaml)
is the whole test, for the setup `examples/generator.yaml`.

### Triggers between instruments

With `sync`, a signal or a capture starts together with another signal, exactly
instead of only at about the same time. That is what a trigger between the
instruments does:

```yaml
    signals:
      enable:
        # ... switches its output on at 200 ms
      input:
        type: waveform
        hi: dut.IN
        lo: dut.GND
        sync: {signal: enable, delay: 500 us, max_time_error: 1 us}
        events:
          - {at: 0 s, shape: square, frequency: 100 Hz, amplitude: 1.5 V, offset: 1.5 V, output: true}
    captures:
      edge:
        sync: {signal: enable}
        time_per_div: 200 us
        channels:
          output: {hi: dut.OUT, lo: dut.GND, volt_per_div: 2 V, expected: {maximum: {min: 4.9 V}}}
```

- **The event** is the first time that `signal` is switched on. `delay` is the
  time from there to the start, 0 s if not stated.
- **Signal:** the times of its events count from its start, and the first event
  must switch its output on at `0 s`. If you move the other signal, it moves too.
- **Capture:** has neither `at` nor `trigger`. Its start is in the **middle** of the
  screen, so it also shows what was before. A signal that begins with the same
  trigger has 0 V until its start. Otherwise, no signal of the capture may change
  while it lasts, and the signal with the trigger must not change again before the
  end of the capture.
- The step must not wait for a value between the event and what it starts.
- **Path:** the test names no trigger line. DenLab looks for one and says in the
  result and in the web UI which one it is and how large its time error is. So far,
  it only knows triggers inside an instrument with several functions. If there is
  none, or if its error is unknown or larger than `max_time_error`, DenLab says so.
  A **simulation** runs anyway.

So far, this only works in a simulation. DenLab does not start such a test with
real instruments. Trigger cables, software triggers, levels as events and `gate`
are still missing. [`examples/trigger-test.yaml`](../examples/trigger-test.yaml) is
a whole test, for the setup `examples/trigger.yaml`.

### Running a test

`denlab test run` starts a test in the service and waits for its end. Ctrl+C
stops it. The result says how long the test has waited at every wait point, and
for every expected value what was measured, and whether
that was a dry run, a simulation or a real instrument. The exit code is 0 if
nothing was wrong, 7 if a measured value was not as expected, and 5 if the test
was aborted. The outputs of the test must be off at the beginning.

The same file runs in a simulation and on real instruments, depending on the
drivers in the setup. If one of them is not `simulated`, the test only starts
with `--real`. Check then that the device under test is connected as the setup
says. DenLab ignores the model there and does not run the variants.

- During a ramp, DenLab sets new values about 10 times per second.
- While a test is running, only the test can set its instruments, switch them on
  or release them. Everybody can switch them off, and that aborts the test.
- The test is also aborted if a command fails, a protection trips or the
  connection to an instrument of the setup is lost. DenLab then switches off all
  outputs of the instruments in the test.
- If a change came more than 0.1 s too late, for example because the computer was
  busy, the result says so.

A [recording](#recordings) that is running also contains the test.

`--junit FILE` and `--html FILE` also write the result as a report, with the
limits, the lowest and highest measured value and pass or fail:

```sh
denlab test run tests/board.yaml --junit result.xml --html result.html
```

Build servers read JUnit XML. There, a test that was aborted is an error, and a
value from a dry run is skipped. The HTML file is for people and needs nothing
else, so it can be archived. A file with this name is replaced,
and deleted if the test does not start. The web UI offers
both reports below the result of the last test.

![HTML report of a test with a current that is too high](images/test-report.png)

## What the service does by itself

- **Connecting** changes nothing on the instrument. If an output is already on
  and above a limit, there is a warning.
- **Switching on:** the service first checks the set values on the instrument
  against the limits. The driver then sets OVP, OCP and OPP to the limits, reads the
  set values back and switches on.
- **Connection lost or driver failed:** the state is unknown, the service tries
  to switch off this instrument and switches off all others. Then it tries to
  connect again every 2 seconds.
- **Service gone:** every driver switches off its outputs after 1 second.
- **Stopping**, also with Ctrl+C, switches off all outputs first.

## REST interface

The command line and the web UI use this interface. It only accepts connections
from this computer, and none from other web pages. Values are in volts, amperes
and watts.

| Address | Effect |
| --- | --- |
| `GET /api/v1/service` | version and setup |
| `GET /api/v1/status` | all instruments, with one entry for every output that the setup names |
| `GET /api/v1/setup` | test station, test adapter, device under test and connections |
| `GET /api/v1/instruments/NAME` | one instrument or one output such as `supply.ch1`; a list for an instrument or a function with several outputs, also for `/read`, `/off` and `/release` |
| `POST /api/v1/instruments/NAME/read` | measure now |
| `POST /api/v1/instruments/NAME/set` | `{"volt": 5, "ampere": 0.1}`, one or both |
| `POST /api/v1/instruments/NAME/generate` | `{"shape": "sine", "hertz": 1000, "peak_volt": 2, "offset_volt": 0.5, "periods": 5}`, the last two are optional. For an own waveform `"shape": "samples"` and `"samples": [0, 1, 0, -1]`. With the last seen signal in `based_on`, nothing is set if it has changed since |
| `POST /api/v1/instruments/NAME/on`, `/off`, `/release` | like the commands |
| `POST /api/v1/instruments/NAME/capture` | `{"channels": [{"number": 1, "volt_per_div": 1}], "second_per_div": 0.0005, "trigger": {"channel": 1, "volt": 1.5}}`, `trigger` also with `falling` and `timeout_second` |
| `GET /api/v1/recordings` | all recordings and the one that is running |
| `POST /api/v1/recordings/start`, `/stop` | like the commands |
| `GET /api/v1/recordings/ID/csv`, `/json` | one recording as a file |
| `GET /api/v1/recordings/ID/test` | a test made of the recording, and what it does not contain |
| `GET /api/v1/test` | the running test or the last one, `null` if there was none |
| `POST /api/v1/test/start` | content of a test file as JSON, `?real=true` allows real instruments. Answers when the test has started |
| `POST /api/v1/test/stop` | like the command, with `?id=…` only this test |
| `GET /api/v1/test/{id}/html`, `…/junit` | report of the last test, `id` as in its result |
| `POST /api/v1/test/check` | content of a test file as JSON, says in `problem` why it cannot run and in `unchecked` which instruments have not had their values checked by their drivers, and in `synced` the paths of the triggers; the drivers are only asked if nothing else is wrong |
| `GET /api/v1/tests` | names of the tests in the folder `tests` next to the setup file |
| `GET /api/v1/tests/NAME`, `PUT` | reads or writes a test: `{"version": …, "test": …}`. The version of the last answer, `null` for a new file |
| `POST /api/v1/all-off`, `POST /api/v1/stop` | like the commands |
| `GET /api/v1/live` | WebSocket: sends all instruments, the running recording and the test after a change, at most every 0.1 s and at least every 0.5 s |
