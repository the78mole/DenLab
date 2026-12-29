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

The ground of the inputs is connected to the ground of the computer through USB.
If the instrument to measure is connected to the same computer, a ground clip can
short its output, also at the negative terminal. Then use one channel for each
terminal without a ground clip, and subtract them.

## What it can do

- 1 to 4 channels, 4096 samples each (4080 if the instrument finds no edge on its
  own in a capture without `--trigger`), DC coupling, 0 V in the middle of the
  screen
- 2 mV to 10 V per division, which shows about 5 divisions above and below 0 V
- 2 ns to 200 ms per division. Longer captures would take more than 4 seconds.
- trigger on a rising or falling edge

| Channels | highest sampling rate |
| --- | --- |
| 1 | 1 GSa/s up to 200 ns per division |
| 2 | 500 MSa/s up to 500 ns per division |
| 3 or 4 | 250 MSa/s up to 1 µs per division |

AC coupling, the bandwidth limit, pulse and video triggers are still missing.

## Accuracy

Differences from the library, and what to expect:

- **Scale:** the library was measured on a board with the revision 1.06. On
  revision 1.08, its voltages would be about 16 to 18 % too high at 500 MSa/s
  and 1 GSa/s, and about 4 % at the slower rates. This driver uses the same scale for all rates on all
  revisions but 1.06. Only 1.08 has been measured. With 1 V to
  12 V DC, its slope is within 1.6 % on all channels at 0.5, 1, 2 and 5 V per
  division. The reference was a power supply that was compared to a multimeter at
  2 V and 10 V. The other ranges have not been checked.
- **Zero:** at 2 V and 5 V per division, 0 V can be off by up to 0.07 divisions,
  which is not quite two steps of the converter. It differs between the channels. The driver does not correct that.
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
