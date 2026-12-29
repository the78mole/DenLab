"""What every driver in Python has in common.

A driver implements :class:`PowerSupply` and calls :func:`main`. This module
takes care of the driver protocol, the sign of life and the switch-off
function. ``docs/driver-protocol.md`` describes the rules.

@relation(ARCH-008, ARCH-009, INS-004, SAF-009, scope=file)
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import threading
import time
from collections import deque
from dataclasses import asdict, dataclass, field
from typing import Any, Callable

PROTOCOL_VERSION = 1
EXIT_REJECTED = 3

#: Seconds until the service has answered the greeting.
WELCOME_TIMEOUT = 10.0
#: Seconds after which the driver starts its switch-off function instead of
#: waiting any longer for its instrument.
OFF_TIMEOUT = 0.5
#: The switch-off function is the last resort, so it tries again for these seconds.
RETRY = 2.0


class Refused(Exception):
    """The instrument answers, but the request was not carried out."""


class Lost(Exception):
    """The instrument does not answer any more."""


@dataclass
class Ratings:
    """What the output can do, in volts, amperes and watts. ``None``: unknown.

    The service rejects set values outside the ratings.

    @relation(INS-019, scope=class)
    """

    min_volt: float | None = None
    max_volt: float | None = None
    max_ampere: float | None = None
    max_watt: float | None = None
    #: The instrument itself keeps the power below ``max_watt``, for example by
    #: lowering the voltage. Switching off because of too much power does not
    #: count.
    limits_power: bool = False


@dataclass
class Info:
    manufacturer: str
    model: str
    serial_number: str = ""
    #: The output stays on if the driver loses the connection (SAF-015).
    output_stays_on: bool = True
    #: Ratings of this instrument, if they differ from those of the model. What
    #: is None in them is as for the model.
    ratings: Ratings | None = None


@dataclass
class State:
    """What a power supply reports, in volts and amperes."""

    output_on: bool
    set_volt: float
    set_ampere: float
    volt: float
    ampere: float
    #: "CV" or "CC", None if unknown or switched off.
    regulation: str | None = None
    #: "OVP", "OCP", "OPP", "OTP" or another name, None if nothing has tripped.
    tripped: str | None = None
    controls_locked: bool = False
    #: When the instrument was read, on the clock time.monotonic().
    read_at: float = field(default_factory=time.monotonic)


@dataclass
class Config:
    """What the service tells the driver about its instrument."""

    name: str
    connection: dict[str, str] = field(default_factory=dict)
    #: The program runs as switch-off function.
    switch_off: bool = False

    @classmethod
    def from_environment(cls, switch_off: bool) -> Config:
        text = os.environ.get("DENLAB_DRIVER_CONFIG")
        if text is None:
            sys.exit("DENLAB_DRIVER_CONFIG is not set. The service starts the drivers.")
        values = json.loads(text)
        return cls(values["name"], values.get("connection") or {}, switch_off)


class PowerSupply:
    """Driver for a power supply with one output.

    The methods raise :class:`Refused` or :class:`Lost` if they fail. They run
    in a thread of their own, one after the other.

    @relation(INS-001, scope=class)
    """

    #: Resolution of the set values in volts and amperes. Values read back may
    #: differ by half of it.
    RESOLUTION = (0.001, 0.001)

    def __init__(self, config: Config) -> None:
        self.config = config
        #: Tells whether a request to switch off is waiting. Methods that wait
        #: longer than some milliseconds should then give up with Refused.
        self.hurry: Callable[[], bool] = lambda: False

    def check(self, volt: float | None, ampere: float | None) -> None:
        """Raises :class:`Refused` if the instrument would not accept these set
        values. This is recommended, but not every driver can do it.

        It runs without :meth:`connect` and must not use the instrument.

        @relation(INS-013, scope=function)
        """
        raise NotImplementedError

    def ratings(self) -> Ratings | None:
        """Ratings of the model, or None if they are unknown.

        It runs before :meth:`connect` and must not use the instrument.

        @relation(INS-019, scope=function)
        """
        return None

    def connect(self) -> Info:
        """Opens the connection without changing anything on the instrument."""
        raise NotImplementedError

    def read(self) -> State:
        raise NotImplementedError

    def set(self, volt: float | None, ampere: float | None) -> None:
        raise NotImplementedError

    def set_protection(self, volt: float | None, ampere: float | None, watt: float | None) -> None:
        raise NotImplementedError

    def switch(self, on: bool) -> None:
        raise NotImplementedError

    def release(self) -> None:
        """Unlocks the controls on the instrument."""


def compare(driver: PowerSupply, state: State, volt: float | None, ampere: float | None) -> None:
    """Compares set values with the ones read back from the instrument.

    @relation(INS-016, scope=function)
    """
    for wanted, actual, resolution, unit in (
        (volt, state.set_volt, driver.RESOLUTION[0], "V"),
        (ampere, state.set_ampere, driver.RESOLUTION[1], "A"),
    ):
        # Instruments often calculate with 32 bit, so a little more than half.
        if wanted is not None and not abs(wanted - actual) <= resolution * 0.51:
            raise Refused(f"the instrument is set to {actual:g} {unit} instead of {wanted:g} {unit}")


def carry_out(driver: PowerSupply, name: str, request: Any) -> State:
    """Carries out one request and returns the state after it."""

    def value(key: str) -> float | None:
        return getattr(request, key) if request.HasField(key) else None

    if name == "set":
        volt, ampere = value("volt"), value("ampere")
        driver.set(volt, ampere)
        state = driver.read()
        compare(driver, state, volt, ampere)
        return state
    if name == "switch_on":
        # @relation(SAF-003, INS-016, scope=line)
        driver.set_protection(value("ovp_volt"), value("ocp_ampere"), value("opp_watt"))
        compare(driver, driver.read(), request.set_volt, request.set_ampere)
        driver.switch(True)
    elif name == "switch_off":
        driver.switch(False)
    elif name in ("release", "stop"):
        driver.release()
    elif name != "read":
        raise Refused(f"unknown request {name}")
    return driver.read()


@dataclass
class Job:
    #: Number of the request, None if the driver itself waits for it.
    id: int | None
    name: str
    request: Any
    done: threading.Event = field(default_factory=threading.Event)
    succeeded: bool = False


class Queue:
    """Requests for the thread of the instrument. Switching off goes first."""

    def __init__(self) -> None:
        self._jobs: deque[Job] = deque()
        self._changed = threading.Condition()

    def add(self, job: Job) -> list[int]:
        """Adds a job. Returns the numbers of the requests that it replaces."""
        replaced = []
        with self._changed:
            if job.name == "switch_off":
                replaced = [old.id for old in self._jobs if old.id is not None]
                self._jobs.clear()
            self._jobs.append(job)
            self._changed.notify()
        return replaced

    def next(self) -> Job:
        with self._changed:
            while not self._jobs:
                self._changed.wait()
            return self._jobs.popleft()

    def off_is_waiting(self) -> bool:
        with self._changed:
            return any(job.name == "switch_off" for job in self._jobs)


class Runner:
    """Connects a driver to the service."""

    def __init__(self, driver: PowerSupply) -> None:
        # Imported here, so that the switch-off function starts quickly.
        import zmq

        from denlab_drivers import driver_pb2

        self.pb = driver_pb2
        self.zmq = zmq
        self.driver = driver
        self.queue = Queue()
        driver.hurry = self.queue.off_is_waiting
        self.connected = False
        #: Own time of the most exact message, and by how much the clock of the
        #: service is ahead then, in ns (ARCH-011).
        self.clock = (0, 0)
        self.context = zmq.Context.instance()
        self.service = self.context.socket(zmq.DEALER)
        self.service.setsockopt(zmq.IDENTITY, os.environ["DENLAB_DRIVER_TOKEN"].encode())
        self.service.setsockopt(zmq.LINGER, 200)
        # A ZeroMQ socket belongs to one thread, so the thread of the
        # instrument passes on its answers through a second one.
        self.answers = self.context.socket(zmq.PULL)
        self.answers.bind("inproc://answers")

    def message(self, reply_to: int, at: float | None = None, **body: Any) -> bytes:
        """`at` is the time that the message is about, otherwise now."""
        own = time.monotonic_ns() if at is None else round(at * 1e9)
        now = max(self.service_time(own), 0)
        return self.pb.ToService(reply_to=reply_to, service_time_ns=now, **body).SerializeToString()

    def service_time(self, own: int) -> int:
        at, ahead = self.clock
        # An old message loses 0.1 %, which is more than two clocks can differ.
        return own + ahead - (own - at) // 1000

    def set_clock(self, service: int, own: int) -> None:
        """A message is always late, sometimes more than the one before. So the
        one that says the latest time is the most exact one. Otherwise the clock
        would jump back, and a new state would look older than the one before."""
        if service > self.service_time(own):
            self.clock = (own, service - own)

    def failed(self, error: Exception) -> dict[str, Any]:
        # Anything unexpected may also have left the connection in disorder.
        lost = not isinstance(error, Refused)
        reason = str(error) if isinstance(error, (Refused, Lost)) else repr(error)
        return {"failed": self.pb.Failed(reason=reason, connection_lost=lost)}

    def state(self, state: State) -> dict[str, Any]:
        pb = self.pb
        regulation = {
            None: pb.REGULATION_UNSPECIFIED,
            "CV": pb.REGULATION_CONSTANT_VOLTAGE,
            "CC": pb.REGULATION_CONSTANT_CURRENT,
        }[state.regulation]
        tripped = {
            None: pb.PROTECTION_UNSPECIFIED,
            "OVP": pb.PROTECTION_OVER_VOLTAGE,
            "OCP": pb.PROTECTION_OVER_CURRENT,
            "OPP": pb.PROTECTION_OVER_POWER,
            "OTP": pb.PROTECTION_OVER_TEMPERATURE,
        }.get(state.tripped, pb.PROTECTION_OTHER)
        return {
            "power_supply": pb.PowerSupplyState(
                output_on=state.output_on,
                set_volt=state.set_volt,
                set_ampere=state.set_ampere,
                volt=state.volt,
                ampere=state.ampere,
                regulation=regulation,
                tripped=tripped,
                controls_locked=state.controls_locked,
            )
        }

    def ratings(self, ratings: Ratings | None) -> Any:
        return None if ratings is None else self.pb.Ratings(**asdict(ratings))

    def operate(self, welcome_id: int) -> None:
        """Thread of the instrument."""
        answers = self.context.socket(self.zmq.PUSH)
        answers.connect("inproc://answers")
        try:
            info = self.driver.connect()
        except Exception as error:  # noqa: BLE001
            answers.send(self.message(welcome_id, **self.failed(error)))
            return
        self.connected = True
        connected = self.pb.Connected(
            manufacturer=info.manufacturer,
            model=info.model,
            serial_number=info.serial_number,
            output_stays_on=info.output_stays_on,
            ratings=self.ratings(info.ratings),
        )
        answers.send(self.message(welcome_id, connected=connected))
        while True:
            job = self.queue.next()
            at = None
            try:
                state = carry_out(self.driver, job.name, job.request)
                at, body = state.read_at, self.state(state)
                job.succeeded = True
            except Exception as error:  # noqa: BLE001
                body = self.failed(error)
            job.done.set()
            if job.id is not None:
                answers.send(self.message(job.id, at, **body))

    def internal(self, name: str) -> bool:
        job = Job(None, name, None)
        self.queue.add(job)
        return job.done.wait(OFF_TIMEOUT) and job.succeeded

    def run(self) -> int:
        zmq, pb = self.zmq, self.pb
        self.service.connect(os.environ["DENLAB_DRIVER_ENDPOINT"])
        hello = pb.Hello(
            protocol_version=PROTOCOL_VERSION,
            instrument_class="PowerSupply",
            checks_values=type(self.driver).check is not PowerSupply.check,
            ratings=self.ratings(self.driver.ratings()),
        )
        self.service.send(pb.ToService(hello=hello).SerializeToString())
        poller = zmq.Poller()
        poller.register(self.service, zmq.POLLIN)
        poller.register(self.answers, zmq.POLLIN)
        limit = WELCOME_TIMEOUT
        last_message = time.monotonic()
        # Everything except the sign of life waits in the thread of the
        # instrument, so an instrument that hangs does not delay this.
        while (remaining := last_message + limit - time.monotonic()) > 0:
            ready = dict(poller.poll(remaining * 1000 + 1))
            if self.answers in ready:
                self.service.send(self.answers.recv())
            if self.service not in ready:
                continue
            message = pb.ToDriver.FromString(self.service.recv())
            last_message = time.monotonic()
            self.set_clock(message.service_time_ns, time.monotonic_ns())
            name = message.WhichOneof("body")
            if name == "welcome":
                limit = message.welcome.heartbeat_timeout_ms / 1000
                threading.Thread(target=self.operate, args=(message.id,), daemon=True).start()
            elif name == "reject":
                self.log(message.reject.reason)
                return EXIT_REJECTED
            elif name == "stop":
                self.internal("stop")
                return 0
            elif name is not None and name != "heartbeat":
                job = Job(message.id, name, getattr(message, name))
                for replaced in self.queue.add(job):
                    error = Refused("replaced by switching off")
                    self.service.send(self.message(replaced, **self.failed(error)))
        self.log("the service does not respond")
        if self.connected:
            self.switch_off_alone()
        return 1

    def switch_off_alone(self) -> None:
        """The service is gone.

        @relation(SAF-009, scope=function)
        """
        if self.internal("switch_off"):
            self.internal("stop")
            return
        # This process still holds the connection. The function waits until it
        # has ended.
        subprocess.Popen([*command_line(), "switch-off"], stdin=subprocess.DEVNULL)

    def log(self, text: str) -> None:
        print(f"{self.driver.config.name}: {text}", file=sys.stderr, flush=True)


def command_line() -> list[str]:
    """Program and arguments of this process, without the mode."""
    return [sys.executable, *sys.orig_argv[1:-1]]


def switch_off(driver_class: type[PowerSupply], config: Config) -> str | None:
    """One attempt, with a connection of its own. Returns why it has failed."""
    driver = driver_class(config)
    try:
        driver.connect()
        driver.switch(False)
        return "the output is still on" if driver.read().output_on else None
    except (Refused, Lost) as error:
        return str(error)


def check(driver: PowerSupply, values: list[dict[str, float]]) -> list[str | None]:
    """Says for each of the set values why it is not valid."""

    def reason(volt: float | None = None, ampere: float | None = None) -> str | None:
        try:
            driver.check(volt, ampere)
        except Refused as error:
            return str(error)
        return None

    return [reason(**each) for each in values]


def main(driver_class: type[PowerSupply]) -> None:
    """Runs a driver as a program, see ``docs/driver-protocol.md``.

    @relation(SAF-010, scope=function)
    """
    mode = sys.argv[-1]
    if mode not in ("run", "switch-off", "check"):
        sys.exit("Usage: run | switch-off | check. The service of DenLab starts the drivers.")
    config = Config.from_environment(mode == "switch-off")
    if mode == "check":
        print(json.dumps(check(driver_class(config), json.load(sys.stdin))))
        return
    if mode == "switch-off":
        deadline = time.monotonic() + RETRY
        while (reason := switch_off(driver_class, config)) is not None:
            if time.monotonic() > deadline:
                sys.exit(f"{config.name}: switching off failed: {reason}")
            time.sleep(0.01)
        sys.exit(0)
    driver = driver_class(config)
    runner = Runner(driver)
    code = runner.run()
    # Sends what is still waiting, but does not wait for an instrument that
    # hangs in its thread.
    runner.service.close()
    sys.stderr.flush()
    time.sleep(0.05)
    os._exit(code)
