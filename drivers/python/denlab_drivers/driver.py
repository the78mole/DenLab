"""What every driver in Python has in common.

A driver implements :class:`PowerSupply`, or :class:`PowerSupplies` for several
outputs, and calls :func:`main`. If the outputs can also have a negative voltage or
absorb power, it is :class:`SourceMeasureUnit` or :class:`SourceMeasureUnits`. This
module takes care of the driver protocol, the sign of life and the switch-off
function. ``docs/driver-protocol.md`` describes the rules.

@relation(ARCH-008, ARCH-009, INS-004, SAF-009, scope=file)
"""

from __future__ import annotations

import json
import math
import os
import subprocess
import sys
import threading
import time
from collections import deque
from dataclasses import asdict, dataclass, field
from typing import Any, Callable

PROTOCOL_VERSION = 1
#: Version of a driver whose outputs have names. A service that only knows the
#: first one then rejects the driver.
PROTOCOL_VERSION_OUTPUTS = 2
#: Version of a driver with outputs that DenLab cannot switch.
PROTOCOL_VERSION_SWITCHING = 3
#: Version of a driver with outputs that only switch together (SAF-017).
PROTOCOL_VERSION_TOGETHER = 4
EXIT_REJECTED = 3
#: Values of :attr:`PowerSupplies.COUPLING` and their names in the protocol. Another
#: one is an error, so that no typing mistake switches off a check.
COUPLINGS = {
    "unspecified": "COUPLING_UNSPECIFIED",
    "impossible": "COUPLING_IMPOSSIBLE",
    "detected": "COUPLING_DETECTED",
}

#: Values of :attr:`Ratings.when_off` and their names in the protocol. Another one is
#: an error, so that no typing mistake hides that a battery is short-circuited.
WHEN_OFF = {
    "unknown": "WHEN_OFF_UNSPECIFIED",
    "disconnected": "WHEN_OFF_DISCONNECTED",
    "zero_volt": "WHEN_OFF_ZERO_VOLT",
    "other": "WHEN_OFF_OTHER",
}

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
    #: Only for a :class:`SourceMeasureUnit`: the highest current into ``+`` and the
    #: highest power that the output can absorb. ``min_volt`` can be negative then.
    #:
    #: @relation(INS-022, scope=line)
    max_ampere_in: float | None = None
    max_watt_in: float | None = None
    #: The instrument itself keeps the power below ``max_watt``, for example by
    #: lowering the voltage. Switching off because of too much power does not
    #: count.
    limits_power: bool = False
    #: The only voltages that the output can have, such as 3.3 V and 5 V.
    volts: list[float] = field(default_factory=list)
    #: DenLab cannot set the voltage or the current. The current is then limited
    #: to ``max_ampere``. The driver never gets such a value in ``set``.
    fixed_volt: bool = False
    fixed_ampere: bool = False
    #: The instrument does not measure the voltage or the current.
    unmeasured_volt: bool = False
    unmeasured_ampere: bool = False
    #: The instrument switches the output off by itself above the thresholds for
    #: the current and the power in ``set_protection``. Matters if
    #: ``fixed_ampere`` is stated (SAF-019), and for a :class:`SourceMeasureUnit`:
    #: with ``has_opp``, the service need not assume that a source brings the output
    #: up to the voltage limit while it absorbs power (SAF-025).
    has_ocp: bool = False
    has_opp: bool = False
    #: DenLab cannot switch the output, so it may always be on (SAF-018). This
    #: must be in the ratings of the model. ``switch_all_off`` leaves it out.
    unswitchable: bool = False
    #: Names of the other outputs that the instrument only switches together with
    #: this one (SAF-017). Each of them states all others, in the ratings of the
    #: model. ``switch`` for one of them switches all.
    switched_with: list[str] = field(default_factory=list)
    #: What the output does while it is switched off, a key of :data:`WHEN_OFF`.
    #: DenLab shows it unless it is "disconnected" (SAF-026).
    when_off: str = "unknown"
    #: The output must not be switched on while a voltage from outside is applied to
    #: it. DenLab then refuses this, if the instrument measures the voltage.
    no_external_voltage: bool = False
    #: While the output is switched off, the instrument does not measure the voltage
    #: at the terminals, for example because its relay is open. DenLab then only shows
    #: the restriction.
    unmeasured_when_off: bool = False
    #: Of a source measure unit: while the output absorbs power, the instrument switches
    #: it off by itself below a voltage that ``set_lowest_voltage`` sets (SAF-028).
    has_uvp: bool = False
    #: Of a source measure unit: the driver implements ``hold``, and the instrument has
    #: separate limits for positive and negative voltages then (INS-023, SAF-027).
    holds_current: bool = False


