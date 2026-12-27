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
import time
from pathlib import Path

import pytest
from simulated_dps_150 import SimulatedDps150
from simulated_ea_ps import SimulatedEaPs

ROOT = Path(__file__).parents[3]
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

    def run(self, *arguments):
        return subprocess.run(
            [PROGRAM, "--json", *arguments], cwd=self.folder, env=self.environment, capture_output=True, text=True
        )

    def ok(self, *arguments):
        result = self.run(*arguments)
        assert result.returncode == 0, result
        return json.loads(result.stdout)

    def switch_on(self):
        self.ok("set", "supply", "--voltage", "5 V", "--current", "1 A")
        self.ok("on", "supply")


@pytest.fixture(params=[SimulatedDps150, SimulatedEaPs])
def instrument(request):
    simulated = request.param()
    yield simulated
    simulated.close()


@pytest.fixture
def lab(tmp_path, instrument):
    lab = Lab(tmp_path, instrument.port, [sys.executable, "-m", instrument.MODULE])
    yield lab
    lab.run("stop")


def time_until_off(instrument, limit=5.0):
    started = time.monotonic()
    while instrument.on:
        assert time.monotonic() - started < limit, "the output is still on"
        time.sleep(0.001)
    return time.monotonic() - started


def test_operated_with_the_command_line(lab, instrument):
    view = lab.ok("status", "supply")
    assert view["connection"] == "connected", view
    assert view["info"]["model"] in ("DPS-150", "PS 2084-10B")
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
    deadline = time.monotonic() + 10
    while lab.run("status").returncode or service.poll() is not None:
        assert time.monotonic() < deadline
    lab.switch_on()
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
