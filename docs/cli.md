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
| `denlab on NAME`, `denlab off NAME` | switches the output |
| `denlab all-off` | switches off all outputs of the setup |
| `denlab release NAME` | unlocks the controls on the instrument |
| `denlab check` | checks the setup file |
| `denlab schema` | shows the JSON Schema of the setup file |
| `denlab serve` | runs the service in this terminal, with `--no-web` without web UI |
| `denlab stop` | switches off all outputs and stops the service |

| Option | Variable | Meaning |
| --- | --- | --- |
| `--json` | | result as JSON |
| `--setup FILE` | `DENLAB_SETUP` | setup file, otherwise `denlab.yaml` in the current folder |
| `--port PORT` | `DENLAB_PORT` | port of the service on this computer, otherwise 7370 |
| | `DENLAB_STATE_DIR` | folder for the log of the service and files of the drivers |

## Web UI

While the service is running, it offers the web UI at <http://localhost:7370>
on this computer. **Test bench** shows the device under test, the instruments
and their connections with live values. The instruments can be operated there, a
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

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | carried out, for a set value or a switch: confirmed by the instrument |
| 1 | other error |
| 2 | wrong call, value without a unit or unknown instrument |
| 3 | the setup file is missing or not valid |
| 4 | rejected by DenLab, for example because of a limit |
| 5 | not carried out by the instrument, or its state is unknown |
| 6 | the service does not start, does not answer or runs with another setup |

After `denlab off`, `all-off` and `stop`, code 0 also means that the
switch-off function of a driver was used because the driver did not respond.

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
```

`dut` and `connections` are optional. They describe what is connected, and the
web UI draws it:

```yaml
dut:
  name: Relay board
connections:        # nets by name, each joins two or more terminals
  supply: [supply.+, dut.VIN]
  ground: [supply.-, dut.GND]
```

A power supply has the terminals `+` and `-`. The names of the terminals of the
device under test are free. A terminal belongs to one net only.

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
the values allow. A changed file applies after `denlab stop`.

## What the service does by itself

- **Connecting** changes nothing on the instrument. If an output is already on
  and above a limit, there is a warning.
- **Switching on:** the service first checks the set values on the instrument
  against the limits. The driver then sets OVP, OCP and OPP to the limits, reads the
  set values back and switches on.
- **Connection lost or driver failed:** the state is unknown, the service tries
  to switch off this output and switches off all others. Then it tries to
  connect again every 2 seconds.
- **Service gone:** every driver switches off its output after 1 second.
- **Stopping**, also with Ctrl+C, switches off all outputs first.

## REST interface

The command line and the web UI use this interface. It only accepts connections
from this computer, and none from other web pages. Values are in volts, amperes
and watts.

| Address | Effect |
| --- | --- |
| `GET /api/v1/service` | version and setup |
| `GET /api/v1/status` | all instruments |
| `GET /api/v1/setup` | device under test and connections |
| `GET /api/v1/instruments/NAME` | one instrument |
| `POST /api/v1/instruments/NAME/read` | measure now |
| `POST /api/v1/instruments/NAME/set` | `{"volt": 5, "ampere": 0.1}`, one or both |
| `POST /api/v1/instruments/NAME/on`, `/off`, `/release` | like the commands |
| `POST /api/v1/all-off`, `POST /api/v1/stop` | like the commands |
| `GET /api/v1/live` | WebSocket: sends all instruments after a change, at most every 0.1 s and at least every 0.5 s |
