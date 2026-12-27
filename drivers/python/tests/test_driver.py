"""The parts of the driver that need neither a service nor an instrument."""

from denlab_drivers.driver import Runner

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
