"""Mock driver of the trial: a power supply whose state is a file.

The file stands for the instrument: it keeps its state when the driver ends,
like a real power supply keeps its output on.

    mock_driver.py --endpoint ENDPOINT --name NAME --instrument FILE
    mock_driver.py --switch-off --instrument FILE
"""

import argparse
import os
import sys
import time
from pathlib import Path

PROTOCOL_VERSION = 1
EXIT_REJECTED = 3


def write_state(instrument: Path, on: bool) -> None:
    temporary = instrument.with_suffix(f".{os.getpid()}.tmp")
    temporary.write_text("on" if on else "off")
    # On Windows, replacing fails while the service reads the file.
    for _ in range(100):
        try:
            os.replace(temporary, instrument)
            return
        except PermissionError:
            time.sleep(0.001)
    raise RuntimeError(f"Cannot write {instrument}")


def run(args: argparse.Namespace) -> int:
    # Imported here so that --switch-off starts quickly.
    import zmq

    sys.path.insert(0, str(args.generated))
    from denlab.driver.v1 import driver_pb2 as pb

    socket = zmq.Context.instance().socket(zmq.DEALER)
    socket.setsockopt(zmq.IDENTITY, args.name.encode())
    socket.setsockopt(zmq.LINGER, 200)
    socket.connect(args.endpoint)

    offset = None  # Clock of the service minus own clock, unknown until it has answered.

    def send(message: "pb.ToService", *frames: bytes) -> None:
        message.service_time_ns = 0 if offset is None else max(0, time.monotonic_ns() + offset)
        socket.send_multipart([message.SerializeToString(), *frames], copy=False)

    send(pb.ToService(hello=pb.Hello(protocol_version=args.protocol_version, driver=args.name)))
    on, volt = False, 0.0
    timeout_ms = 5000  # Until the service has answered.
    while True:
        if not socket.poll(timeout_ms):
            # No sign of life of the service (SAF-009).
            write_state(args.instrument, False)
            return 0
        message = pb.ToDriver.FromString(socket.recv())
        offset = message.service_time_ns - time.monotonic_ns()
        body = message.WhichOneof("body")
        if body == "welcome":
            timeout_ms = message.welcome.heartbeat_timeout_ms
        elif body == "reject":
            print(message.reject.reason, file=sys.stderr)
            return EXIT_REJECTED
        elif body == "set_output":
            on, volt = message.set_output.on, message.set_output.volt
            write_state(args.instrument, on)
            send(pb.ToService(reply_to=message.id, done=pb.Done()))
        elif body == "read_measurement":
            measurement = pb.Measurement(output_on=on, volt=volt if on else 0.0, ampere=0.1 if on else 0.0)
            send(pb.ToService(reply_to=message.id, measurement=measurement))
        elif body == "stream_raw":
            chunks, data = message.stream_raw.chunks, bytes(message.stream_raw.chunk_bytes)
            for index in range(chunks):
                chunk = pb.RawChunk(index=index, last=index == chunks - 1)
                send(pb.ToService(reply_to=message.id, raw_chunk=chunk), data)
        elif body == "hang":
            time.sleep(60)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--instrument", type=Path, required=True)
    parser.add_argument("--switch-off", action="store_true")
    parser.add_argument("--endpoint")
    parser.add_argument("--name", default="mock")
    parser.add_argument("--generated", type=Path, default=Path(__file__).parent / "generated")
    parser.add_argument("--protocol-version", type=int, default=PROTOCOL_VERSION)
    args = parser.parse_args()
    if args.switch_off:
        # Runs as a process of its own and needs neither ZeroMQ nor the driver (SAF-010).
        write_state(args.instrument, False)
        return 0
    return run(args)


if __name__ == "__main__":
    sys.exit(main())
