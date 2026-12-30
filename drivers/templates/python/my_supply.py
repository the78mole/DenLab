"""Template of a DenLab driver for a power supply with a serial interface.

The example speaks SCPI, one command per line. ``CHANGE`` marks what is
different on your instrument. ``denlab_drivers.driver`` takes care of
everything else: the driver protocol, the sign of life and the switch-off
function.
"""

from __future__ import annotations

import math
import time
from typing import Any

from denlab_drivers import driver
from denlab_drivers.driver import Info, Lost, Ratings, Refused, State

# CHANGE: vendor and product ID of the USB device, see
# `python -m serial.tools.list_ports -v`.
USB_ID = (0x1234, 0x5678)
# CHANGE: how the answer to *IDN? starts.
IDENTITY = "ExampleCorp,PS-3005"
BAUD_RATE = 115200

# CHANGE: lowest set voltage of the instrument in volts, or None if you do not know it.
LOWEST_VOLT = 0.0
# CHANGE: highest set values of the instrument in volts and amperes.
HIGHEST_SET = (30.0, 5.0)
# CHANGE: highest power in watts, or None if you do not know it.
HIGHEST_POWER = 150.0
# CHANGE: highest thresholds of the instrument for OVP and OCP.
HIGHEST_OVP = 33.0
HIGHEST_OCP = 5.5

#: CHANGE: seconds until the instrument must have answered. It should do so much
#: faster: after 0.2 s without a confirmation, the service switches off with the
#: switch-off function. That one needs an answer too, so do not make this
#: shorter than the slowest answer of the instrument.
ANSWER_TIMEOUT = 0.3