@dataclass
class InstrumentRatings:
    """What applies to all outputs of an instrument together.

    @relation(INS-019, scope=class)
    """

    #: Highest power of all outputs together in watts. ``None``: unknown.
    max_watt: float | None = None
    #: The instrument itself keeps this power below ``max_watt``. Switching off
    #: because of too much power does not count.
    limits_power: bool = False
    #: Terminals of different outputs that are connected inside the instrument,
    #: such as ``[["ch1.-", "ch2.-"]]``.
    connected: list[list[str]] = field(default_factory=list)


@dataclass
class Info:
    manufacturer: str
    model: str
    serial_number: str = ""
    #: The output stays on if the driver loses the connection (SAF-015).
    output_stays_on: bool = True
    #: Ratings of this instrument, if they differ from those of the model. What
    #: is None in them is as for the model, and so are ``fixed_...`` and
    #: ``unmeasured_...`` if they are False. ``limits_power``, ``has_ocp`` and
    #: ``has_opp`` always apply as stated here.
    ratings: Ratings | None = None
    #: The same by name for an instrument with several outputs.
    outputs: dict[str, Ratings] = field(default_factory=dict)
    #: The same for all outputs together. ``limits_power`` applies as stated here.
    instrument: InstrumentRatings | None = None


@dataclass
class Held:
    """A current that an output holds, with limits for the voltage.

    @relation(INS-023, SAF-027, scope=class)
    """

    #: Positive if the current flows out of ``+``.
    ampere: float
    #: The output does not leave these voltages to reach the current. The lowest one is 0
    #: or negative.
    highest_volt: float
    lowest_volt: float


@dataclass
class State:
    """What a power supply reports, in volts and amperes."""

    output_on: bool
    #: ``None`` if DenLab cannot set the value and the instrument does not tell
    #: it, for example which voltage a switch on it selects.
    set_volt: float | None
    set_ampere: float | None
    #: ``None`` if the instrument does not measure it.
    volt: float | None
    ampere: float | None
    #: "CV" or "CC", None if unknown or switched off.
    regulation: str | None = None
    #: "OVP", "OCP", "OPP", "OTP", "UVP" or another name, None if nothing has tripped.
    tripped: str | None = None
    controls_locked: bool = False
    #: When the instrument was read, on the clock time.monotonic().
    read_at: float = field(default_factory=time.monotonic)
    #: Names of the outputs that are coupled with this one now, see
    #: ``PowerSupplies.COUPLING``. Each of them names the others.
    coupled_with: list[str] = field(default_factory=list)
    #: Of a source measure unit that is set to hold a current, also while it is off.
    #: ``set_volt`` and ``set_ampere`` do not count then. "CV" means that it has reached
    #: a limit for the voltage.
    held: Held | None = None


