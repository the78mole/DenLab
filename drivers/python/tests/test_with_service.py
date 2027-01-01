"""Service and drivers together, with simulated instruments.

Needs the program `denlab` from `cargo build`, or its path in DENLAB.

@relation(INS-004, INS-010, INS-015, scope=file)
"""

import itertools
import json
import os
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

import pytest
import two_outputs
from denlab_drivers.fnirsi_dps_150 import SET
from simulated_dps_150 import SimulatedDps150
from simulated_ea_ps import SimulatedEaPs

ROOT = Path(__file__).parents[3]
DRIVER = [sys.executable, "-m", "denlab_drivers.fnirsi_dps_150"]
PROGRAM = Path(os.environ.get("DENLAB") or ROOT / "target" / "debug" / ("denlab.exe" if os.name == "nt" else "denlab"))


NEXT = itertools.count(os.getpid() * 8)


def free_port():
    """A port for the service. The operating system must not choose it: it could
    give the same port to a driver before the service starts. It chooses from
    32768 on Linux and from 49152 on Windows and macOS."""
    for _ in range(1000):
        port = 20_000 + next(NEXT) % 12_000
        with socket.socket() as free:
            try:
                free.bind(("127.0.0.1", port))
            except OSError:
                continue
            return port
    raise RuntimeError("no free port")


class Lab:
    def __init__(self, folder, port, driver):
        self.folder = folder
        self.environment = {
            **os.environ,
            "DENLAB_PORT": str(free_port()),
            "DENLAB_STATE_DIR": str(folder / "state"),
        }
        self.environment.pop("DENLAB_SETUP", None)
        setup = {
            "instruments": {
                "supply": {
                    "class": "PowerSupply",
                    "driver": driver,
                    "connection": {"port": port},
                    "limits": {"voltage": "12 V", "current": "1 A", "power": "10 W"},
                }
            }
        }
        (folder / "denlab.yaml").write_text(json.dumps(setup))

    def start(self, *arguments):
        return subprocess.Popen([PROGRAM, *arguments], cwd=self.folder, env=self.environment)

    def wait_for_service(self):
        address = ("127.0.0.1", int(self.environment["DENLAB_PORT"]))
        deadline = time.monotonic() + 10
        while True:
            try:
                return socket.create_connection(address, timeout=1).close()
            except OSError:
                assert time.monotonic() < deadline, "the service does not start"
                time.sleep(0.02)

    def run(self, *arguments):
        return subprocess.run(
            [PROGRAM, "--json", *arguments], cwd=self.folder, env=self.environment, capture_output=True, text=True
        )

    def ok(self, *arguments):
        result = self.run(*arguments)
        # The whole answer, because pytest shortens a long value.
        assert result.returncode == 0, f"{arguments}: {result.stdout}{result.stderr}"
        return json.loads(result.stdout)

    def check(self, test):
        """What the editor asks after every change of a test."""
        request = urllib.request.Request(
            f"http://127.0.0.1:{self.environment['DENLAB_PORT']}/api/v1/test/check",
            json.dumps(test).encode(),
            {"Content-Type": "application/json"},
        )
        with urllib.request.urlopen(request) as answer:
            return json.load(answer)

    def switch_on(self):
        self.ok("set", "supply", "--voltage", "5 V", "--current", "1 A")
        self.ok("on", "supply")


@pytest.fixture(params=[SimulatedDps150, SimulatedEaPs])
def instrument(request):
    simulated = request.param()
    yield simulated
    simulated.close()


ONLY_DPS_150 = pytest.mark.parametrize("instrument", [SimulatedDps150], indirect=True)


@pytest.fixture
def lab(tmp_path, instrument):
    lab = Lab(tmp_path, instrument.port, [sys.executable, "-m", instrument.MODULE])
    yield lab
    lab.run("stop")


@pytest.fixture
def state():
    """File of the made-up instrument. In the memory where possible: the disk of a
    build computer sometimes hangs for longer than switching off may take."""
    memory = Path("/dev/shm")
    with tempfile.TemporaryDirectory(dir=memory if os.access(memory, os.W_OK) else None) as folder:
        yield Path(folder) / "state.json"


def time_until_off(instrument, limit=5.0):
    started = time.monotonic()
    while instrument.on:
        assert time.monotonic() - started < limit, "the output is still on"
        time.sleep(0.001)
    return time.monotonic() - started


