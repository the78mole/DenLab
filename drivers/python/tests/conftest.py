import pytest
from simulated_dps_150 import SimulatedDps150


@pytest.fixture
def instrument():
    simulated = SimulatedDps150()
    yield simulated
    simulated.close()


# Temporary measurement: does the disk or the computer hang?
STALLS = []


def probe(kind, action):
    import time

    while True:
        started = time.monotonic()
        action()
        time.sleep(0.01)
        if (took := time.monotonic() - started) > 0.06:
            STALLS.append(f"TMP {time.strftime('%H:%M:%S')} {kind} {took:.3f}")


def pytest_sessionstart(session):
    import tempfile
    import threading
    from pathlib import Path

    folder = Path(tempfile.mkdtemp())

    def write():
        (folder / "new").write_text("x" * 600)
        (folder / "new").replace(folder / "state")

    threading.Thread(target=probe, args=("disk", write), daemon=True).start()
    threading.Thread(target=probe, args=("sleep", lambda: None), daemon=True).start()


def pytest_runtest_logstart(nodeid, location):
    import time

    if "outputs_of_one" in nodeid:
        STALLS.append(f"TMP {time.strftime('%H:%M:%S')} test starts")


def pytest_terminal_summary(terminalreporter):
    for line in STALLS:
        terminalreporter.write_line(line)
    terminalreporter.write_line(f"TMP {len(STALLS)} lines")