@dataclass
class Config:
    """What the service tells the driver about its instrument."""

    name: str
    connection: dict[str, str] = field(default_factory=dict)
    #: The program runs as switch-off function.
    switch_off: bool = False
    #: Names of the outputs that the setup uses. Empty if it names none.
    outputs: list[str] = field(default_factory=list)

    @classmethod
    def from_environment(cls, switch_off: bool) -> Config:
        text = os.environ.get("DENLAB_DRIVER_CONFIG")
        if text is None:
            sys.exit("DENLAB_DRIVER_CONFIG is not set. The service starts the drivers.")
        values = json.loads(text)
        return cls(values["name"], values.get("connection") or {}, switch_off, values.get("outputs") or [])


class PowerSupply:
    """Driver for a power supply with one output.

    The methods raise :class:`Refused` or :class:`Lost` if they fail. They run
    in a thread of their own, one after the other.

    @relation(INS-001, scope=class)
    """

    #: Class of the instrument in the protocol. Drivers do not change it, they
    #: choose the base class.
    CLASS = "PowerSupply"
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


class SourceMeasureUnit(PowerSupply):
    """Driver for an instrument with one output that can have negative voltages or
    absorb power, or both.

    In :class:`State`, voltage and current have signs: the current is positive if it
    flows out of ``+``. The set current is without a sign and applies to both
    directions.

    @relation(INS-022, scope=class)
    """

    CLASS = "SourceMeasureUnit"

    def set_negative_protection(self, volt: float, ampere: float | None) -> None:
        """Sets the thresholds for negative voltages, without the sign, and for the
        current into ``+``, as far as the instrument has them. With 0 V, no negative
        voltage may appear.

        It runs after :meth:`set_protection`, before the output is switched on.

        @relation(SAF-025, scope=function)
        """
        raise NotImplementedError

    def set_lowest_voltage(self, volt: float) -> None:
        """Sets the voltage, without the sign, below which the instrument switches off
        by itself while the output absorbs power. The service only asks for this if the
        ratings state ``has_uvp``, and only if the setup states a lowest voltage.

        It runs after :meth:`set_negative_protection`, before the output is switched on.

        @relation(SAF-028, scope=function)
        """
        raise NotImplementedError

    def hold(self, held: Held) -> None:
        """From now on, the output holds a current, and :meth:`read` states it in
        ``State.held``. :meth:`set` ends that. The service only asks for this if the
        ratings state ``holds_current``.

        If the lowest voltage is 0 V, it must be as close to it as the instrument allows.
        While the output is on, no value on the way may be outside of the old and the new
        ones.

        @relation(INS-023, SAF-027, scope=function)
        """
        raise NotImplementedError


class PowerSupplies:
    """Driver for a power supply with several outputs. Every output has a name.

    The rules for the methods are the same as in :class:`PowerSupply`.

    @relation(INS-017, scope=class)
    """

    #: Whether the driver notices that outputs are coupled in series, in parallel
    #: or by tracking (INS-021): "detected" if :meth:`read` states them in
    #: ``State.coupled_with``, "impossible" if the instrument cannot couple them.
    #: Otherwise, DenLab shows a warning.
    COUPLING: str = "unspecified"

    #: See :class:`PowerSupply`.
    CLASS = "PowerSupply"

    def __init__(self, config: Config) -> None:
        self.config = config
        #: See :class:`PowerSupply`. It also counts if only one output is to be
        #: switched off.
        self.hurry: Callable[[], bool] = lambda: False

    def checks_values(self) -> bool:
        """Whether :meth:`check` is implemented."""
        return type(self).check is not PowerSupplies.check

    def check(self, output: str, volt: float | None, ampere: float | None) -> None:
        """Raises :class:`Refused` if the instrument would not accept these set
        values. It must not use the instrument.

        @relation(INS-013, scope=function)
        """
        raise NotImplementedError

    def outputs(self) -> dict[str, Ratings | None]:
        """All outputs by name, also those that the setup does not use, with the
        ratings of the model, or None if they are unknown.

        It runs before :meth:`connect` and must not use the instrument.

        @relation(INS-019, scope=function)
        """
        raise NotImplementedError

    def instrument(self) -> InstrumentRatings:
        """What applies to all outputs of the model together.

        It runs before :meth:`connect` and must not use the instrument.

        @relation(INS-019, scope=function)
        """
        return InstrumentRatings()

    def resolution(self, output: str) -> tuple[float, float]:
        """Resolution of the set values in volts and amperes."""
        return (0.001, 0.001)

    def connect(self) -> Info:
        """Opens the connection without changing anything on the instrument."""
        raise NotImplementedError

    def read(self) -> dict[str, State]:
        """The state of all outputs, also those that the setup does not use."""
        raise NotImplementedError

    def set(self, output: str, volt: float | None, ampere: float | None) -> None:
        raise NotImplementedError

    def set_protection(self, output: str, volt: float | None, ampere: float | None, watt: float | None) -> None:
        raise NotImplementedError

    def switch(self, output: str, on: bool) -> None:
        """Switches an output, and with it those in ``Ratings.switched_with``."""
        raise NotImplementedError

    def switch_all_off(self) -> None:
        """Switches off all outputs that can be switched, also those that the
        setup does not use. If one fails, it must still try the others.

        @relation(SAF-016, scope=function)
        """
        raise NotImplementedError

    def release(self) -> None:
        """Unlocks the controls on the instrument."""


