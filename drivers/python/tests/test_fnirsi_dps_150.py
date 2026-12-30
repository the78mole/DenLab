"""Driver for the DPS-150 with a simulated instrument.

@relation(INS-015, INS-006, scope=file)
"""

import contextlib
import math
import time
from types import SimpleNamespace

import pytest
from denlab_drivers import fnirsi_dps_150, serial_port
from denlab_drivers.driver import Config, Lost, Refused
from denlab_drivers.fnirsi_dps_150 import FROM_INSTRUMENT, GET, SESSION, SET, Dps150, Receiver, frame


def connect(instrument, **options) -> Dps150:
    driver = Dps150(Config("supply", {"port": instrument.port}, **options))
    driver.info = driver.connect()
    return driver


def test_frames_as_measured_on_the_instrument():
    assert frame(0xF1, SESSION, 0, b"\1") == bytes.fromhex("f1c100010102")
    assert frame(0xF1, SESSION, 0, b"\0") == bytes.fromhex("f1c100010001")


def test_receiver_finds_frames_between_other_bytes():
    first, second = frame(FROM_INSTRUMENT, GET, 0xDB, b"\1"), frame(FROM_INSTRUMENT, GET, 0xDE, b"DPS-150")
    data = b"\x00\xf0\x12" + first + b"\xf0\xa1\x01\x01\x01\xff" + second
    expected = [(0xDB, b"\1"), (0xDE, b"DPS-150")]
    assert Receiver().add(data) == expected
    receiver = Receiver()
    assert [found for byte in data for found in receiver.add(bytes([byte]))] == expected


def test_connecting_and_reading_change_nothing(instrument):
    """@relation(SAF-011, SAF-015, scope=function)"""
    instrument.on = True
    driver = connect(instrument)
    assert driver.info.model == "DPS-150"
    assert driver.info.output_stays_on
    for _ in range(10):
        state = driver.read()
    assert (state.output_on, state.set_volt, state.set_ampere) == (True, 20.0, 1.0)
    assert (state.volt, state.ampere, state.regulation) == (10.0, 1.0, "CC")
    assert not [entry for entry in instrument.received if entry[0] == SET]


def test_values_are_set_and_read_back(instrument):
    """@relation(INS-016, scope=function)"""
    driver = connect(instrument)
    driver.set(5.0, 0.1)
    state = driver.read()
    assert (round(state.set_volt, 3), round(state.set_ampere, 4)) == (5.0, 0.1)
    driver.set(None, 0.2)
    assert round(driver.read().set_volt, 3) == 5.0
    instrument.ignore_set = True
    with pytest.raises(Refused):
        driver.set(6.0, None)


def test_only_values_that_the_supply_allows_are_set(instrument):
    """The instrument itself takes over any value.

    @relation(INS-016, scope=function)
    """
    driver = connect(instrument)
    driver.set(20.0, 5.1)
    for values in (20.1, None), (None, 5.2):
        with pytest.raises(Refused, match="can reach"):
            driver.set(*values)
    state = driver.read()
    assert (round(state.set_volt, 3), round(state.set_ampere, 3)) == (20.0, 5.1)
    instrument.supply = 12.0
    time.sleep(0.01)
    driver.read()
    with pytest.raises(Refused, match="more than the 11.8 V"):
        driver.set(12.0, None)
    # The buttons stay unlocked.
    driver.release()
    with pytest.raises(Refused, match="can reach"):
        driver.set(20.1, None)
    time.sleep(0.05)
    assert not instrument.session


@pytest.mark.parametrize(
    ("supply", "volt"), [(20.0, 19.8), (19.995, 19.7), (20.24, 20.0), (30.5, None), (0.2, None), (math.nan, None)]
)
def test_reachable_voltage_is_stated_when_connecting(instrument, supply, volt):
    """@relation(INS-019, scope=function)"""
    instrument.supply = supply
    ratings = connect(instrument).info.ratings
    assert (ratings and ratings.max_volt) == volt


def test_switching_off_does_not_wait_for_the_reachable_voltage(instrument, monkeypatch):
    """@relation(INS-019, scope=function)"""
    driver = Dps150(Config("supply", {"port": instrument.port}, switch_off=True))
    monkeypatch.setattr(driver, "_read", lambda: pytest.fail("reads the full status"))
    assert driver.connect().ratings is None


def test_nothing_is_set_if_the_reachable_voltage_is_not_a_number(instrument):
    """@relation(INS-016, scope=function)"""
    instrument.supply = math.nan
    driver = connect(instrument)
    with pytest.raises(Refused):
        driver.set(5.0, None)
    assert not [entry for entry in instrument.received if entry[0] == SET]


def test_protection_stays_within_the_instrument(instrument):
    """@relation(SAF-003, scope=function)"""
    driver = connect(instrument)
    driver.set_protection(60.0, None, 5.0)
    assert (instrument.values[0xD1], instrument.values[0xD3]) == (30.0, 5.0)
    assert instrument.values[0xD2] == 5.1


