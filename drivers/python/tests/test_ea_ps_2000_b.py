"""Driver for the EA-PS 2084-10B with a simulated instrument.

@relation(INS-010, scope=file)
"""

import pytest
from denlab_drivers.driver import Config, Lost, Refused, Single, carry_out
from denlab_drivers.driver_pb2 import SwitchOn
from denlab_drivers.ea_ps_2000_b import ACTUAL_VALUES, CONTROL, QUERY, SEND, EaPs2000B, Receiver, telegram
from simulated_ea_ps import SimulatedEaPs


@pytest.fixture
def instrument():
    simulated = SimulatedEaPs()
    yield simulated
    simulated.close()


def connect(instrument, **options) -> EaPs2000B:
    driver = EaPs2000B(Config("supply", {"port": instrument.port}, **options))
    driver.info = driver.connect()
    return driver


def commands(instrument):
    return [entry for entry in instrument.received if entry[0] >= 0xC0]


def test_telegrams_as_in_the_programming_guide():
    assert telegram(QUERY + 5, ACTUAL_VALUES) == bytes.fromhex("75004700bc")
    assert telegram(SEND + 1, CONTROL, b"\x10\x10") == bytes.fromhex("f1003610100147")
    answer = bytes.fromhex("850047010164001e000150")
    refused = bytes.fromhex("8000ff0f018e")
    expected = [(71, bytes.fromhex("010164001e00")), (0xFF, b"\x0f")]
    assert Receiver().add(b"\x85\x01\x80\x00" + answer + refused) == expected
    receiver = Receiver()
    assert [found for byte in answer + refused for found in receiver.add(bytes([byte]))] == expected


def test_connecting_and_reading_change_nothing(instrument):
    """@relation(SAF-011, SAF-015, scope=function)"""
    instrument.on = True
    driver = connect(instrument)
    assert (driver.info.model, driver.info.serial_number) == ("PS 2084-10B", "1234560001")
    for _ in range(3):
        state = driver.read()
    assert (state.output_on, state.set_volt, state.set_ampere) == (True, 21.0, 1.0)
    assert (state.volt, state.ampere, state.regulation) == (pytest.approx(10, abs=0.002), 1.0, "CC")
    assert not state.controls_locked
    assert not commands(instrument)
    assert not instrument.too_fast


def test_values_are_set_and_read_back(instrument):
    """@relation(INS-016, scope=function)"""
    driver = connect(instrument)
    driver.set(12.0, 0.5)
    state = driver.read()
    assert (state.set_volt, state.set_ampere) == (pytest.approx(12, abs=0.002), 0.5)
    assert state.controls_locked
    with pytest.raises(Refused, match="up to 84"):
        driver.set(84.1, None)


def test_controls_can_be_used_while_not_locked(instrument):
    """@relation(INS-012, scope=function)"""
    driver = connect(instrument)
    driver.set(12.0, None)
    driver.release()
    assert not instrument.session
    instrument.raw[50] = 12800
    state = driver.read()
    assert (state.set_volt, state.controls_locked) == (42.0, False)


def test_protection_stays_within_the_instrument(instrument):
    """@relation(SAF-003, scope=function)"""
    driver = connect(instrument)
    driver.set_protection(100.0, 2.0, 5.0)
    assert instrument.protection == (pytest.approx(92.4), 2.0)
    before = len(commands(instrument))
    driver.set_protection(100.0, None, None)
    assert len(commands(instrument)) == before
    instrument.ignore_set = True
    with pytest.raises(Refused, match="OVP"):
        driver.set_protection(10.0, None, None)


def test_output_is_switched(instrument):
    driver = connect(instrument)
    for on in (True, False) * 2:
        driver.switch(on)
        assert instrument.on == on
        assert driver.read().output_on == on


def test_off_works_after_someone_took_back_the_control(instrument):
    driver = connect(instrument)
    driver.switch(True)
    instrument.session = False
    driver.switch(False)
    assert not instrument.on


def test_alarm_is_acknowledged_before_switching_on(instrument):
    driver = connect(instrument)
    driver.set(20.0, 5.0)
    driver.set_protection(10.0, None, None)
    driver.switch(True)
    state = driver.read()
    assert (state.output_on, state.tripped) == (False, "OVP")
    driver.set(5.0, None)
    driver.switch(True)
    state = driver.read()
    assert (state.output_on, state.tripped) == (True, None)


def test_switching_on_is_fast_enough_for_the_service(instrument):
    driver = connect(instrument)
    driver.set(5.0, 1.0)
    state = driver.read()
    request = SwitchOn(
        set_volt=state.set_volt, set_ampere=state.set_ampere, ovp_volt=12, ocp_ampere=2, opp_watt=10
    )
    before = len(instrument.received)
    assert carry_out(Single(driver), "switch_on", request)[""].output_on
    # The service waits for 1 s, and every telegram takes 50 ms.
    assert len(instrument.received) - before <= 12


def test_locked_instrument_refuses(instrument):
    driver = connect(instrument)
    instrument.locked = True
    with pytest.raises(Refused, match="locked"):
        driver.set(5.0, None)


def test_missing_instrument_is_lost(instrument):
    driver = connect(instrument)
    instrument.silent = True
    with pytest.raises(Lost):
        driver.read()
    instrument.silent = False
    instrument.model = b"Other\0"
    with pytest.raises(Lost, match="Other"):
        connect(instrument)


def test_switching_off_interrupts_reading(instrument):
    """@relation(SAF-012, scope=function)"""
    driver = connect(instrument)
    driver.hurry = lambda: True
    with pytest.raises(Refused, match="interrupted"):
        driver.read()
    instrument.on = True
    driver.switch(False)
    assert not instrument.on


def test_switch_off_function_sends_little(instrument):
    """@relation(SAF-010, scope=function)"""
    instrument.on = True
    driver = connect(instrument, switch_off=True)
    driver.switch(False)
    assert not driver.read().output_on
    assert len(instrument.received) == 3