class SourceMeasureUnits(PowerSupplies):
    """Like :class:`SourceMeasureUnit`, but with several outputs.

    @relation(INS-022, scope=class)
    """

    CLASS = "SourceMeasureUnit"

    def set_negative_protection(self, output: str, volt: float, ampere: float | None) -> None:
        """See :meth:`SourceMeasureUnit.set_negative_protection`."""
        raise NotImplementedError

    def set_lowest_voltage(self, output: str, volt: float) -> None:
        """See :meth:`SourceMeasureUnit.set_lowest_voltage`."""
        raise NotImplementedError

    def hold(self, output: str, held: Held) -> None:
        """See :meth:`SourceMeasureUnit.hold`."""
        raise NotImplementedError


class Single(SourceMeasureUnits):
    """An instrument with one output, which has no name."""

    def __init__(self, driver: PowerSupply) -> None:
        self.driver = driver
        self.CLASS = driver.CLASS
        super().__init__(driver.config)

    @property
    def hurry(self) -> Callable[[], bool]:
        return self.driver.hurry

    @hurry.setter
    def hurry(self, hurry: Callable[[], bool]) -> None:
        # The driver must not refer to this object. In a cycle, a failed driver
        # would keep its port open, and the switch-off function tries again.
        self.driver.hurry = hurry

    def checks_values(self) -> bool:
        return type(self.driver).check is not PowerSupply.check

    def check(self, output: str, volt: float | None, ampere: float | None) -> None:
        self.driver.check(volt, ampere)

    def outputs(self) -> dict[str, Ratings | None]:
        return {"": self.driver.ratings()}

    def resolution(self, output: str) -> tuple[float, float]:
        return self.driver.RESOLUTION

    def connect(self) -> Info:
        return self.driver.connect()

    def read(self) -> dict[str, State]:
        return {"": self.driver.read()}

    def set(self, output: str, volt: float | None, ampere: float | None) -> None:
        self.driver.set(volt, ampere)

    def set_protection(self, output: str, volt: float | None, ampere: float | None, watt: float | None) -> None:
        self.driver.set_protection(volt, ampere, watt)

    def set_negative_protection(self, output: str, volt: float, ampere: float | None) -> None:
        self.driver.set_negative_protection(volt, ampere)

    def set_lowest_voltage(self, output: str, volt: float) -> None:
        self.driver.set_lowest_voltage(volt)

    def hold(self, output: str, held: Held) -> None:
        self.driver.hold(held)

    def switch(self, output: str, on: bool) -> None:
        self.driver.switch(on)

    def switch_all_off(self) -> None:
        if not unswitchable(self.outputs()):
            self.driver.switch(False)

    def release(self) -> None:
        self.driver.release()


