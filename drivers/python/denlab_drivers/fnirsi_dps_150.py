"""Driver for the power supply FNIRSI DPS-150 (0 to 30 V, 5 A, 150 W).

The instrument is connected with its Micro-USB socket. The USB-C socket only
supplies it.

The manufacturer does not publish the protocol. This driver follows the
description by the project cho45/fnirsi-dps-150 (MIT license) and own
measurements on the instrument. A frame consists of a direction, a command, a
register, the length of the data, the data and a checksum.

@relation(INS-015, scope=file)
"""

from __future__ import annotations

import contextlib
import math
import struct
import sys
import time
from dataclasses import replace
from typing import Any

from denlab_drivers import driver
from denlab_drivers.driver import Info, Lost, Ratings, Refused, State

TO_INSTRUMENT, FROM_INSTRUMENT = 0xF1, 0xF0
GET, SET, SESSION = 0xA1, 0xB1, 0xC1

SET_VOLT, SET_AMPERE = 0xC1, 0xC2
OVP, OCP, OPP = 0xD1, 0xD2, 0xD3
OUTPUT, MODEL, EVERYTHING = 0xDB, 0xDE, 0xFF

#: Highest set values in volts and amperes.
HIGHEST_SET = (30.0, 5.1)
#: Highest power in watts. More trips OPP, so the instrument does not limit it.
HIGHEST_POWER = 150.0
#: Highest thresholds of the instrument for OVP, OCP and OPP.
HIGHEST_PROTECTION = (30.0, 5.1, HIGHEST_POWER)
PROTECTIONS = (None, "OVP", "OCP", "OPP", "OTP", "LVP", "REP")

#: The answer usually comes after 20 ms. Sometimes there is none.
ANSWER_TIMEOUT = 0.1
ATTEMPTS = 5
#: Without a session the instrument does not answer. Seconds between two short
#: sessions for reading while the controls are released.
RELEASED_INTERVAL = 1.0
#: Seconds until an old trip must have disappeared after switching on. The
#: instrument needs 0.3 s.
RESET_TIMEOUT = 0.6
MODEL_NAME = "DPS-150"


def frame(direction: int, command: int, register: int, data: bytes) -> bytes:
    content = bytes([register, len(data)]) + data
    return bytes([direction, command]) + content + bytes([sum(content) & 0xFF])


class Receiver:
    """Finds the frames in the received bytes."""

    def __init__(self) -> None:
        self._buffer = bytearray()

    def add(self, data: bytes) -> list[tuple[int, bytes]]:
        """Returns register and data of every complete frame."""
        self._buffer += data
        frames = []
        while (start := self._buffer.find(FROM_INSTRUMENT)) >= 0:
            del self._buffer[:start]
            if len(self._buffer) < 4:
                return frames
            end = 5 + self._buffer[3]
            known = self._buffer[1] in (GET, SET, SESSION)
            if known and len(self._buffer) < end:
                return frames
            content = bytes(self._buffer[2 : end - 1])
            if known and sum(content) & 0xFF == self._buffer[end - 1]:
                frames.append((content[0], content[2:]))
                del self._buffer[:end]
            else:
                # Not the start of a frame, but the same byte somewhere else.
                del self._buffer[0]
        self._buffer.clear()
        return frames


