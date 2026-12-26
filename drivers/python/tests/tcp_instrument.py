"""Simulated instrument behind a TCP port."""

from __future__ import annotations

import socketserver
import threading


class TcpInstrument:
    """The driver reaches it with ``port: socket://127.0.0.1:PORT``."""

    def __init__(self) -> None:
        instrument = self

        class Handler(socketserver.BaseRequestHandler):
            def handle(self) -> None:
                instrument.serve(self.request)

        class Server(socketserver.ThreadingTCPServer):
            daemon_threads = True
            block_on_close = False

        self.server = Server(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def serve(self, connection) -> None:
        raise NotImplementedError

    @property
    def port(self) -> str:
        return f"socket://127.0.0.1:{self.server.server_address[1]}"

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()