DriverClass = type[PowerSupply] | type[PowerSupplies]


def create(driver_class: DriverClass, config: Config) -> PowerSupplies:
    driver = driver_class(config)
    return driver if isinstance(driver, PowerSupplies) else Single(driver)


def compare(
    driver: PowerSupplies, states: dict[str, State], output: str, volt: float | None, ampere: float | None
) -> None:
    """Compares set values with the ones read back from the instrument.

    @relation(INS-016, scope=function)
    """
    if output not in states:
        raise Refused(f"there is no output {output}")
    state = states[output]
    volt_step, ampere_step = driver.resolution(output)
    for wanted, actual, resolution, unit in (
        (volt, state.set_volt, volt_step, "V"),
        (ampere, state.set_ampere, ampere_step, "A"),
    ):
        # Instruments often calculate with 32 bit, so a little more than half.
        # Not a number: DenLab cannot set it.
        if wanted is None or math.isnan(wanted):
            continue
        if actual is None or not abs(wanted - actual) <= resolution * 0.51:
            found = "an unknown value" if actual is None else f"{actual:g} {unit}"
            raise Refused(f"the instrument is set to {found} instead of {wanted:g} {unit}")


#: Largest difference to 0 V that counts as inaccuracy of the instrument.
AROUND_ZERO = 0.1


def compare_held(driver: PowerSupplies, states: dict[str, State], output: str, wanted: Any) -> None:
    """Compares a set current with the one read back from the instrument.

    @relation(INS-016, SAF-027, scope=function)
    """
    actual = states[output].held if output in states else None
    if actual is None:
        raise Refused("the output is not set to hold a current")
    volt_step, ampere_step = driver.resolution(output)
    for key, resolution, unit in (
        ("ampere", ampere_step, "A"),
        ("highest_volt", volt_step, "V"),
        ("lowest_volt", volt_step, "V"),
    ):
        value, found = getattr(wanted, key), getattr(actual, key)
        # Some instruments cannot set exactly 0 V. The service checks what they report.
        if key == "lowest_volt" and value == 0 and -AROUND_ZERO <= found <= 0:
            continue
        if not abs(value - found) <= resolution * 0.51:
            raise Refused(f"the instrument is set to {found:g} {unit} instead of {value:g} {unit}")


def uncoupled(states: dict[str, State], output: str) -> None:
    """Refuses an output that is coupled with another one: a set value would
    change both, and nobody has checked the limits of the other one.

    @relation(INS-021, scope=function)
    """
    for one, state in states.items():
        for other in state.coupled_with:
            if output in (one, other):
                raise Refused(
                    f"the outputs {one} and {other} are coupled on the instrument. DenLab only "
                    "sets and switches on outputs that are not coupled"
                )