def test_operated_with_the_command_line(lab, instrument):
    view = lab.ok("status", "supply")
    assert view["connection"] == "connected", view
    if isinstance(instrument, SimulatedDps150):
        assert view["info"]["model"] == "DPS-150"
        # The voltage that it can reach with its supply.
        assert (view["ratings"]["max_volt"], view["ratings"]["max_watt"]) == (20, 150)
    else:
        assert view["info"]["model"] == "PS 2084-10B"
    # The values that were on the instrument before are above the limits.
    assert lab.run("on", "supply").returncode == 4
    lab.switch_on()
    assert instrument.on
    # @relation(SAF-003, scope=line)
    assert instrument.protection == pytest.approx((12.0, 1.0, 10.0)[: len(instrument.protection)], abs=0.002)
    state = lab.ok("measure", "supply")["state"]
    assert (state["volt"], state["ampere"]) == pytest.approx((5.0, 0.5), abs=0.002)
    assert state["regulation"] == "CV"
    lab.ok("off", "supply")
    assert not instrument.on


@ONLY_DPS_150
@pytest.mark.parametrize("connected", [True, False])
def test_values_are_checked_without_setting_them(tmp_path, instrument, connected):
    """@relation(INS-013, TST-035, scope=function)"""
    lab = Lab(tmp_path, instrument.port if connected else "socket://127.0.0.1:1", DRIVER)
    # The instrument could reach 30 V. Otherwise, less applies while it is connected.
    instrument.supply = 30.5
    file = tmp_path / "denlab.yaml"
    setup = json.loads(file.read_text())
    supply = setup["instruments"]["supply"]
    supply["limits"] = {"voltage": "50 V"}
    # One driver only has `check`, the other one only the ratings.
    without = (
        "from denlab_drivers.driver import PowerSupply, main; from denlab_drivers.fnirsi_dps_150 import Dps150; "
        "main(type('Without', (Dps150,), {{'{0}': PowerSupply.{0}}}))"
    )
    setup["instruments"]["other"] = {
        **supply,
        "driver": [sys.executable, "-c", without.format("check")],
        "connection": {"port": "socket://127.0.0.1:1"},
    }
    supply["driver"] = [sys.executable, "-c", without.format("ratings")]
    setup["connections"] = {"a": ["supply.+", "dut.A"], "b": ["other.+", "dut.B"]}
    setup["connections"]["ground"] = ["supply.-", "other.-", "dut.GND"]
    file.write_text(json.dumps(setup))

    def check(signals="AB", **changed):
        on = {"at": "0 s", "voltage": "5 V", "current_limit": "1 A", "output": True}
        events = [on, {"at": "1 s", **changed}]
        signals = {hi: {"type": "dc_supply", "hi": f"dut.{hi}", "lo": "dut.GND", "events": events} for hi in signals}
        return lab.check({"name": "Test", "steps": [{"name": "On", "duration": "2 s", "signals": signals}]})

    try:
        lab.ok("status")
        assert check(voltage="30 V") == {"problem": None, "unchecked": ["other"]}
        reason = 'step "On": signal "A": at 1 s: supply: 31 V is more than the 30 V of the instrument'
        assert check("A", voltage="31 V") == {"problem": reason, "unchecked": []}
        # The service knows the ratings, also if the driver cannot check values.
        # @relation(INS-019, scope=line)
        only_other = check("B", voltage="31 V")
        assert "other: 31 V is more than the 30 V" in only_other["problem"]
        assert only_other["unchecked"] == ["other"]
        assert "6 A is more than the 5.1 A" in check(current_limit="6 A")["problem"]
        assert not [entry for entry in instrument.received if entry[0] == SET]
    finally:
        lab.run("stop")


@ONLY_DPS_150
def test_ratings_of_the_actual_instrument_apply(tmp_path, instrument):
    """@relation(INS-019, scope=function)"""
    variant = tmp_path / "variant.py"
    variant.write_text(
        "from dataclasses import replace\n"
        "from denlab_drivers.driver import Ratings, main\n"
        "from denlab_drivers.fnirsi_dps_150 import Dps150\n"
        "class Variant(Dps150):\n"
        "    def connect(self):\n"
        "        return replace(super().connect(), ratings=Ratings(max_volt=4.0))\n"
        "main(Variant)\n"
    )
    lab = Lab(tmp_path, instrument.port, [sys.executable, str(variant)])
    try:
        ratings = lab.ok("status", "supply")["ratings"]
        assert (ratings["max_volt"], ratings["max_watt"]) == (4.0, 150.0)
        lab.ok("set", "supply", "--voltage", "4 V")
        result = lab.run("set", "supply", "--voltage", "5 V")
        assert result.returncode == 4
        assert "more than the 4 V of the instrument" in result.stdout + result.stderr
    finally:
        lab.run("stop")


