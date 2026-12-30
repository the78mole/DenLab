# Templates for your own driver

> 🇩🇪 Deutsche Fassung: [README_de.md](README_de.md)

Both templates are complete drivers for a power supply with one output that
speaks SCPI over a serial port. They were only tested with a simulated
instrument. Copy one and change what is different on your instrument.

| Template | Use it if |
| --- | --- |
| [`python`](python) | you want the easy way. It finds USB instruments by serial number or USB slot. |
| [`rust`](rust) | the driver must be fast or must run without Python. It only knows the name of the port. |

In another language, follow the [driver protocol](../../docs/driver-protocol.md).

## Steps

1. Copy the folder and rename the driver.
2. Look for `CHANGE`: release of DenLab, identification, commands, highest
   set values, power and thresholds, resolution.
3. Let the simulated instrument behave like yours and run the tests:

   ```sh
   # Python
   pip install -e '.[test]'
   pytest

   # Rust
   cargo test
   cargo build --release
   ```

4. Enter the driver in the setup:

   ```yaml
   instruments:
     supply:
       class: PowerSupply
       driver: [denlab-my-supply]  # or the path of the program
       connection:
         port: /dev/ttyUSB0        # or COM3
       limits:
         voltage: 12 V
         current: 1 A
   ```

On Linux, a name from `/dev/serial/by-id/` stays the same when the instrument is
plugged in again.

## Before you connect a load

Try these with your real instrument, without a load and with low values. They
differ between instruments, and manuals often do not mention them:

- Does connecting change anything, such as switch the output off?
- Is the output really off when the instrument says so? Measure it.
- Does the output stay on when you pull the cable or end the driver?
- Does OVP work, also a second time after it has tripped?
- Does the instrument accept a set value that it cannot reach?
- How long does it need to answer? `denlab all-off` should be done within
  200 ms.
- Do the controls on the instrument work again after `denlab release supply`?

## Rules that the templates follow

- Connecting and reading change nothing.
- `switch` only returns when the instrument has confirmed the state.
- `check` checks set values without the instrument, while a test is edited. It
  is optional.
- `ratings` states the highest voltage, current and power. DenLab rejects set
  values and tests beyond them.
- `set_protection` reads the thresholds back. DenLab compares voltage and
  current itself.
- If an answer is missing or makes no sense, the driver reports `Lost`. The
  service then starts the switch-off function, and later the driver again.
- No access to the instrument waits longer than 0.3 seconds.