def carry_out(driver: PowerSupplies, name: str, request: Any) -> dict[str, State]:
    """Carries out one request and returns the state of all outputs after it."""

    def value(key: str, request: Any = request) -> float | None:
        return getattr(request, key) if request.HasField(key) else None

    if name == "set":
        volt, ampere = value("volt"), value("ampere")
        if driver.COUPLING == "detected":
            uncoupled(driver.read(), request.output)
        holds = request.HasField("held")
        if driver.CLASS == "SourceMeasureUnit":
            state = driver.read().get(request.output)
            if state is not None and state.output_on and (state.held is not None) != holds:
                raise Refused("the output must be off to change between a set voltage and a set current")
        if holds:
            held = request.held
            driver.hold(request.output, Held(held.ampere, held.highest_volt, held.lowest_volt))
            states = driver.read()
            compare_held(driver, states, request.output, held)
            return states
        driver.set(request.output, volt, ampere)
        states = driver.read()
        if request.output in states and states[request.output].held is not None:
            raise Refused("the output still holds a current")
        compare(driver, states, request.output, volt, ampere)
        return states
    if name == "switch_on":
        # @relation(SAF-003, SAF-017, INS-016, scope=line)
        outputs = [request, *request.together]
        if driver.COUPLING == "detected":
            # The thresholds could change those of the other output too.
            states = driver.read()
            for on in outputs:
                uncoupled(states, on.output)
        for on in outputs:
            ovp, ocp, opp = (value(key, on) for key in ("ovp_volt", "ocp_ampere", "opp_watt"))
            driver.set_protection(on.output, ovp, ocp, opp)
            # @relation(SAF-025, scope=line)
            negative = value("ovp_negative_volt", on)
            if negative is not None:
                driver.set_negative_protection(on.output, negative, value("ocp_in_ampere", on))
            # @relation(SAF-028, scope=line)
            lowest = value("uvp_volt", on)
            if lowest is not None:
                driver.set_lowest_voltage(on.output, lowest)
        states = driver.read()
        for on in outputs:
            uncoupled(states, on.output)
            if on.HasField("held"):
                compare_held(driver, states, on.output, on.held)
                continue
            if on.output in states and states[on.output].held is not None:
                raise Refused("the output is set to hold a current")
            compare(driver, states, on.output, on.set_volt, on.set_ampere)
        driver.switch(request.output, True)
    elif name == "switch_off" and request is not None and request.output:
        driver.switch(request.output, False)
    elif name == "switch_off":
        # @relation(SAF-016, scope=line)
        driver.switch_all_off()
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

    def is_replaced(self, output: str) -> bool:
        """Whether switching off `output` replaces this job. An empty name stands
        for all outputs."""
        if not output:
            return True
        if self.request is None or self.name not in ("set", "switch_on", "switch_off"):
            return False
        # The others would switch on this output again (SAF-017).
        together = self.request.together if self.name == "switch_on" else []
        return output in [self.request.output, *(on.output for on in together)]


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
                output = "" if job.request is None else job.request.output
                replaced = [old.id for old in self._jobs if old.id is not None and old.is_replaced(output)]
                self._jobs = deque(old for old in self._jobs if not old.is_replaced(output))
                self._jobs.appendleft(job)
            else:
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


def unswitchable(outputs: dict[str, Ratings | None]) -> set[str]:
    """Names of the outputs that DenLab cannot switch.

    @relation(SAF-018, scope=function)
    """
    return {name for name, ratings in outputs.items() if ratings is not None and ratings.unswitchable}


def known(value: float | None) -> float:
    """In the messages, "not a number" stands for an unknown value."""
    return math.nan if value is None else value