def test_outputs_of_one_instrument(tmp_path, state):
    """@relation(INS-017, SAF-009, SAF-016, MOD-014, scope=function)"""
    lab = Lab(tmp_path, "", [sys.executable, str(Path(__file__).with_name("two_outputs.py"))])
    file = tmp_path / "denlab.yaml"
    setup = json.loads(file.read_text())
    supply = setup["instruments"]["supply"]
    del supply["limits"]
    supply["connection"] = {"port": str(state)}
    supply["outputs"] = {"ch2": {"limits": {"voltage": "5 V"}}}
    setup["connections"] = {"a": ["supply.ch2.+", "dut.A"], "ground": ["supply.ch2.-", "dut.GND"]}
    file.write_text(json.dumps(setup))

    def on():
        outputs = two_outputs.load(state).items()
        return [name for name, output in outputs if output["output_on"] and name != "always"]

    try:
        service = lab.start("serve")
        lab.wait_for_service()
        view = lab.ok("status", "supply.ch2")
        # @relation(INS-019, scope=line)
        assert (view["ratings"]["max_ampere"], view["total_watt"]) == (3, 40)
        lab.ok("set", "supply.ch2", "--voltage", "5 V", "--current", "1 A")
        assert lab.ok("on", "supply.ch2")["state"]["volt"] == 5
        # Only the connected instrument has said that "always" has 28.8 W. The
        # second time, the old voltage is unknown.
        # @relation(INS-019, scope=line)
        for volt in (5.0, None):
            outputs = two_outputs.load(state)
            outputs["ch2"]["set_volt"] = volt
            two_outputs.store(state, outputs, suffix=".changed")
            result = lab.run("set", "supply.ch2", "--voltage", "5 V", "--current", "3 A")
            assert result.returncode == 4, result
            assert "supply.always 28.8 W" in result.stdout + result.stderr
        lab.ok("set", "supply.ch2", "--voltage", "5 V", "--current", "1 A")
        events = [{"at": "0 s", "voltage": "4 V", "current_limit": "1 A", "output": True}]
        signal = {"type": "dc_supply", "hi": "dut.A", "lo": "dut.GND", "events": events}
        test = {"name": "Test", "steps": [{"name": "On", "duration": "2 s", "signals": {"A": signal}}]}
        assert "ch2 only has 3.3 V and 5 V" in lab.check(test)["problem"]
        # Somebody switches on the other output on the instrument itself.
        outputs = two_outputs.load(state)
        outputs["ch1"]["output_on"] = True
        two_outputs.store(state, outputs, suffix=".changed")
        warnings = lab.ok("measure", "supply.ch2")["warnings"]
        assert "ch1 is on" in warnings[0]
        # @relation(SAF-018, scope=line)
        assert "always may be on: DenLab cannot switch it" in warnings[1]
        # @relation(INS-021, scope=line)
        assert "cannot tell whether outputs are coupled" in warnings[2]
        lab.ok("off", "supply.ch2")
        assert on() == ["ch1"]
        results = lab.ok("all-off")
        assert results["not_switchable"] == ["supply.always"]
        # Otherwise, the driver was ended.
        assert results["outputs"][0]["detail"] == "confirmed by the instrument"
        assert on() == []
        # @relation(INS-021, scope=line)
        events[0]["voltage"], test["steps"][0]["duration"] = "5 V", "0.2 s"
        (tmp_path / "test.yaml").write_text(json.dumps(test))
        for arguments in (["test", "run", "test.yaml", "--real"], ["on", "supply.ch2"]):
            result = lab.run(*arguments)
            assert result.returncode == 0, result.stdout + result.stderr
            assert "supply.ch2: The driver cannot tell whether outputs are coupled" in result.stderr
        service.kill()
        service.wait()
        deadline = time.monotonic() + 5
        while on():
            assert time.monotonic() < deadline, "an output is still on"
            time.sleep(0.01)
    finally:
        lab.run("stop")


