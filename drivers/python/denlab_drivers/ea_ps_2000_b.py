"""Driver for the power supply EA-PS 2084-10B (0 to 84 V, 10 A).

It reads the rated values from the instrument, so it is meant to fit the
other models of the series EA-PS 2000 B with one output, too.

It uses the binary protocol from the programming guide "PS 2000 B" by
Elektro-Automatik. A telegram consists of a start byte, the output, the number
of an object, the data and a checksum. Numbers have their highest byte first,
and a value of 25600 stands for 100 % of the rated value.

@relation(INS-010, scope=file)
"""

from __future__ import annotations

import math
import struct
import sys
import time
from typing import Any

from denlab_drivers import driver
from denlab_drivers.driver import Info, Lost, Refused, State

VENDOR = 0x232E

# Start byte: a request to the instrument plus the length of the data minus 1.
QUERY, SEND = 0x70, 0xF0
MODEL, SERIAL_NUMBER, RATED_VOLT, RATED_AMPERE = 0, 1, 2, 3
OVP, OCP, SET_VOLT, SET_AMPERE = 38, 39, 50, 51
CONTROL, ACTUAL_VALUES, SET_VALUES = 54, 71, 72
ACKNOWLEDGE = 0xFF

# Control: a mask and the new value.
OUTPUT_ON, OUTPUT_OFF = b"\x01\x01", b"\x01\x00"
ACKNOWLEDGE_ALARMS = b"\x0a\x0a"
REMOTE_ON, REMOTE_OFF = b"\x10\x10", b"\x10\x00"

FULL_SCALE = 25600
#: The thresholds for OVP and OCP go up to 110 % of the rated values.
HIGHEST_PROTECTION = 28160
PROTECTIONS = ((0x10, "OVP"), (0x20, "OCP"), (0x40, "OPP"), (0x80, "OTP"))

#: Seconds between two telegrams. According to the programming guide, the
#: instrument may not answer if they follow each other faster.
INTERVAL = 0.05
ANSWER_TIMEOUT = 0.06
ATTEMPTS = 3

ERRORS = {
    0x03: "wrong checksum",
    0x04: "wrong start byte",
    0x05: "wrong output",
    0x07: "unknown object",
    0x08: "wrong length",
    0x09: "no access",
    0x0F: "it is locked against remote control",
    0x30: "the value is too high",
    0x31: "the value is too low",
}


def telegram(start: int, number: int, data: bytes = b"") -> bytes:
    """A telegram for the first output."""
    content = bytes([start, 0, number]) + data
    return content + sum(content).to_bytes(2, "big")


class Receiver:
    """Finds the telegrams of the instrument in the received bytes."""

    def __init__(self) -> None:
        self._buffer = bytearray()

    def clear(self) -> None:
        self._buffer.clear()

    def add(self, data: bytes) -> list[tuple[int, bytes]]:
        """Returns object and data of every complete telegram."""
        self._buffer += data
        found = []
        while len(self._buffer) >= 3:
            end = 6 + (self._buffer[0] & 0x0F)
            # 2 in the highest bits: an answer. The bits below are 0.
            if self._buffer[0] & 0xF0 == 0x80 and self._buffer[1] == 0:
                if len(self._buffer) < end:
                    break
                if sum(self._buffer[: end - 2]) == int.from_bytes(self._buffer[end - 2 : end], "big"):
                    found.append((self._buffer[2], bytes(self._buffer[3 : end - 2])))
                    del self._buffer[:end]
                    continue
            del self._buffer[0]
        return found


