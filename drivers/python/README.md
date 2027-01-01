# Drivers in Python

> 🇩🇪 Deutsche Fassung: [README_de.md](README_de.md)

The package `denlab-drivers` contains the drivers for DenLab that are written
in Python. It needs Python 3.11 or newer.

```sh
pip install "denlab-drivers @ git+https://github.com/the78mole/DenLab#subdirectory=drivers/python"
```

## FNIRSI DPS-150

Connect the **Micro-USB** socket to the computer. The USB-C socket only
supplies the instrument.

1. Show the serial number and the USB slot: `denlab-fnirsi-dps-150 list`
2. Enter the instrument in the setup:

   ```yaml
   instruments:
     supply:
       class: PowerSupply
       driver: [denlab-fnirsi-dps-150]
       connection:
         serial_number: "0123456789AB"  # or usb_slot: 1-4.2
       limits:
         voltage: 12 V
         current: 1 A
   ```

   With only one DPS-150, `connection` can be left out.

Good to know:

- **The output stays on** if the USB connection is lost. DenLab cannot switch
  it off any more then.
- The buttons are locked while DenLab is connected. `denlab release supply`
  unlocks them. DenLab then reads the instrument only once per second and locks
  it for a moment each time.
- After a protection has tripped, the instrument itself does not protect again
  until this is reset. The driver takes care of that and otherwise refuses to
  switch on. How the buttons on the instrument behave was not checked.
- The instrument takes over any set value, even 40 V. So the driver refuses
  more than the instrument says it can reach. With a USB-C supply of 20 V, that
  is about 19.8 V. DenLab reads this voltage when it connects and shows it in
  the ratings, rounded down to 0.1 V. If the USB-C supply changes its voltage
  later, connect the instrument again. The driver itself only checks 30 V and 5.1 A
  while a test is edited, because it does not ask the instrument then.
- The instrument does not say how much power the USB-C supply can deliver, and it
  still states 150 W with a small one. Enter a limit in the setup for that, for
  example `power: 55 W` for a supply with 65 W. This is an estimate that leaves
  room for losses, not a measured value.
- DenLab rejects set values that together allow more than 150 W, such as 30 V and
  5.1 A. The instrument would switch off at this power.
- The protocol comes from
  [cho45/fnirsi-dps-150](https://github.com/cho45/fnirsi-dps-150) and own
  measurements, not from the manufacturer.

## EA-PS 2084-10B

Not tested with a real instrument yet. The driver is meant to fit the other
models of the series EA-PS 2000 B with one output, too.

1. Connect the USB socket on the front to the computer. On Windows, the driver
   of the manufacturer may be needed.
2. Show the serial number and the USB slot: `denlab-ea-ps-2000-b list`
3. Enter the instrument in the setup like the DPS-150, with
   `driver: [denlab-ea-ps-2000-b]`.

Good to know:

- The controls are locked as soon as DenLab sets or switches something, not when
  it connects. `denlab release supply` unlocks them.
- The instrument has no protection against too much power (OPP). DenLab rejects
  set values above the limit for the power, but the instrument does not switch
  off because of it.
- The protocol comes from the programming guide of the manufacturer, which asks
  for 50 ms between two telegrams.

## Linux

Copy [`udev/70-denlab.rules`](udev/70-denlab.rules) to
`/etc/udev/rules.d/`. It gives you access to the ports and keeps ModemManager
from sending commands to the instruments.

## Write your own driver

[`denlab_drivers/driver.py`](denlab_drivers/driver.py) takes care of the
[driver protocol](../../docs/driver-protocol.md), the sign of life and the
switch-off function. Your driver implements the class `PowerSupply` and calls
`main`. For an instrument with several outputs, it implements `PowerSupplies`
instead, as in [`tests/two_outputs.py`](tests/two_outputs.py). If the outputs can also have a
negative voltage or absorb power, the classes are `SourceMeasureUnit` and
`SourceMeasureUnits`, as in [`tests/unit.py`](tests/unit.py).
Start with the [template](../templates/README.md).
[`denlab_drivers/fnirsi_dps_150.py`](denlab_drivers/fnirsi_dps_150.py) is an
example for an instrument with a binary protocol.

## Tests

```sh
cargo build --workspace
pip install -r requirements-dev.txt -e drivers/python
pytest drivers/python/tests
```

They use simulated instruments. After a change of the driver protocol,
`drivers/python/generate.sh` generates the messages again.
