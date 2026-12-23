# Trial: driver protocol

> 🇩🇪 Deutsche Fassung: [README_de.md](README_de.md)

A service in Rust talks to mock drivers in Python over ZeroMQ, with messages in
Protobuf. The trial checks the proposals ARCH-008, ARCH-009, SAF-009, SAF-010
and SAF-012. It is not part of DenLab: the core does not depend on it.

## Run

```sh
python -m venv .venv && . .venv/bin/activate
pip install -r driver/requirements.txt
mkdir -p driver/generated
python -m grpc_tools.protoc -Iproto --python_out=driver/generated proto/denlab/driver/v1/driver.proto
PYTHON=python cargo run --release --locked -- tcp   # or: ipc
```

## Results

GitHub runners, 23 December 2026, one run each. No real instrument is involved:
its reaction time comes on top. The trial fails if a measurement takes longer
than 200 ms (OPS-007) or a limit of SAF-012 is exceeded.

| Platform | Transport | Measurement, median / 99 % | Raw data in MB/s | Off behind 500 MiB of raw data | All off: working driver | All off: hanging drivers | Service is gone: off after |
| --- | --- | --- | --- | --- | --- | --- | --- |
| linux x86_64 | tcp | 72 µs / 133 µs | 7362 | 69 ms | 2 ms | 233 ms | 221 ms |
| linux x86_64 | ipc | 65 µs / 124 µs | 5624 | 92 ms | 2 ms | 236 ms | 222 ms |
| linux aarch64 | tcp | 124 µs / 186 µs | 6316 | 81 ms | 2 ms | 231 ms | 223 ms |
| linux aarch64 | ipc | 96 µs / 139 µs | 5651 | 85 ms | 3 ms | 229 ms | 226 ms |
| macos aarch64 | tcp | 192 µs / 509 µs | 5387 | 107 ms | 2 ms | 266 ms | 240 ms |
| macos aarch64 | ipc | 152 µs / 1012 µs | 354 | 246 ms (*) | 2 ms | 252 ms | 240 ms |
| windows x86_64 | tcp | 229 µs / 310 µs | 2575 | 265 ms (*) | 15 ms | 269 ms | 240 ms |

(*) The driver did not confirm within 200 ms, so the service ended it and
started its switch-off function.

"All off" runs with three drivers. One works, one hangs, and one hangs with a
full queue. The time of the hanging ones includes 200 ms of waiting for an
answer. On all platforms, the crash of one driver did not affect the other one,
the crashed driver could be started again, and a driver with another protocol
version was rejected.

## Conclusions

- **ZeroMQ and Protobuf are fast enough.** 5 measurements per second leave
  200 ms for each one; the protocol needs well under 1 ms at the median.
- **TCP on localhost is the transport that works everywhere.** The pyzmq wheel
  for Windows has no ipc, so Python drivers cannot connect there. On Linux, ipc
  brings little.
- **The service must recognise its drivers.** Every user of the computer can
  open a TCP connection to it. The trial does not check who connects. This has
  to be solved before real instruments are connected.
- **Raw data can hold up commands.** On macOS with ipc, a driver needed up to
  2063 ms to switch off behind raw data. The switch-off function keeps the limit,
  but it costs the driver and the rest of its data. Raw data should get a
  connection of its own, or the driver may only send a limited amount ahead.
  This is not tried yet.
- **SAF-009 and SAF-010 work with a mock.** At most 269 of the 500 ms were used,
  so about 230 ms are left for a real instrument.
- **A driver must watch the sign of life independently of its instrument.** If
  it waits for a slow instrument in the same thread, it notices too late that
  the service is gone.
- **The Rust crate `zeromq` was sufficient, with care.** While its `send` waits
  for a full queue, it holds a lock that other drivers may need too. In 4 of 60
  local runs, a working driver was therefore switched off too late. The service
  must not wait in `send`; with that, it did not happen in 400 local runs. The
  crate keeps up to 100,000 messages for each driver and has no encryption
  (CURVE), which matters as soon as drivers connect over the network.
