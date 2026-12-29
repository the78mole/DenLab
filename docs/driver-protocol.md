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
  switch off the output, read it back and end, with exit code 0 only if the
  output is off. This must work without the service, and also after the driver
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
| `DENLAB_DRIVER_CONFIG` | JSON with `name` and `class` of the instrument, `state_dir` for files of the driver, `connection` and `simulation` as in the setup |

## Course

1. The driver sends `Hello`. The service answers `Welcome`, or `Reject` if the
   version of the protocol or the class does not fit.
2. The driver connects to its instrument **without changing anything** and
   answers `Connected` or `Failed`.
3. The service reads the instrument about 10 times per second. The driver
   answers every request, within 1 second. Otherwise it counts as failed.

The class `Oscilloscope` only gets `Read`, which asks whether the instrument still
answers, and `Capture`. A capture may take 6 seconds longer than the time to wait
for the trigger. A driver that hangs during a capture is only noticed after that. An oscilloscope has no output: the rules about switching off do
not apply, and the service does not start `switch-off`.

## Rules for every driver

- **Sign of life:** if no message arrives for the time in `Welcome`, the driver
  switches off its output by itself and ends. This has to work while the
  instrument does not answer, so watch it in a thread of its own.
- **Switching off has priority** over all requests that are still waiting, and
  must be confirmed within 200 ms. Otherwise the service ends the driver and
  starts `switch-off`.
- **Read back set values.** Before switching on, compare them with the values
  in `SwitchOn`, and do not switch on if they differ.
- **OVP, OCP and OPP** are set when switching on, not when connecting.
- **Lost connection:** answer `Failed` with `connection_lost`. The service then
  switches off the other outputs too.

Two libraries do all this. [Templates](../drivers/templates/README.md) show how
to write a driver with them:

- Python: [`drivers/python`](../drivers/python/README.md), with the driver for
  the FNIRSI DPS-150 as example
- Rust: [`core/src/driver.rs`](../core/src/driver.rs), with
  [`core/src/mock.rs`](../core/src/mock.rs) as example. For an oscilloscope, see
  [`drivers/hantek-6254bc`](../drivers/hantek-6254bc/README.md)

## Simulate errors

The driver `simulated` stores its instrument in `simulated/NAME.json` in the
state folder. While `simulated/NAME.fault` exists next to it, the instrument
fails: `hang`, `lost`, `crash` or `ignore-set` as content of the file.