class Runner:
    """Connects a driver to the service."""

    def __init__(self, driver: PowerSupplies) -> None:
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

    def states(self, states: dict[str, State]) -> dict[str, Any]:
        """The answer with the state of the outputs."""
        messages = [self.state(output, state) for output, state in states.items()]
        if list(states) == [""]:
            return {"power_supply": messages[0]}
        return {"power_supplies": self.pb.PowerSupplyStates(outputs=messages)}

    def state(self, output: str, state: State) -> Any:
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
            "UVP": pb.PROTECTION_UNDER_VOLTAGE,
        }.get(state.tripped, pb.PROTECTION_OTHER)
        held = state.held
        return pb.PowerSupplyState(
            output=output,
            output_on=state.output_on,
            held=None if held is None else pb.HeldCurrent(**asdict(held)),
            set_volt=known(None if held else state.set_volt),
            set_ampere=known(None if held else state.set_ampere),
            volt=known(state.volt),
            ampere=known(state.ampere),
            regulation=regulation,
            tripped=tripped,
            controls_locked=state.controls_locked,
            coupled_with=state.coupled_with,
        )

    def outputs(self, outputs: dict[str, Ratings | None]) -> list[Any]:
        return [self.pb.Output(name=name, ratings=self.ratings(ratings)) for name, ratings in outputs.items()]

    def ratings(self, ratings: Ratings | None) -> Any:
        if ratings is None:
            return None
        return self.pb.Ratings(**asdict(ratings) | {"when_off": WHEN_OFF[ratings.when_off]})

    def instrument(self, ratings: InstrumentRatings | None) -> Any:
        if ratings is None:
            return None
        connected = [self.pb.ConnectedTerminals(terminals=terminals) for terminals in ratings.connected]
        return self.pb.InstrumentRatings(
            max_watt=ratings.max_watt, limits_power=ratings.limits_power, connected=connected
        )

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
            outputs=self.outputs(info.outputs),
            instrument=self.instrument(info.instrument),
        )
        answers.send(self.message(welcome_id, connected=connected))
        while True:
            job = self.queue.next()
            at = None
            try:
                states = carry_out(self.driver, job.name, job.request)
                at = min(state.read_at for state in states.values())
                body = self.states(states)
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
        outputs = self.driver.outputs()
        hello = pb.Hello(
            protocol_version=PROTOCOL_VERSION,
            instrument_class=self.driver.CLASS,
            checks_values=self.driver.checks_values(),
            coupling=COUPLINGS[self.driver.COUPLING],
            instrument=self.instrument(self.driver.instrument()),
        )
        # @relation(ARCH-012, INS-019, scope=line)
        if list(outputs) == [""]:
            hello.MergeFrom(pb.Hello(ratings=self.ratings(outputs[""])))
        else:
            hello.protocol_version = PROTOCOL_VERSION_OUTPUTS
            hello.outputs.extend(self.outputs(outputs))
        if unswitchable(outputs):
            hello.protocol_version = PROTOCOL_VERSION_SWITCHING
        # @relation(SAF-017, scope=line)
        if any(ratings is not None and ratings.switched_with for ratings in outputs.values()):
            hello.protocol_version = PROTOCOL_VERSION_TOGETHER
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


def switch_off(driver_class: DriverClass, config: Config) -> str | None:
    """One attempt, with a connection of its own. Returns why it has failed."""
    try:
        driver = create(driver_class, config)
        driver.connect()
        driver.switch_all_off()
        stay_on = unswitchable(driver.outputs())
        on = [name for name, state in driver.read().items() if state.output_on and name not in stay_on]
        return f"the output {on[0]}".rstrip() + " is still on" if on else None
    except (Refused, Lost) as error:
        return str(error)
    except Exception as error:  # noqa: BLE001
        # This is the last resort, so it must try again after an error in the
        # driver too.
        return repr(error)


def check(driver: PowerSupplies, values: list[dict[str, Any]]) -> list[str | None]:
    """Says for each of the set values why it is not valid."""

    def reason(volt: float | None = None, ampere: float | None = None, output: str = "") -> str | None:
        try:
            driver.check(output, volt, ampere)
        except Refused as error:
            return str(error)
        return None

    return [reason(**each) for each in values]


def main(driver_class: DriverClass) -> None:
    """Runs a driver as a program, see ``docs/driver-protocol.md``.

    @relation(SAF-010, scope=function)
    """
    mode = sys.argv[-1]
    if mode not in ("run", "switch-off", "check"):
        sys.exit("Usage: run | switch-off | check. The service of DenLab starts the drivers.")
    config = Config.from_environment(mode == "switch-off")
    if mode == "check":
        print(json.dumps(check(create(driver_class, config), json.load(sys.stdin))))
        return
    if mode == "switch-off":
        deadline = time.monotonic() + RETRY
        while (reason := switch_off(driver_class, config)) is not None:
            if time.monotonic() > deadline:
                sys.exit(f"{config.name}: switching off failed: {reason}")
            time.sleep(0.01)
        sys.exit(0)
    runner = Runner(create(driver_class, config))
    code = runner.run()
    # Sends what is still waiting, but does not wait for an instrument that
    # hangs in its thread.
    runner.service.close()
    sys.stderr.flush()
    time.sleep(0.05)
    os._exit(code)
