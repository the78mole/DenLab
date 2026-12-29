# Driver for the Hantek 6254BC

> 🇩🇪 Deutsche Fassung: [README_de.md](README_de.md)

DenLab driver for the USB oscilloscope Hantek 6254BC (4 channels, 250 MHz,
1 GSa/s). It uses the library
[`hantek6xx4-lib`](https://github.com/DKrepsky/hantek6xx4-lib) (MIT).

## Install

The releases of DenLab do not contain this driver yet. Build it with Rust:

```sh
cargo install --path drivers/hantek-6254bc
```

On Linux, your user account needs access to the instrument:

```sh
sudo cp drivers/hantek-6254bc/udev/70-denlab-hantek.rules /etc/udev/rules.d/
sudo udevadm control --reload
```

Then plug the oscilloscope in again. The driver has only been tried on Linux.

## Setup

```yaml
instruments:
  scope:
    class: Oscilloscope
    driver: [denlab-hantek-6254bc]
    # connection:
    #   usb_slot: 1-4.2   # only needed for more than one
```

```sh
denlab capture scope --channel 1 --time "500 us" --trigger "1 V" -o capture.csv
```

[Command line and service](../../docs/cli.md#oscilloscope) describes the command.
Without the instrument, `driver: simulated` takes its place.

## What it can do

- 1 to 4 channels, 4096 samples each (4080 if the instrument finds no edge on its
  own in a capture without `--trigger`), DC coupling, 0 V in the middle of the
  screen
- 2 mV to 10 V per division, which shows about 5.3 divisions above and below 0 V
- 2 ns to 200 ms per division. Longer captures would take more than 4 seconds.
- trigger on a rising or falling edge

| Channels | highest sampling rate |
| --- | --- |
| 1 | 1 GSa/s up to 200 ns per division |
| 2 | 500 MSa/s up to 500 ns per division |
| 3 or 4 | 250 MSa/s up to 1 µs per division |

AC coupling, the bandwidth limit, pulse and video triggers are still missing.

## Accuracy

Two values differ from the library:

- **Scale:** the library was measured on a board with the revision 1.06. On
  revision 1.08, its voltages would be 12 to 14 % too high at 500 MSa/s and
  1 GSa/s. This driver uses the same scale for all rates on all
  revisions but 1.06. Only 1.08 has been measured. With the
  calibrator (2 V, 1 kHz), all channels showed 2.00 V to 2.16 V at 0.5 V, 1 V and
  2 V per division. The other ranges and the absolute accuracy have not been
  checked.
- **Trigger:** the instrument reports the trigger about 230 ns late. The driver
  looks for the edge in the samples and reports the first sample behind it. If it
  finds none, it reports the expected place, which can be off by some samples.

The driver never writes to the memories of the instrument with its firmware and
its calibration.

## License

The driver is under the [MIT License](../../LICENSE). It uses libusb
(LGPL-2.1-or-later): the one of the system, or a copy that is linked into the
program if the build does not find one. Observe the LGPL if you pass such a
program on.
