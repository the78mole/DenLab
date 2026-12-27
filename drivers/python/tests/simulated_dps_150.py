"""DPS-150 behind a TCP port, for ``port: socket://127.0.0.1:PORT``.

It behaves the way the real instrument was measured: set values are not
acknowledged, some requests get no answer, nothing answers without a session,
measurements arrive without a request, a protection that has tripped does not
trip again until it is reset, and the output stays on when the connection ends.
"""

from __future__ import annotations

import socketserver
import struct
import threading
import time

from denlab_drivers.fnirsi_dps_150 import FROM_INSTRUMENT, GET, SESSION, SET, TO_INSTRUMENT, frame

FLOATS = {0xC1: 4, 0xC2: 8, 0xD1: 76, 0xD2: 80, 0xD3: 84}


class SimulatedDps150:
    def __init__(self, load: float = 10.0) -> None:
        self.load = load
        #: Voltage of the USB-C supply. Only voltages 0.2 V below it are possible,
        #: but the instrument takes over any other value too.
        self.supply = 20.2
        self.values = {0xC1: 20.0, 0xC2: 1.0, 0xD1: 30.0, 0xD2: 5.1, 0xD3: 150.0}
        self.on = False
        self.tripped = 0
        #: Switching off and then on resets a trip after 0.3 s.
        self.can_reset = False
        self.reset_time = float("inf")
        self.session = False
        self.model = b"DPS-150"
        #: Every frame that arrived: command, register, data.
        self.received: list[tuple[int, int, bytes]] = []
        self.answers = 0
        #: Every n-th request gets no answer.
        self.forget_every = 7
        self.silent = False
        self.ignore_set = False
        #: A protection trips right before the output is switched off.
        self.trips_at_the_end = False
        instrument = self

        class Handler(socketserver.BaseRequestHandler):
            def handle(self) -> None:
                instrument.serve(self.request)

        class Server(socketserver.ThreadingTCPServer):
            daemon_threads = True
            block_on_close = False

        self.server = Server(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    @property
    def port(self) -> str:
        return f"socket://127.0.0.1:{self.server.server_address[1]}"

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()

    def measure(self) -> tuple[float, float]:
        if not self.on:
            return 0.0, 0.0
        ampere = min(self.values[0xC1] / self.load, self.values[0xC2])
        return ampere * self.load, ampere

    def everything(self) -> bytes:
        data = bytearray(139)
        volt, ampere = self.measure()
        struct.pack_into("<f", data, 0, self.supply)
        struct.pack_into("<3f", data, 12, volt, ampere, volt * ampere)
        for register, offset in FLOATS.items():
            struct.pack_into("<f", data, offset, self.values[register])
        struct.pack_into("<2f", data, 111, self.supply - 0.2, 5.1)
        data[107] = self.on
        data[108] = self.tripped
        data[109] = volt >= self.values[0xC1] - 0.001
        return bytes(data)

    def serve(self, connection) -> None:
        connection.settimeout(0.05)
        buffer, pushed = b"", time.monotonic()
        while True:
            try:
                if time.monotonic() - pushed > 0.6 and self.session and not self.silent:
                    pushed = time.monotonic()
                    volt, ampere = self.measure()
                    data = struct.pack("<3f", volt, ampere, volt * ampere)
                    connection.sendall(frame(FROM_INSTRUMENT, GET, 0xC3, data))
                buffer += (received := connection.recv(1000))
                if not received:
                    return
            except TimeoutError:
                continue
            except OSError:
                return
            while len(buffer) >= 4 and len(buffer) >= 5 + buffer[3]:
                assert buffer[0] == TO_INSTRUMENT
                length = buffer[3]
                assert sum(buffer[2 : 4 + length]) & 0xFF == buffer[4 + length]
                command, register, data = buffer[1], buffer[2], buffer[4 : 4 + length]
                buffer = buffer[5 + length :]
                self.received.append((command, register, data))
                if self.silent:
                    continue
                answer = self.answer(command, register, data)
                self.answers += 1
                if answer is not None and self.answers % self.forget_every:
                    try:
                        connection.sendall(frame(FROM_INSTRUMENT, GET, register, answer))
                    except OSError:
                        return

    def protect(self) -> None:
        if self.on and time.monotonic() > self.reset_time:
            self.tripped, self.reset_time = 0, float("inf")
        if self.on and not self.tripped and self.measure()[0] > self.values[0xD1]:
            self.on, self.tripped, self.can_reset = False, 1, False

    def answer(self, command: int, register: int, data: bytes) -> bytes | None:
        self.protect()
        if command == SESSION:
            self.session = data == b"\1"
        elif not self.session:
            return None
        elif command == SET and register == 0xDB:
            on = data == b"\1"
            if on and self.can_reset:
                self.reset_time = time.monotonic() + 0.3
            if self.on and not on and self.trips_at_the_end:
                self.on, self.tripped = False, 1
            self.can_reset = not on and not self.on
            self.on = on
            return data
        elif command == SET and not self.ignore_set:
            self.values[register] = struct.unpack("<f", data)[0]
        elif command == GET:
            return {0xDB: bytes([self.on]), 0xDE: self.model, 0xFF: self.everything()}[register]
        return None