@pytest.mark.parametrize("output", ["", "ch1"])
def test_source_measure_unit(tmp_path, state, output):
    """@relation(INS-022, SAF-025, SAF-003, SAF-028, scope=function)"""
    driver = [sys.executable, str(Path(__file__).with_name("unit.py")), *([output] if output else [])]
    lab = Lab(tmp_path, "", driver)
    file = tmp_path / "denlab.yaml"
    setup = json.loads(file.read_text())
    unit = setup["instruments"]["supply"]
    limits = {"voltage": "12 V", "negative_voltage": "5 V", "current": "2 A", "current_in": "1 A"}
    limits |= {"lowest_voltage": "4 V", "allow": ["not_disconnected_when_off"]}
    unit |= {"class": "SourceMeasureUnit", "limits": limits, "connection": {"port": str(state)}}
    name = "supply"
    if output:
        unit["outputs"] = {output: {"limits": unit.pop("limits")}}
        name = f"supply.{output}"
    file.write_text(json.dumps(setup))
    try:
        ratings = lab.ok("status", name)["ratings"]
        assert (ratings["min_volt"], ratings["max_ampere_in"], ratings["max_watt_in"]) == (-10, 3, 12)
        assert ratings["when_off"] == "zero_volt"
        for volt, reason in (("-6 V", "limit"), ("13 V", "limit")):
            result = lab.run("set", name, "--voltage", volt)
            assert result.returncode == 4, result
            assert reason in result.stdout + result.stderr
        lab.ok("set", name, "--voltage", "-5 V", "--current", "1 A")
        view = lab.ok("on", name)["state"]
        assert (view["volt"], view["ampere"], view["watt"]) == (-5, 0.5, -2.5)
        written = json.loads(state.read_text())
        assert (written["negative_protection"], written["lowest_voltage"]) == ([5, 1], 4)
        lab.ok("off", name)
        # @relation(INS-023, SAF-027, scope=line)
        view = lab.ok("hold", name, "--current", "1.5 A", "--highest-voltage", "6 V")["state"]
        assert view["held"] == {"ampere": 1.5, "highest_volt": 6, "lowest_volt": 0}
        assert view["set_volt"] is None
        assert lab.ok("on", name)["state"]["volt"] == 6
        assert lab.ok("hold", name, "--current", "1 A")["state"]["held"]["ampere"] == 1
        assert lab.run("set", name, "--voltage", "1 V", "--current", "1 A").returncode == 4
        lab.ok("off", name)
        assert lab.ok("set", name, "--voltage", "1 V", "--current", "1 A")["state"]["held"] is None
        # The setup must not call it a mere power supply: nobody would check the
        # current into "+".
        lab.run("stop")
        unit["class"] = "PowerSupply"
        for limits in (unit.get("limits"), unit.get("outputs", {}).get(output, {}).get("limits")):
            for limit in ("negative_voltage", "current_in", "lowest_voltage", "allow") if limits else ():
                del limits[limit]
        file.write_text(json.dumps(setup))
        view = lab.ok("status", name)
        assert view["connection"] == "rejected"
        assert "SourceMeasureUnit" in view["error"]
    finally:
        lab.run("stop")


def test_output_with_a_fixed_voltage(tmp_path, state):
    """@relation(INS-018, SAF-019, scope=function)"""
    lab = Lab(tmp_path, "", [sys.executable, str(Path(__file__).with_name("two_outputs.py"))])
    file = tmp_path / "denlab.yaml"
    setup = json.loads(file.read_text())
    supply = setup["instruments"]["supply"]
    del supply["limits"]
    supply["connection"] = {"port": str(state)}
    supply["outputs"] = {"aux": {"limits": {"voltage": "5 V", "current": "2 A"}}}
    setup["connections"] = {}

    def start(**limits):
        supply["outputs"]["aux"]["limits"].update(limits)
        file.write_text(json.dumps(setup))

    try:
        start()
        view = lab.ok("on", "supply.aux")
        values = [view["state"][name] for name in ("set_volt", "set_ampere", "volt", "ampere", "watt")]
        assert values == [None, 2, None, None, None]
        assert view["state"]["output_on"]
        assert ["always may be on" in warning for warning in view["warnings"]] == [True, False]
        assert two_outputs.load(state)["aux"]["output_on"]
        # Nobody knows whether 5 V is selected.
        result = lab.run("set", "supply.aux", "--voltage", "5 V")
        assert result.returncode == 4
        assert "DenLab cannot set the voltage" in result.stdout + result.stderr
        lab.ok("off", "supply.aux")
        lab.run("stop")
        # The switch may be at 5 V.
        start(voltage="4 V")
        result = lab.run("on", "supply.aux")
        assert result.returncode == 4
        assert "5 V is above the limit of 4 V" in result.stdout + result.stderr
        assert not two_outputs.load(state)["aux"]["output_on"]
    finally:
        lab.run("stop")


