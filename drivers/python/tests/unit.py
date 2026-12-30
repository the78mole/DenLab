"""Driver for a made-up source measure unit, which is a file. At its output, 0.5 A
always flow out of "+". The first argument is the name of the output, if it has one.

@relation(INS-022, scope=file)
"""

import json
import sys
from pathlib import Path

from denlab_drivers.driver import Held, Info, Ratings, Refused, SourceMeasureUnit, SourceMeasureUnits, State, main

RATINGS = Ratings(
    min_volt=-10.0,
    max_volt=20.0,
    max_ampere=3.0,
    max_ampere_in=3.0,
    max_watt=20.0,
    max_watt_in=12.0,
    when_off="zero_volt",
    has_uvp=True,
    holds_current=True,
)


class Unit(SourceMeasureUnit):
    def load(self):
        file = Path(self.config.connection["port"])
        return json.loads(file.read_text()) if file.exists() else {"on": False, "volt": 0.0, "ampere": 0.0}

    def change(self, **values):
        Path(self.config.connection["port"]).write_text(json.dumps(self.load() | values))

    def ratings(self):
        return RATINGS

    def connect(self):
        return Info("DenLab", "Unit")

    def read(self):
        state = self.load()
        on = state["on"]
        held = Held(*state["held"]) if state.get("held") else None
        volt = held.highest_volt if held else state["volt"]
        return State(on, state["volt"], state["ampere"], volt if on else 0.0, 0.5 if on else 0.0, held=held)

    def set(self, volt, ampere):
        if self.load().get("held") and self.load()["on"]:
            raise Refused("it holds a current")
        self.change(held=None, **{key: value for key, value in (("volt", volt), ("ampere", ampere)) if value is not None})

    def set_protection(self, volt, ampere, watt):
        self.change(protection=[volt, ampere, watt])

    def set_negative_protection(self, volt, ampere):
        self.change(negative_protection=[volt, ampere])

    def set_lowest_voltage(self, volt):
        self.change(lowest_voltage=volt)

    def hold(self, held):
        self.change(held=[held.ampere, held.highest_volt, held.lowest_volt])

    def switch(self, on):
        self.change(on=on)


class Units(SourceMeasureUnits):
    COUPLING = "impossible"

    def __init__(self, config):
        super().__init__(config)
        self.unit = Unit(config)
        self.connect = self.unit.connect

    def outputs(self):
        return {sys.argv[1]: RATINGS}

    def read(self):
        return {sys.argv[1]: self.unit.read()}

    def set(self, output, volt, ampere):
        self.unit.set(volt, ampere)

    def set_protection(self, output, volt, ampere, watt):
        self.unit.set_protection(volt, ampere, watt)

    def set_negative_protection(self, output, volt, ampere):
        self.unit.set_negative_protection(volt, ampere)

    def set_lowest_voltage(self, output, volt):
        self.unit.set_lowest_voltage(volt)

    def hold(self, output, held):
        self.unit.hold(held)

    def switch(self, output, on):
        self.unit.switch(on)

    def switch_all_off(self):
        self.unit.switch(False)


if __name__ == "__main__":
    main(Units if len(sys.argv) > 2 else Unit)