class EaPs2000B(driver.PowerSupply):
    def __init__(self, config: driver.Config) -> None:
        super().__init__(config)
        self._port: Any = None
        self._receiver = Receiver()
        self._last_telegram = -math.inf
        self._remote = False
        self._rated = (math.nan, math.nan)
        #: Set values, None if they have to be read again.
        self._set_values: tuple[float, float] | None = None

    def connect(self) -> Info:
        from denlab_drivers.serial_port import open_port

        # The port only exists in the USB driver, so its settings do not matter.
        self._port, _ = open_port(self.config, fits, baudrate=115200, parity="O", timeout=0.005, write_timeout=0.5)
        if self.config.switch_off:
            # Every query takes time, and the driver has checked this before.
            self._set_values = self._rated
            return Info("EA Elektro-Automatik", "")
        model = text(self._query(MODEL))
        if not model.startswith("PS 2"):
            raise Lost(f"the instrument is a {model!r} and not an EA-PS 2000 B")
        serial_number = text(self._query(SERIAL_NUMBER))
        self._rated = (self._query_float(RATED_VOLT), self._query_float(RATED_AMPERE))
        self.RESOLUTION = (self._rated[0] / FULL_SCALE, self._rated[1] / FULL_SCALE)
        # Not known from the manual, so the more dangerous case.
        return Info("EA Elektro-Automatik", model, serial_number, output_stays_on=True)

    def read(self) -> State:
        access, status, volt, ampere = self._status(ACTUAL_VALUES)
        # Someone may use the controls as long as they are not locked.
        self._remote = access & 0x03 == 0x01
        if self._set_values is None or not (self._remote or self.config.switch_off):
            self._set_values = self._status(SET_VALUES)[2:]
        on = bool(status & 0x01)
        return State(
            output_on=on,
            set_volt=self._set_values[0],
            set_ampere=self._set_values[1],
            volt=volt,
            ampere=ampere,
            regulation=("CC" if status & 0x06 else "CV") if on else None,
            tripped=next((name for bit, name in PROTECTIONS if status & bit), None),
            controls_locked=self._remote,
        )

    def set(self, volt: float | None, ampere: float | None) -> None:
        self._take_control()
        self._set_values = None
        for number, value, rated in ((SET_VOLT, volt, self._rated[0]), (SET_AMPERE, ampere, self._rated[1])):
            if value is not None:
                if value > rated:
                    raise Refused(f"the instrument only goes up to {rated:g}")
                self._send(number, struct.pack(">H", round(value / rated * FULL_SCALE)))

    def set_protection(self, volt: float | None, ampere: float | None, watt: float | None) -> None:
        """Sets OVP and OCP.

        The instrument has no threshold for OPP. The service does not allow
        set values above the limit for the power.
        """
        self._take_control()
        for number, value, rated in ((OVP, volt, self._rated[0]), (OCP, ampere, self._rated[1])):
            if value is None:
                continue
            wanted = min(round(value / rated * FULL_SCALE), HIGHEST_PROTECTION)
            # Reading first saves time if nothing has changed.
            for _ in range(2):
                if int.from_bytes(self._query(number, 2), "big") == wanted:
                    break
                self._send(number, struct.pack(">H", wanted))
            else:
                if int.from_bytes(self._query(number, 2), "big") != wanted:
                    raise Refused("the instrument has not taken over the thresholds for OVP and OCP")

    def switch(self, on: bool) -> None:
        self._take_control(interruptible=on)
        if on and self._tripped():
            # Otherwise the output cannot be switched on again.
            self._send(CONTROL, ACKNOWLEDGE_ALARMS)
        try:
            self._send(CONTROL, OUTPUT_ON if on else OUTPUT_OFF, interruptible=on)
        except Refused:
            if on:
                raise
            # The remote control may have ended in the meantime.
            self._send(CONTROL, REMOTE_ON, interruptible=False)
            self._send(CONTROL, OUTPUT_OFF, interruptible=False)

    def release(self) -> None:
        self._send(CONTROL, REMOTE_OFF)
        self._remote = False

    def _take_control(self, interruptible: bool = True) -> None:
        """The instrument only accepts commands under remote control."""
        if not self._remote:
            self._send(CONTROL, REMOTE_ON, interruptible)
            self._remote = True

    def _tripped(self) -> bool:
        return self._status(ACTUAL_VALUES)[1] & 0xF0 != 0

    def _status(self, number: int) -> tuple[int, int, float, float]:
        """Reads who has access, the status and voltage and current."""
        access, status, volt, ampere = struct.unpack(">BBHH", self._query(number, 6))
        return access, status, volt * self._rated[0] / FULL_SCALE, ampere * self._rated[1] / FULL_SCALE

    def _query_float(self, number: int) -> float:
        return struct.unpack(">f", self._query(number, 4))[0]

    def _query(self, number: int, length: int = 16) -> bytes:
        answer = self._exchange(telegram(QUERY + length - 1, number), number)
        # Texts may be shorter than 16 bytes.
        if length < 16 and len(answer) != length:
            raise Lost(f"the instrument has sent {len(answer)} instead of {length} bytes")
        return answer

    def _send(self, number: int, data: bytes, interruptible: bool = True) -> None:
        self._exchange(telegram(SEND + len(data) - 1, number, data), None, interruptible)

    def _exchange(self, request: bytes, number: int | None, interruptible: bool = True) -> bytes:
        """Sends a telegram until its answer arrives.

        The answer to a command only acknowledges it. Then `number` is None. A
        request to switch off interrupts this. All commands can be repeated.
        """

        def check() -> None:
            if interruptible and self.hurry():
                raise Refused("interrupted by switching off")

        try:
            for _ in range(ATTEMPTS):
                while (rest := self._last_telegram + INTERVAL - time.monotonic()) > 0:
                    check()
                    time.sleep(min(rest, 0.005))
                # Late answers to earlier telegrams.
                self._port.reset_input_buffer()
                self._receiver.clear()
                self._port.write(request)
                self._last_telegram = time.monotonic()
                while time.monotonic() < self._last_telegram + ANSWER_TIMEOUT:
                    check()
                    for found, data in self._receiver.add(self._port.read(max(1, self._port.in_waiting))):
                        if found == ACKNOWLEDGE and data[0] != 0:
                            reason = ERRORS.get(data[0], f"error {data[0]:#04x}")
                            if data[0] in (0x03, 0x04):
                                # Disturbed on its way, so once more.
                                continue
                            raise Refused(f"the instrument has refused the command: {reason}")
                        if found == (ACKNOWLEDGE if number is None else number):
                            return data
        except OSError as error:
            raise Lost(f"the connection is lost: {error}") from error
        raise Lost("the instrument does not answer")


def text(data: bytes) -> str:
    return data.split(b"\0")[0].decode("ascii", "replace").strip()


def fits(port: Any) -> bool:
    """Whether a USB device can be an EA-PS 2000 B. The name is checked later."""
    return port.vid == VENDOR


def main() -> None:
    if sys.argv[1:] == ["list"]:
        from denlab_drivers.serial_port import show

        show(fits, "EA-PS 2000 B")
        return
    driver.main(EaPs2000B)


if __name__ == "__main__":
    main()
