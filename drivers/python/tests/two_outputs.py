"""Driver for a made-up power supply, which is a file. It has two outputs, a
fixed one, whose voltage a switch on the instrument selects, and one that is
always on. Two more only switch together.

@relation(INS-017, scope=file)
"""

import json
import time
from dataclasses import replace
from pathlib import Path

from denlab_drivers.driver import Info, InstrumentRatings, PowerSupplies, Ratings, Refused, State, main

AUX = Ratings(
    volts=[3.3, 5.0], max_ampere=2.0, fixed_volt=True, fixed_ampere=True, unmeasured_volt=True, unmeasured_ampere=True
)
ALWAYS = Ratings(volts=[12.0], max_ampere=1.0, fixed_volt=True, fixed_ampere=True, unswitchable=True)
OFF = {"output_on": False, "set_volt": 0.0, "set_ampere": 0.0}


def again(action):
    """On Windows, replacing and reading a file at the same time fails."""
    for _ in range(100):
        try:
            return action()
        except PermissionError:
            time.sleep(0.005)
    return action()


def load(file):
    if file.exists():
        return json.loads(again(file.read_text))
    return dict.fromkeys(("ch1", "ch2", "aux", "left", "right"), OFF) | {"always": OFF | {"output_on": True}}


def store(file, outputs, suffix=".new"):
    """In one step, because others may read the file at any time."""
    new = file.with_suffix(suffix)
    new.write_text(json.dumps(outputs))
    again(lambda: new.replace(file))


class TwoOutputs(PowerSupplies):
    def load(self):
        return load(Path(self.config.connection["port"]))

    def change(self, output, **values):
        state = self.load()
        state[output] = state[output] | values
        store(Path(self.config.connection["port"]), state)

    def check(self, output, volt, ampere):
        if output == "ch2" and volt not in (None, 3.3, 5.0):
            raise Refused(f"{output} only has 3.3 V and 5 V")

    def outputs(self):
        return {
            "ch1": Ratings(max_volt=30.0),
            "ch2": None,
            "aux": AUX,
            "always": ALWAYS,
            "left": Ratings(switched_with=["right"]),
            "right": Ratings(switched_with=["left"]),
        }

    def instrument(self):
        return InstrumentRatings(max_watt=50.0, connected=[["ch1.-", "ch2.-"]])

    def connect(self):
        always = replace(ALWAYS, max_ampere=2.4)
        outputs = {"ch2": Ratings(max_ampere=3.0), "always": always}
        return Info("DenLab", "Two outputs", outputs=outputs, instrument=InstrumentRatings(max_watt=40.0))

    def read(self):
        states = {
            name: State(**output, volt=output["set_volt"] if output["output_on"] else 0.0, ampere=0.0)
            for name, output in self.load().items()
        }
        aux = State(states["aux"].output_on, set_volt=None, set_ampere=None, volt=None, ampere=None)
        return states | {"aux": aux}

    def set(self, output, volt, ampere):
        if output == "aux":
            raise ValueError("DenLab must not do this")
        values = {"set_volt": volt, "set_ampere": ampere}
        self.change(output, **{key: value for key, value in values.items() if value is not None})

    def set_protection(self, output, volt, ampere, watt):
        pass

    def switch(self, output, on):
        if output == "always":
            raise ValueError("DenLab must not do this")
        for name in ("left", "right") if output in ("left", "right") else (output,):
            self.change(name, output_on=on)

    def switch_all_off(self):
        file = Path(self.config.connection["port"])
        off = {name: output | {"output_on": name == "always"} for name, output in self.load().items()}
        store(file, off)


if __name__ == "__main__":
    main(TwoOutputs)
