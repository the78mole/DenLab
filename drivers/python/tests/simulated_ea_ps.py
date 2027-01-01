"""EA-PS 2084-10B behind a TCP port.

It behaves the way the programming guide describes it: it only accepts
commands under remote control, does not answer telegrams that follow each other
too fast, and needs an acknowledgement after an alarm.
"""

from __future__ import annotations

import struct
import time

from tcp_instrument import TcpInstrument

VOLT, AMPERE = 84.0, 10.0


class SimulatedEaPs(TcpInstrument):
    MODULE = "denlab_drivers.ea_ps_2000_b"

    def __init__(self, load: float = 10.0) -> None:
        self.load = load
        #: Raw values of OVP, OCP and the set values.
        self.raw = {38: 28160, 39: 28160, 50: 6400, 51: 2560}
        self.model = b"PS 2084-10B\0"
        self.on = False
        self.session = False
        self.alarm = 0
        self.locked = False
        self.silent = False
        self.ignore_set = False
        #: Every telegram that arrived: start byte, object, data.
        self.received: list[tuple[int, int, bytes]] = []
        self.too_fast = 0
        super().__init__()

    @property
    def set_values(self) -> tuple[float, float]:
        return self.raw[50] * VOLT / 25600, self.raw[51] * AMPERE / 25600

    @property
    def protection(self) -> tuple[float, ...]:
        return self.raw[38] * VOLT / 25600, self.raw[39] * AMPERE / 25600

    def measure(self) -> tuple[float, float]:
        if not self.on:
            return 0.0, 0.0
        volt, limit = self.set_values
        ampere = min(volt / self.load, limit)
        return ampere * self.load, ampere

    def protect(self) -> None:
        volt, ampere = self.measure()
        for bit, value, threshold in ((0x10, volt, self.protection[0]), (0x20, ampere, self.protection[1])):
            if value > threshold + 0.01:
                self.on, self.alarm = False, self.alarm | bit

    def serve(self, connection) -> None:
        connection.settimeout(0.05)
        buffer, last = b"", 0.0
        while True:
            try:
                if not (received := connection.recv(1000)):
                    return
            except TimeoutError:
                continue
            except OSError:
                return
            buffer += received
            while len(buffer) >= 5:
                sends = buffer[0] >= 0xC0
                end = 5 + ((buffer[0] & 0x0F) + 1 if sends else 0)
                if len(buffer) < end:
                    break
                assert buffer[0] & 0x30 == 0x30 and buffer[1] == 0
                assert sum(buffer[: end - 2]) == int.from_bytes(buffer[end - 2 : end], "big")
                start, number, data = buffer[0], buffer[2], buffer[3 : end - 2]
                buffer = buffer[end:]
                self.received.append((start, number, data))
                # A little less than 50 ms, because the network is not exact.
                fast, last = time.monotonic() - last < 0.04, time.monotonic()
                self.too_fast += fast
                if self.silent or fast:
                    continue
                error = self.command(number, data) if sends else 0
                answer = (0xFF, bytes([error])) if sends else (number, self.answer(number))
                content = bytes([0x80 + len(answer[1]) - 1, 0, answer[0]]) + answer[1]
                try:
                    connection.sendall(content + sum(content).to_bytes(2, "big"))
                except OSError:
                    return

    def command(self, number: int, data: bytes) -> int:
        if number == 54 and data[0] == 0x10:
            if self.locked:
                return 0x0F
            self.session = data[1] == 0x10
        elif not self.session:
            return 0x09
        elif number == 54 and data == b"\x0a\x0a":
            self.alarm = 0
        elif number == 54:
            assert data[0] == 0x01
            self.on = data[1] == 1 and not self.alarm
        elif not self.ignore_set:
            value = int.from_bytes(data, "big")
            if value > (28160 if number < 50 else 25600):
                return 0x30
            self.raw[number] = value
        self.protect()
        return 0

    def answer(self, number: int) -> bytes:
        if number in (71, 72):
            volt, ampere = self.measure() if number == 71 else self.set_values
            constant_current = 0x04 if self.on and self.measure()[0] < self.set_values[0] - 0.001 else 0
            status = self.on | constant_current | self.alarm
            return struct.pack(
                ">BBHH", self.session, status, round(volt / VOLT * 25600), round(ampere / AMPERE * 25600)
            )
        if number in self.raw:
            return self.raw[number].to_bytes(2, "big")
        return {
            0: self.model,
            1: b"1234560001\0",
            2: struct.pack(">f", VOLT),
            3: struct.pack(">f", AMPERE),
        }[number]