class MySupply(driver.PowerSupply):
    # CHANGE: smallest step of the set values in volts and amperes.
    RESOLUTION = (0.01, 0.001)

    def __init__(self, config: driver.Config) -> None:
        super().__init__(config)
        self._port: Any = None
        self._locked = False

    def ratings(self) -> Ratings:
        """States what the output can do. DenLab rejects everything beyond it.

        CHANGE: ``limits_power=True`` if the instrument lowers the voltage or the
        current by itself at its highest power. Switching off does not count.
        """
        return Ratings(LOWEST_VOLT, *HIGHEST_SET, HIGHEST_POWER)

    def check(self, volt: float | None, ampere: float | None) -> None:
        """Checks set values without the instrument, while a test is edited.

        CHANGE: remove this if you do not know what the instrument accepts.
        """
        for value, highest, unit in zip((volt, ampere), HIGHEST_SET, "VA"):
            if value is not None and value > highest:
                raise Refused(f"{value:g} {unit} is more than the {highest:g} {unit} of the instrument")

    def connect(self) -> Info:
        """Opens the connection. This must not change anything on the instrument."""
        # Imported here, so that the switch-off function starts quickly.
        from denlab_drivers.serial_port import open_port

        self._port, usb_serial_number = open_port(
            self.config, fits, baudrate=BAUD_RATE, timeout=ANSWER_TIMEOUT, write_timeout=ANSWER_TIMEOUT
        )
        self._send("*IDN?")
        # A driver that ran before may have left answers behind. After this
        # line, every answer belongs to the last question.
        deadline = time.monotonic() + ANSWER_TIMEOUT
        while not (identity := self._receive()).startswith(IDENTITY):
            if "," in identity or time.monotonic() > deadline:
                raise Lost(f"the instrument is {identity!r} and not {IDENTITY!r}")
        manufacturer, model, serial_number = (identity.split(",") + [""])[:3]
        # CHANGE: does the output stay on if the cable is pulled? Try it. Say
        # True as long as you do not know.
        return Info(manufacturer, model, serial_number or usb_serial_number, output_stays_on=True)

    def read(self) -> State:
        """Reads everything. The service calls this about 10 times per second."""
        on = self._is_on()
        tripped = None
        if self._flag("VOLT:PROT:TRIP?"):
            tripped = "OVP"
        elif self._flag("CURR:PROT:TRIP?"):
            tripped = "OCP"
        return State(
            output_on=on,
            set_volt=self._number("VOLT?"),
            set_ampere=self._number("CURR?"),
            volt=self._number("MEAS:VOLT?"),
            ampere=self._number("MEAS:CURR?"),
            # CHANGE: "CV" or "CC", if the instrument can tell it.
            regulation=None,
            tripped=tripped,
            controls_locked=self._locked,
        )

    def set(self, volt: float | None, ampere: float | None) -> None:
        """Sets the given values. DenLab then reads them back and compares."""
        self._lock()
        if volt is not None:
            self._send(f"VOLT {volt:.3f}")
        if ampere is not None:
            self._send(f"CURR {ampere:.4f}")

    def set_protection(self, volt: float | None, ampere: float | None, watt: float | None) -> None:
        """Sets OVP, OCP and OPP. DenLab calls this before switching on.

        DenLab does not read them back, so this has to. The example has no OPP
        and ignores `watt`.
        """
        self._lock()
        if volt is not None:
            self._set_threshold("VOLT:PROT", min(volt, HIGHEST_OVP), self.RESOLUTION[0])
        if ampere is not None:
            self._set_threshold("CURR:PROT", min(ampere, HIGHEST_OCP), self.RESOLUTION[1])

    def switch(self, on: bool) -> None:
        """Switches the output and only returns when the instrument confirms it."""
        # Switching off comes first. It does not wait for anything else.
        if on:
            self._lock()
            # CHANGE: does a protection work again after it has tripped? Try it.
            self._send("OUTP:PROT:CLE")
        self._send(f"OUTP {'ON' if on else 'OFF'}")
        if self._is_on() != on:
            raise Refused(f"the output did not switch {'on' if on else 'off'}")

    def release(self) -> None:
        """Unlocks the controls on the instrument."""
        self._send("SYST:LOC")
        self._locked = False

    def _lock(self) -> None:
        if not self._locked:
            self._send("SYST:REM")
            self._locked = True

    def _set_threshold(self, command: str, value: float, resolution: float) -> None:
        self._send(f"{command} {value:.3f}")
        actual = self._number(f"{command}?")
        if not abs(actual - value) <= resolution * 0.51:
            raise Refused(f"{command} is {actual:g} instead of {value:g}")

    def _is_on(self) -> bool:
        return self._flag("OUTP?")

    def _flag(self, question: str) -> bool:
        answer = self._ask(question)
        if answer not in ("0", "1"):
            raise Lost(f"unexpected answer {answer!r} to {question}")
        return answer == "1"

    def _number(self, question: str) -> float:
        answer = self._ask(question)
        try:
            number = float(answer)
        except ValueError:
            number = math.nan
        if not math.isfinite(number):
            raise Lost(f"unexpected answer {answer!r} to {question}")
        return number

    def _ask(self, question: str) -> str:
        # Switching off is waiting, so give up whatever this belongs to.
        if self.hurry():
            raise Refused("interrupted by switching off")
        self._send(question)
        return self._receive()

    def _send(self, command: str) -> None:
        try:
            self._port.write(command.encode("ascii") + b"\n")
        except OSError as error:
            raise Lost(f"the connection is lost: {error}") from error

    def _receive(self) -> str:
        # Do not simply ask again after a timeout: the late answer would then
        # be taken for the answer to the next question. After Lost, the service
        # starts the driver again.
        try:
            line = self._port.read_until(b"\n")
        except OSError as error:
            raise Lost(f"the connection is lost: {error}") from error
        if not line.endswith(b"\n"):
            raise Lost("the instrument does not answer")
        return line.decode("ascii", "replace").strip()


def fits(port: Any) -> bool:
    """Whether a USB device can be the instrument."""
    return (port.vid, port.pid) == USB_ID


def main() -> None:
    driver.main(MySupply)


if __name__ == "__main__":
    main()
