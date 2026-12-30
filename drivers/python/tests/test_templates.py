"""The templates for drivers with the service and a simulated instrument.

Needs the programs from `cargo build --workspace`. The templates have tests of
their own next to them.

@relation(INS-005, scope=file)
"""

import json
import os
import sys
import threading
import time

import pytest
from test_with_service import PROGRAM, ROOT, Lab, time_until_off

PYTHON = ROOT / "drivers" / "templates" / "python"
sys.path.append(str(PYTHON))

from simulated_supply import SimulatedSupply  # noqa: E402

DRIVERS = {
    "python": [sys.executable, str(PYTHON / "my_supply.py")],
    "rust": [str(PROGRAM.with_name("denlab-my-supply" + PROGRAM.suffix))],
}


@pytest.fixture
def instrument():
    simulated = SimulatedSupply()
    yield simulated
    simulated.close()


@pytest.fixture(params=DRIVERS)
def lab(tmp_path, instrument, request):
    lab = Lab(tmp_path, instrument.port, DRIVERS[request.param])
    yield lab
    lab.run("stop")


def test_operated_with_the_command_line(lab, instrument):
    view = lab.ok("status", "supply")
    assert view["connection"] == "connected", view
    assert (view["info"]["model"], view["info"]["serial_number"]) == ("PS-3005", "0123456789")
    # The 20 V that were on the instrument before are above the limit.
    assert lab.run("on", "supply").returncode == 4
    lab.switch_on()
    assert instrument.on
    assert (instrument.values["VOLT:PROT"], instrument.values["CURR:PROT"]) == (12.0, 1.0)
    state = lab.ok("measure", "supply")["state"]
    assert (state["volt"], state["ampere"]) == (5.0, 0.5)
    lab.ok("release", "supply")
    assert not lab.ok("status", "supply")["state"]["controls_locked"]
    all_off = lab.start("all-off")
    assert time_until_off(instrument) < 0.2
    assert all_off.wait() == 0
    lab.ok("on", "supply")
    lab.ok("stop")
    assert not instrument.on
    assert not instrument.locked


def test_values_are_checked_without_setting_them(lab, instrument):
    """@relation(INS-013, TST-035, scope=function)"""
    file = lab.folder / "denlab.yaml"
    setup = json.loads(file.read_text())
    setup["instruments"]["supply"]["limits"] = {"voltage": "50 V"}
    setup["connections"] = {"vin": ["supply.+", "dut.VIN"], "ground": ["supply.-", "dut.GND"]}
    file.write_text(json.dumps(setup))

    def check(volt):
        event = {"at": "0 s", "voltage": f"{volt} V", "current_limit": "1 A", "output": True}
        signal = {"type": "dc_supply", "hi": "dut.VIN", "lo": "dut.GND", "events": [event]}
        return lab.check({"name": "Test", "steps": [{"name": "On", "duration": "1 s", "signals": {"vin": signal}}]})

    lab.ok("status")
    assert check(30) == {"problem": None, "unchecked": [], "synced": []}
    result = check(31)
    assert result["unchecked"] == []
    assert "31 V is more than the 30 V of the instrument" in result["problem"]
    assert all(line.endswith("?") for line in instrument.received)


def fail_for_a_moment(lab, instrument):
    """The service ends the driver and starts the switch-off function.

    @relation(SAF-010, scope=function)
    """
    instrument.silent = True
    deadline = time.monotonic() + 5
    while lab.ok("status", "supply")["connection"] == "connected":
        assert time.monotonic() < deadline
    # Longer than the first attempt of the function takes.
    time.sleep(0.6)
    instrument.silent = False
    time_until_off(instrument)


def test_switch_off_function_tries_again(lab, instrument):
    lab.switch_on()
    fail_for_a_moment(lab, instrument)


def test_driver_switches_off_without_the_service(lab, instrument):
    service = lab.start("serve")
    deadline = time.monotonic() + 10
    while lab.run("status").returncode or service.poll() is not None:
        assert time.monotonic() < deadline
    lab.switch_on()
    service.kill()
    service.wait()
    assert time_until_off(instrument) < 2


@pytest.mark.skipif(sys.platform != "linux", reason="needs a pseudo terminal that accepts a baud rate")
@pytest.mark.parametrize("driver", DRIVERS)
def test_serial_port(tmp_path, instrument, driver):
    """The other tests use TCP instead of a serial port."""
    import pty

    # The second end stays open, otherwise the first one reports an error as
    # soon as no driver uses the port.
    end, port = pty.openpty()

    def serve():
        with open(end, "rb", buffering=0, closefd=False) as lines:
            buffer = b""
            while data := lines.read(1000):
                *complete, buffer = (buffer + data).split(b"\n")
                for line in complete:
                    if (answer := instrument.answer(line.decode())) is not None:
                        os.write(end, answer.encode() + b"\n")

    threading.Thread(target=serve, daemon=True).start()
    lab = Lab(tmp_path, os.ttyname(port), DRIVERS[driver])
    try:
        lab.switch_on()
        assert instrument.on
        assert lab.ok("measure", "supply")["state"]["volt"] == 5.0
        fail_for_a_moment(lab, instrument)
    finally:
        lab.run("stop")
