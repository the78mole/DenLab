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
its reaction time comes on top.

| Platform | Transport | Measurement, median / 99 % | Raw data in MB/s | Switch off, maximum of 200 | Switch off behind 500 MiB of raw data | Driver hangs: off after | Service is gone: off after |
| --- | --- | --- | --- | --- | --- | --- | --- |
| linux x86_64 | tcp | 103 µs / 148 µs | 4819 | 68.4 ms | 105 ms | 286 ms | 224 ms |
| linux x86_64 | ipc | 88 µs / 137 µs | 6721 | 15.6 ms | 71 ms | 286 ms | 222 ms |
| linux aarch64 | tcp | 137 µs / 197 µs | 5846 | 0.6 ms | 82 ms | 282 ms | 223 ms |
| linux aarch64 | ipc | 100 µs / 148 µs | 6028 | 0.6 ms | 89 ms | 283 ms | 225 ms |
| macos aarch64 | tcp | 268 µs / 1154 µs | 2587 | 3.5 ms | 126 ms | 356 ms | 238 ms |
| macos aarch64 | ipc | 169 µs / 1203 µs | 247 | 19.9 ms | **2063 ms** | 346 ms | 228 ms |
| windows x86_64 | tcp | 226 µs / 301 µs | 2659 | 1.1 ms | 188 ms | 308 ms | 208 ms |

On all of them, a crash of one driver did not affect the other one, the crashed
driver could be started again, and a driver with another protocol version was
rejected. "Driver hangs" includes 250 ms of waiting for an answer.

## Conclusions

- **ZeroMQ and Protobuf are fast enough.** 5 measurements per second leave
  200 ms for each one; the protocol needs well under 1 ms at the median.
- **TCP on localhost is the transport that works everywhere.** The pyzmq wheel
  for Windows has no ipc, so Python drivers could not connect there. On Linux,
  ipc brings little. TCP is open to every user of the computer, so the service
  needs a way to recognise its drivers.
- **Raw data must not hold up commands.** On macOS with ipc, switching off
  behind raw data took 2063 ms, more than the 500 ms of SAF-012. The trial only
  reports this time, it does not fail. Raw data should get a connection of its
  own, or the driver may only send a limited amount ahead. This is not tried yet.
- **SAF-009 and SAF-010 work with a mock.** A driver that hangs is ended and its
  output switched off within 356 ms. That leaves about 140 ms of the 500 ms for
  a real instrument.
- **A driver must watch the sign of life independently of its instrument.** If
  it waits for a slow instrument in the same thread, it notices too late that
  the service is gone.
- **The Rust crate `zeromq` was sufficient.** It has no encryption (CURVE),
  which matters as soon as drivers connect over the network.
