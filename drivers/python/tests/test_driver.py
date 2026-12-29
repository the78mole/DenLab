"""The parts of the driver that need neither a service nor an instrument."""

from types import SimpleNamespace

from denlab_drivers.driver import Config, Job, PowerSupply, Queue, Runner, switch_off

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