def test_outputs_that_only_switch_together(tmp_path, state):
    """@relation(SAF-017, scope=function)"""
    lab = Lab(tmp_path, "", [sys.executable, str(Path(__file__).with_name("two_outputs.py"))])
    file = tmp_path / "denlab.yaml"
    setup = json.loads(file.read_text())
    supply = setup["instruments"]["supply"]
    del supply["limits"]
    supply["connection"] = {"port": str(state)}
    supply["outputs"] = {"left": {"limits": {"voltage": "20 V"}}, "right": {"limits": {"voltage": "5 V"}}}
    setup["connections"] = {}
    file.write_text(json.dumps(setup))

    def on():
        return [two_outputs.load(state)[name]["output_on"] for name in ("left", "right")]

    try:
        lab.ok("set", "supply.left", "--voltage", "6 V", "--current", "1 A")
        lab.ok("set", "supply.right", "--voltage", "5 V", "--current", "1 A")
        assert lab.ok("on", "supply.right")["state"]["volt"] == 5
        assert on() == [True, True]
        lab.ok("off", "supply.left")
        assert on() == [False, False]
    finally:
        lab.run("stop")


def test_released_controls(lab, instrument):
    """@relation(INS-012, scope=function)"""
    lab.switch_on()
    assert not lab.ok("release", "supply")["state"]["controls_locked"]
    # Longer than the driver goes without reading.
    for _ in range(6):
        time.sleep(0.3)
        view = lab.ok("measure", "supply")
        assert (view["connection"], view["state"]["output_on"]) == ("connected", True)
    lab.ok("off", "supply")
    assert not instrument.on


def test_all_outputs_off_in_time(lab, instrument):
    """@relation(SAF-010, SAF-012, scope=function)"""
    lab.switch_on()
    all_off = lab.start("all-off")
    normal = time_until_off(instrument)
    assert all_off.wait() == 0

    print(f"off after {normal * 1000:.0f} ms")
    assert normal < 0.2


def test_switch_off_function_when_the_driver_was_ended(lab, instrument):
    """@relation(SAF-007, SAF-010, scope=function)"""
    lab.switch_on()
    # The instrument is silent until the driver counts as failed. Then the
    # switch-off function tries it again with a connection of its own.
    instrument.silent = True
    deadline = time.monotonic() + 5
    while lab.ok("status", "supply")["connection"] == "connected":
        assert time.monotonic() < deadline
    instrument.silent = False
    time_until_off(instrument)


def test_driver_switches_off_without_the_service(lab, instrument):
    """@relation(SAF-009, scope=function)"""
    service = lab.start("serve")
    # Every other command would start a service itself, which then has the port.
    lab.wait_for_service()
    lab.switch_on()
    assert service.poll() is None
    time.sleep(1.5)
    assert instrument.on
    service.kill()
    service.wait()
    assert 0.5 < time_until_off(instrument) < 2


def test_stopping_switches_off_and_releases(lab, instrument):
    """@relation(SAF-013, scope=function)"""
    lab.switch_on()
    lab.ok("stop")
    assert not instrument.on
    assert not instrument.session


def test_generated_messages_are_current(tmp_path):
    """After a change of the schema, ``generate.sh`` updates them."""
    from grpc_tools import protoc

    schema = ROOT / "proto" / "denlab" / "driver" / "v1"
    assert protoc.main(["protoc", f"-I{schema}", f"--python_out={tmp_path}", "driver.proto"]) == 0
    published = ROOT / "drivers" / "python" / "denlab_drivers" / "driver_pb2.py"
    assert (tmp_path / "driver_pb2.py").read_text() == published.read_text()


@ONLY_DPS_150
@pytest.mark.parametrize("events", ["", ", {at: 0.2 s, output: false}"])
def test_protection_that_trips_right_before_the_end_of_a_test(lab, instrument, events):
    """@relation(TST-006, TST-010, SAF-003, scope=function)"""
    setup = lab.folder / "denlab.yaml"
    dut = {"dut": {"name": "Board"}}
    connections = {"connections": {"vin": ["supply.+", "dut.VIN"], "ground": ["supply.-", "dut.GND"]}}
    setup.write_text(json.dumps({**json.loads(setup.read_text()), **dut, **connections}))
    first = "{at: 0 s, voltage: 5 V, current_limit: 1 A, output: true}"
    signal = f"{{type: dc_supply, hi: dut.VIN, lo: dut.GND, events: [{first}{events}]}}"
    test = f"name: Ends\nsteps: [{{name: On, duration: 0.4 s, signals: {{vin: {signal}}}}}]\n"
    (lab.folder / "ends.yaml").write_text(test)
    lab.ok("test", "run", "ends.yaml", "--real")
    instrument.trips_at_the_end = True
    result = lab.run("test", "run", "ends.yaml", "--real")
    assert "OVP has switched off the output of supply" in result.stdout + result.stderr
    assert result.returncode != 0
    assert not instrument.on