class Dps150(driver.PowerSupply):
    RESOLUTION = (0.01, 0.001)

    def __init__(self, config: driver.Config) -> None:
        super().__init__(config)
        self._port: Any = None
        self._receiver = Receiver()
        self._session = False
        self._last: State | None = None
        #: Highest set values that the instrument reports at the moment.
        self._highest: tuple[float, float] | None = None

    def ratings(self) -> Ratings:
        return Ratings(0.0, *HIGHEST_SET, HIGHEST_POWER)

    def check(self, volt: float | None, ampere: float | None) -> None:
        self._check(volt, ampere, HIGHEST_SET, "of the instrument")

    def _check(self, volt: float | None, ampere: float | None, highest: tuple[float, float], of: str) -> None:
        for value, limit, unit in zip((volt, ampere), highest, "VA"):
            # The instrument calculates with 32 bit. A limit that is not a number
            # allows nothing.
            if value is not None and not value <= limit + 1e-5:
                raise Refused(f"{value:g} {unit} is more than the {limit:.4g} {unit} {of}")

    def connect(self) -> Info:
        from denlab_drivers.serial_port import open_port

        self._port, serial_number = open_port(self.config, fits, baudrate=9600, timeout=0.01, write_timeout=0.5)
        self._open_session()
        model = self._get(MODEL).rstrip(b"\0").decode("ascii", "replace")
        # Many instruments with a chip of the same manufacturer have the same
        # USB identification.
        if model != MODEL_NAME:
            raise Lost(f"the instrument is a {model!r} and not a {MODEL_NAME}")
        info = Info("FNIRSI", model, serial_number, output_stays_on=True)
        if not self.config.switch_off:
            self._read()
            # Rounded down, because the voltage of the supply moves a little.
            # @relation(INS-019, scope=line)
            volt = self._highest[0]
            if 0 < volt < HIGHEST_SET[0]:
                info.ratings = Ratings(max_volt=math.floor(volt * 10 + 1e-4) / 10)
        return info

    def read(self) -> State:
        if self._session:
            return self._read()
        if self._last is None or time.monotonic() - self._last.read_at >= RELEASED_INTERVAL:
            self._open_session()
            self.release()
        return self._last

    def _read(self) -> State:
        values = self._get(EVERYTHING)
        if len(values) < 119:
            raise Lost(f"the instrument has sent {len(values)} instead of 139 bytes")
        set_volt, set_ampere, volt, ampere = struct.unpack_from("<4f", values, 4)
        self._highest = struct.unpack_from("<2f", values, 111)
        on = values[107] == 1
        tripped = values[108]
        self._last = State(
            output_on=on,
            set_volt=set_volt,
            set_ampere=set_ampere,
            volt=volt,
            ampere=ampere,
            regulation=("CV" if values[109] else "CC") if on else None,
            tripped=PROTECTIONS[tripped] if tripped < len(PROTECTIONS) else "other",
            controls_locked=self._session,
        )
        return self._last

    def set(self, volt: float | None, ampere: float | None) -> None:
        """Sets the values that the instrument can reach at the moment.

        The instrument takes over any value, even 40 V, and reads it back. The
        voltage it can reach is 0.2 V below that of the USB-C supply.

        @relation(INS-016, scope=function)
        """
        if self._highest is None:
            self._open_session()
            self._read()
        # Before the session, which locks the buttons.
        self._check(volt, ampere, self._highest, "that the instrument can reach with its supply")
        self._open_session()
        self._set_floats([(SET_VOLT, 4, 0.006, volt), (SET_AMPERE, 8, 0.0006, ampere)])

    def set_protection(self, volt: float | None, ampere: float | None, watt: float | None) -> None:
        self._open_session()
        wanted = [
            None if value is None else min(value, highest)
            for value, highest in zip((volt, ampere, watt), HIGHEST_PROTECTION)
        ]
        self._set_floats(list(zip((OVP, OCP, OPP), (76, 80, 84), (0.006, 0.006, 0.06), wanted)))

    def switch(self, on: bool) -> None:
        """Switches the output.

        As long as the instrument reports a protection that has tripped, it
        does not trip again: with an OVP of 4 V, it kept 5 V at the output. After
        switching off and on, the report disappears and the protection works. So
        the output only stays on without such a report.

        @relation(SAF-003, scope=function)
        """
        self._open_session()
        if not on:
            self._switch(False)
            return
        if self._read().tripped:
            self._switch(False)
        deadline = time.monotonic() + RESET_TIMEOUT
        try:
            self._switch(True)
            while (state := self._read()).tripped and state.output_on:
                if time.monotonic() > deadline:
                    raise Refused(f"the instrument still reports {state.tripped} and does not protect in this state")
        except Refused:
            self._switch(False)
            raise
        except Lost:
            # Without waiting for an answer: the service ends the driver and
            # uses the switch-off function.
            with contextlib.suppress(Lost):
                self._send(SET, OUTPUT, b"\0")
            raise

    def _switch(self, on: bool) -> None:
        self._send(SET, OUTPUT, bytes([on]))
        for _ in range(ATTEMPTS):
            answer = self._get(OUTPUT, interruptible=on)
            if answer[:1] == bytes([on]):
                return
            time.sleep(0.01)
            # A command may get lost like an answer. Only switching off is
            # repeated: a protection may have switched off again already.
            if not on:
                self._send(SET, OUTPUT, b"\0")
        raise Refused(f"the output did not switch {'on' if on else 'off'}")

    def release(self) -> None:
        self._last = replace(self._read(), controls_locked=False)
        self._send(SESSION, 0, b"\0")
        self._session = False

    def _open_session(self) -> None:
        if not self._session:
            self._send(SESSION, 0, b"\1")
            self._session = True

    def _set_floats(self, values: list[tuple[int, int, float, float | None]]) -> None:
        """Sets registers and reads them back.

        `values` holds register, offset in the whole state, tolerance and value.

        The instrument does not acknowledge set values. The caller only
        compares voltage and current, so this checks the thresholds too.

        @relation(INS-016, scope=function)
        """
        wanted = [entry for entry in values if entry[3] is not None]
        for _ in range(ATTEMPTS):
            for register, _, _, value in wanted:
                self._send(SET, register, struct.pack("<f", value))
            state = self._get(EVERYTHING)
            if all(
                abs(struct.unpack_from("<f", state, offset)[0] - value) < tolerance
                for _, offset, tolerance, value in wanted
            ):
                return
        raise Refused("the instrument has not taken over the set values")

    def _send(self, command: int, register: int, data: bytes) -> None:
        try:
            self._port.write(frame(TO_INSTRUMENT, command, register, data))
        except OSError as error:
            raise Lost(f"the connection is lost: {error}") from error

    def _get(self, register: int, interruptible: bool = True) -> bytes:
        """Reads a register. A request to switch off interrupts this."""
        for _ in range(ATTEMPTS):
            self._send(GET, register, b"\0")
            deadline = time.monotonic() + ANSWER_TIMEOUT
            answer = None
            while answer is None and time.monotonic() < deadline:
                if interruptible and self.hurry():
                    raise Refused("interrupted by switching off")
                try:
                    received = self._port.read(max(1, self._port.in_waiting))
                except OSError as error:
                    raise Lost(f"the connection is lost: {error}") from error
                for found, data in self._receiver.add(received):
                    if found == register:
                        # The last one: earlier ones may be from before.
                        answer = data
            if answer is not None:
                return answer
        raise Lost("the instrument does not answer")


def fits(port: Any) -> bool:
    """Whether a USB device can be a DPS-150. The name is checked later."""
    return (port.vid, port.pid) == (0x2E3C, 0x5740)


def main() -> None:
    if sys.argv[1:] == ["list"]:
        from serial.tools import list_ports

        from denlab_drivers.serial_port import describe

        found = [port for port in list_ports.comports() if fits(port)]
        print(describe(found) if found else "No DPS-150 found")
        return
    driver.main(Dps150)


if __name__ == "__main__":
    main()
