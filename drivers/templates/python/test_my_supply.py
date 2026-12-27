"""Tests of the driver with the simulated instrument: ``pytest``."""

import pytest
from denlab_drivers.driver import Config, Lost, Refused
from my_supply import MySupply
from simulated_supply import SimulatedSupply


@pytest.fixture
def instrument():
    simulated = SimulatedSupply()
    yield simulated
    simulated.close()


def connect(instrument) -> MySupply:
    driver = MySupply(Config("supply", {"port": instrument.port}))
    driver.info = driver.connect()
    return driver


def test_connecting_and_reading_change_nothing(instrument):
    instrument.on = True
    driver = connect(instrument)
    assert (driver.info.model, driver.info.serial_number) == ("PS-3005", "0123456789")
    state = driver.read()
    assert (state.output_on, state.set_volt, state.set_ampere) == (True, 20.0, 1.0)
    assert (state.volt, state.ampere, state.controls_locked) == (10.0, 1.0, False)
    assert all(line.endswith("?") for line in instrument.received)


def test_another_instrument_is_refused(instrument, monkeypatch):
    monkeypatch.setattr("my_supply.IDENTITY", "ExampleCorp,PS-6005")
    with pytest.raises(Lost, match="PS-3005"):
        connect(instrument)


def test_set_and_switch(instrument):
    driver = connect(instrument)
    driver.set(5.0, 1.0)
    driver.set(6.0, None)
    driver.switch(True)
    state = driver.read()
    assert (state.output_on, state.volt, state.ampere) == (True, 6.0, 0.6)
    assert state.controls_locked and instrument.locked
    driver.switch(False)
    assert not instrument.on
    driver.release()
    assert not driver.read().controls_locked
    assert not instrument.locked


def test_protection_is_set_and_read_back(instrument):
    driver = connect(instrument)
    driver.set_protection(12.0, 100.0, 10.0)
    assert (instrument.values["VOLT:PROT"], instrument.values["CURR:PROT"]) == (12.0, 5.5)
    instrument.ignore = "VOLT:PROT"
    with pytest.raises(Refused):
        driver.set_protection(10.0, None, None)


def test_tripped_protection_is_reported_and_reset(instrument):
    driver = connect(instrument)
    driver.set(5.0, 1.0)
    driver.set_protection(4.0, None, None)
    with pytest.raises(Refused):
        driver.switch(True)
    assert driver.read().tripped == "OVP"
    driver.set_protection(6.0, None, None)
    driver.switch(True)
    assert driver.read().tripped is None


@pytest.mark.parametrize("on", [True, False])
def test_output_that_does_not_switch_is_reported(instrument, on):
    driver = connect(instrument)
    instrument.on = not on
    instrument.ignore = "OUTP"
    with pytest.raises(Refused):
        driver.switch(on)


def test_silent_instrument_counts_as_lost(instrument):
    driver = connect(instrument)
    instrument.silent = True
    with pytest.raises(Lost):
        driver.read()


def test_switching_off_interrupts_reading(instrument):
    driver = connect(instrument)
    driver.hurry = lambda: True
    with pytest.raises(Refused):
        driver.read()
