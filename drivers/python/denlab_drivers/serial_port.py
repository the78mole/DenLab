"""Finds and opens the serial port of an instrument.

@relation(INS-006, MOD-006, MOD-009, scope=file)
"""

from __future__ import annotations

import time
from typing import Any, Callable, Iterable

import serial
from serial.tools import list_ports

from denlab_drivers.driver import Config, Lost

#: Seconds in which the switch-off function waits for the port, because the
#: driver that has used it before may just be ending.
RETRY = 1.0


def usb_slot(port: Any) -> str:
    """USB slot of a port, such as "1-4.2", without the interface behind it."""
    return (port.location or "").partition(":")[0]


def describe(ports: Iterable[Any]) -> str:
    return "; ".join(
        f"{port.device} (serial_number {port.serial_number or 'none'}, usb_slot {usb_slot(port) or 'unknown'})"
        for port in ports
    )


def show(fits: Callable[[Any], bool], name: str) -> None:
    """Shows the instruments that `fits` finds, for the setup."""
    found = [port for port in list_ports.comports() if fits(port)]
    print(describe(found) if found else f"No {name} found")


def find(connection: dict[str, str], fits: Callable[[Any], bool]) -> Any:
    """The port that the setup names.

    `fits` tells whether a USB device can be the instrument. The setup may
    leave out the connection if there is only one.
    """
    candidates = [port for port in list_ports.comports() if fits(port)]
    if (serial_number := connection.get("serial_number")) is not None:
        found = [port for port in candidates if port.serial_number == serial_number]
        wanted = f"with the serial number {serial_number}"
    elif (slot := connection.get("usb_slot")) is not None:
        found = [port for port in candidates if usb_slot(port) == slot]
        wanted = f"in the USB slot {slot}"
    else:
        found, wanted = candidates, "on a USB port"
    if len(found) == 1:
        return found[0]
    if not found:
        others = f", only: {describe(candidates)}" if candidates else ""
        raise Lost(f"there is no instrument {wanted}{others}")
    raise Lost(f"there are several instruments {wanted}, name one by its usb_slot: {describe(found)}")


def open_port(config: Config, fits: Callable[[Any], bool], **settings: Any) -> tuple[serial.SerialBase, str]:
    """Opens the port and returns it with the serial number of the USB device."""
    deadline = time.monotonic() + (RETRY if config.switch_off else 0)
    while True:
        try:
            if (address := config.connection.get("port")) is not None:
                serial_number = ""
            else:
                port = find(config.connection, fits)
                address, serial_number = port.device, port.serial_number or ""
            return serial.serial_for_url(address, exclusive=True, **settings), serial_number
        except (OSError, ValueError, Lost) as error:
            if time.monotonic() > deadline:
                raise Lost(str(error)) from error
        time.sleep(0.01)
