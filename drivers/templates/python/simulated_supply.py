"""The instrument of the template, simulated behind a TCP port.

The driver reaches it with ``port: socket://127.0.0.1:PORT``. CHANGE: let it
behave the way you have measured your instrument, including its quirks.
"""

from __future__ import annotations

import socketserver
import threading


class SimulatedSupply:
    def __init__(self, load: float = 10.0) -> None:
        self.load = load
        self.values = {"VOLT": 20.0, "CURR": 1.0, "VOLT:PROT": 33.0, "CURR:PROT": 5.5}
        self.on = False
        self.tripped = ""
        self.locked = False
        #: Every line that arrived.
        self.received: list[str] = []
        self.silent = False
        self.ignore: str | None = None
        instrument = self

        class Handler(socketserver.StreamRequestHandler):
            def handle(self) -> None:
                try:
                    for line in self.rfile:
                        answer = instrument.answer(line.decode().strip())
                        if answer is not None and not instrument.silent:
                            self.wfile.write(answer.encode() + b"\n")
                except OSError:
                    pass  # The driver has ended. The output stays as it is.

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
        ampere = min(self.values["VOLT"] / self.load, self.values["CURR"])
        return ampere * self.load, ampere

    def protect(self) -> None:
        volt, ampere = self.measure()
        if volt > self.values["VOLT:PROT"]:
            self.on, self.tripped = False, "VOLT"
        elif ampere > self.values["CURR:PROT"]:
            self.on, self.tripped = False, "CURR"

    def answer(self, line: str) -> str | None:
        self.received.append(line)
        command, _, value = line.partition(" ")
        if self.silent or command == self.ignore:
            return None
        if command == "*IDN?":
            return "ExampleCorp,PS-3005,0123456789,1.0"
        if command == "OUTP?":
            return str(int(self.on))
        if command == "MEAS:VOLT?":
            return f"{self.measure()[0]:.3f}"
        if command == "MEAS:CURR?":
            return f"{self.measure()[1]:.4f}"
        if command.endswith(":PROT:TRIP?"):
            return str(int(command.startswith(self.tripped or "-")))
        if command.endswith("?"):
            return f"{self.values[command[:-1]]:.4f}"
        if command == "OUTP":
            self.on = value == "ON"
        elif command == "OUTP:PROT:CLE":
            self.tripped = ""
        elif command in ("SYST:REM", "SYST:LOC"):
            self.locked = command == "SYST:REM"
        else:
            self.values[command] = float(value)
        self.protect()
        return None
