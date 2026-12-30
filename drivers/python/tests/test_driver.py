"""The parts of the driver that need neither a service nor an instrument."""

from types import SimpleNamespace

import pytest
from denlab_drivers import driver_pb2 as pb
from denlab_drivers.driver import (
    Config,
    Held,
    Job,
    PowerSupplies,
    PowerSupply,
    Queue,
    Refused,
    Runner,
    SourceMeasureUnit,
    State,
    carry_out,
    create,
    switch_off,
)

SECOND = 1_000_000_000


def test_clock_does_not_go_back_after_a_late_message():
    """@relation(ARCH-011, scope=function)"""
    runner = Runner.__new__(Runner)
    runner.clock = (0, 0)
    runner.set_clock(100 * SECOND, own=SECOND)
    before = runner.service_time(2 * SECOND)
    # It took 50 ms longer than the first one.
    runner.set_clock(round(100.95 * SECOND), own=2 * SECOND)
    assert runner.service_time(2 * SECOND) == before
    # A better one counts, and so does an old one if the clocks differ.
    runner.set_clock(102 * SECOND, own=3 * SECOND - 1000)
    assert runner.service_time(3 * SECOND) >= 102 * SECOND
    runner.set_clock(round(201.95 * SECOND), own=103 * SECOND)
    assert runner.service_time(103 * SECOND) == round(201.95 * SECOND)


def test_switching_off_one_output_does_not_replace_requests_for_others():
    """@relation(INS-017, SAF-016, scope=function)"""
    queue = Queue()
    for number, name, output in ((1, "set", "ch1"), (2, "set", "ch2")):
        queue.add(Job(number, name, SimpleNamespace(output=output)))
    queue.add(Job(3, "read", SimpleNamespace()))
    assert queue.add(Job(4, "switch_off", SimpleNamespace(output="ch1"))) == [1]
    assert queue.next().id == 4
    assert queue.add(Job(5, "switch_off", SimpleNamespace(output=""))) == [2, 3]
    assert queue.next().id == 5
    # @relation(SAF-017, scope=line)
    ch2 = SimpleNamespace(output="ch2")
    queue.add(Job(6, "switch_on", SimpleNamespace(output="ch1", together=[ch2])))
    queue.add(Job(7, "switch_on", SimpleNamespace(output="ch3", together=[])))
    assert queue.add(Job(8, "switch_off", ch2)) == [6]


def test_the_switch_off_function_survives_errors_in_the_driver():
    """@relation(SAF-010, scope=function)"""

    class Broken(PowerSupply):
        def connect(self):
            raise OSError("the port is busy")

    # A reason means that it is tried again.
    assert "the port is busy" in switch_off(Broken, Config("supply"))


def test_coupled_outputs_are_neither_set_nor_switched_on():
    """@relation(INS-021, scope=function)"""

    class Coupled(PowerSupplies):
        COUPLING = "detected"
        coupled_with = ["ch2"]
        done = []

        def read(self):
            off = {"output_on": False, "set_volt": 5.0, "set_ampere": 1.0, "volt": 0.0, "ampere": 0.0}
            return {"ch1": State(**off, coupled_with=self.coupled_with), "ch2": State(**off), "ch3": State(**off)}

        def set(self, output, volt, ampere):
            self.done.append(("set", output))

        def set_protection(self, output, volt, ampere, watt):
            self.done.append(("set_protection", output))

        def switch(self, output, on):
            self.done.append(("switch", output, on))

    driver = Coupled(Config("supply"))
    # Also through an output that switches together with a coupled one.
    together = pb.SwitchOn(output="ch3", set_volt=5, set_ampere=1)
    together.together.add(output="ch2", set_volt=5, set_ampere=1)
    refused = [("switch_on", together)]
    for output in ("ch1", "ch2"):
        refused.append(("set", pb.Set(output=output, volt=5)))
        refused.append(("switch_on", pb.SwitchOn(output=output, set_volt=5, set_ampere=1)))
    for name, request in refused:
        with pytest.raises(Refused, match="ch1 and ch2 are coupled"):
            carry_out(driver, name, request)
    assert not driver.done
    carry_out(driver, "switch_off", pb.SwitchOff(output="ch1"))
    carry_out(driver, "set", pb.Set(output="ch3", volt=5))
    assert driver.done == [("switch", "ch1", False), ("set", "ch3")]


class Holding(SourceMeasureUnit):
    """It accepts everything, and its lowest voltage is never quite 0 V."""

    on = False
    held = None

    def read(self):
        return State(self.on, 1.0, 1.0, 0.0, 0.0, held=self.held)

    def set(self, volt, ampere):
        self.held = None

    def hold(self, held):
        self.held = Held(held.ampere, held.highest_volt, held.lowest_volt - 0.05)

    def set_protection(self, volt, ampere, watt):
        pass

    def switch(self, on):
        self.on = on


def test_mode_does_not_change_while_the_output_is_on():
    """@relation(INS-023, SAF-027, scope=function)"""
    driver = create(Holding, Config("smu"))
    voltage = pb.Set(volt=1, ampere=1)
    current = pb.Set(held=pb.HeldCurrent(ampere=1, highest_volt=5))
    nan = float("nan")
    voltage_on = pb.SwitchOn(set_volt=1, set_ampere=1)
    current_on = pb.SwitchOn(set_volt=nan, set_ampere=nan, held=current.held)
    for first, on, second, other in (
        (voltage, voltage_on, current, current_on),
        (current, current_on, voltage, voltage_on),
    ):
        carry_out(driver, "set", first)
        with pytest.raises(Refused, match="set to hold a current"):
            carry_out(driver, "switch_on", other)
        assert carry_out(driver, "switch_on", on)[""].output_on
        with pytest.raises(Refused, match="must be off"):
            carry_out(driver, "set", second)
        carry_out(driver, "switch_off", pb.SwitchOff())
    # The instrument takes the values, but goes on holding the current.
    driver.driver.held = Held(1, 5, 0)
    driver.driver.set = lambda volt, ampere: None
    with pytest.raises(Refused, match="still holds a current"):
        carry_out(driver, "set", voltage)
    # Only next to 0 V, the instrument may differ.
    with pytest.raises(Refused, match="instead of -1 V"):
        carry_out(driver, "set", pb.Set(held=pb.HeldCurrent(ampere=1, highest_volt=5, lowest_volt=-1)))