def test_output_is_switched(instrument):
    driver = connect(instrument)
    for on in (True, False) * 5:
        driver.switch(on)
        assert instrument.on == on
        assert driver.read().output_on == on


def test_controls_are_released(instrument, monkeypatch):
    """@relation(INS-012, scope=function)"""
    driver = connect(instrument)
    assert driver.read().controls_locked
    driver.release()
    assert not driver.read().controls_locked
    time.sleep(0.05)
    assert not instrument.session
    # Without a session the instrument does not answer, so the driver opens a
    # short one now and then.
    instrument.values[0xC1] = 7.0
    old = driver.read()
    assert old.set_volt == 20.0
    assert driver.read().read_at == old.read_at
    monkeypatch.setattr(fnirsi_dps_150, "RELEASED_INTERVAL", 0.0)
    state = driver.read()
    assert (state.set_volt, state.controls_locked) == (7.0, False)
    time.sleep(0.05)
    assert not instrument.session
    driver.switch(True)
    assert instrument.on
    assert driver.read().controls_locked


def test_protection_works_again_after_a_trip(instrument):
    """@relation(SAF-003, scope=function)"""
    driver = connect(instrument)
    driver.set(5.0, 1.0)
    driver.switch(True)
    instrument.on, instrument.tripped = False, 1
    assert driver.read().tripped == "OVP"
    # Switching on alone does not reset the trip, so the driver switches off
    # before.
    driver.switch(True)
    state = driver.read()
    assert (state.output_on, state.tripped) == (True, None)
    driver.switch(False)
    driver.set_protection(4.0, None, None)
    for _ in range(2):
        with contextlib.suppress(Refused):
            driver.switch(True)
        state = driver.read()
        assert (state.output_on, state.tripped) == (False, "OVP")


def test_output_does_not_stay_on_without_protection(instrument, monkeypatch):
    """@relation(SAF-003, scope=function)"""
    driver = connect(instrument)
    instrument.tripped = 1
    monkeypatch.setattr(type(instrument), "can_reset", property(lambda _: False, lambda _, value: None), raising=False)
    with pytest.raises(Refused, match="still reports OVP"):
        driver.switch(True)
    assert not instrument.on


def test_output_is_switched_off_if_it_cannot_be_checked(instrument, monkeypatch):
    driver = connect(instrument)
    switch = driver._switch

    def switch_and_lose(on):
        switch(on)
        instrument.silent = True

    monkeypatch.setattr(driver, "_switch", switch_and_lose)
    with pytest.raises(Lost):
        driver.switch(True)
    time.sleep(0.05)
    assert instrument.received[-1] == (SET, 0xDB, b"\0")


def test_missing_instrument_is_lost(instrument):
    driver = connect(instrument)
    instrument.silent = True
    with pytest.raises(Lost):
        driver.read()
    instrument.silent = False
    instrument.model = b"Other"
    with pytest.raises(Lost, match="Other"):
        connect(instrument)


def test_switching_off_interrupts_reading(instrument):
    """@relation(SAF-012, scope=function)"""
    driver = connect(instrument)
    instrument.silent = True
    driver.hurry = lambda: True
    with pytest.raises(Refused, match="interrupted"):
        driver.read()


def usb(device, serial_number, location, vid=0x2E3C):
    return SimpleNamespace(device=device, serial_number=serial_number, location=location, vid=vid, pid=0x5740)


@pytest.mark.parametrize(
    ("connection", "device"),
    [
        ({"serial_number": "B"}, "/dev/ttyACM1"),
        ({"usb_slot": "1-4.2"}, "/dev/ttyACM0"),
        ({}, None),
        ({"serial_number": "C"}, None),
        ({"usb_slot": "1-4"}, None),
        ({"serial_number": ""}, None),
    ],
)
def test_instrument_is_found_by_serial_number_or_slot(monkeypatch, connection, device):
    """@relation(MOD-006, MOD-009, scope=function)"""
    ports = [
        usb("/dev/ttyACM0", "A", "1-4.2:1.0"),
        usb("/dev/ttyACM1", "B", "1-4.3:1.0"),
        usb("/dev/ttyUSB0", "B", "1-5", vid=1),
    ]
    monkeypatch.setattr(serial_port.list_ports, "comports", lambda: ports)
    fits = lambda port: port.vid == 0x2E3C
    if device:
        assert serial_port.find(connection, fits).device == device
    else:
        with pytest.raises(Lost, match="usb_slot 1-4.3"):
            serial_port.find(connection, fits)


def test_same_serial_number_twice_needs_the_slot(monkeypatch):
    """@relation(MOD-009, scope=function)"""
    ports = [usb("a", "A", "1-1"), usb("b", "A", "1-2")]
    monkeypatch.setattr(serial_port.list_ports, "comports", lambda: ports)
    with pytest.raises(Lost, match="several instruments"):
        serial_port.find({"serial_number": "A"}, lambda port: True)
