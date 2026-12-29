"""Driver for a made-up power supply with two outputs, which is a file.

@relation(INS-017, scope=file)
"""

import json
from pathlib import Path

from denlab_drivers.driver import Info, PowerSupplies, Ratings, Refused, State, main

OFF = {"output_on": False, "set_volt": 0.0, "set_ampere": 0.0}


class TwoOutputs(PowerSupplies):
    def load(self):
        file = Path(self.config.connection["port"])
        return json.loads(file.read_text()) if file.exists() else {"ch1": OFF, "ch2": OFF}

    def change(self, output, **values):
        state = self.load()
        state[output] = state[output] | values
        file = Path(self.config.connection["port"])
        new = file.with_suffix(".new")
        new.write_text(json.dumps(state))
        new.replace(file)

    def check(self, output, volt, ampere):
        if output == "ch2" and volt not in (None, 3.3, 5.0):
            raise Refused(f"{output} only has 3.3 V and 5 V")

    def outputs(self):
        return {"ch1": Ratings(max_volt=30.0), "ch2": None}

    def connect(self):
        return Info("DenLab", "Two outputs", outputs={"ch2": Ratings(max_ampere=3.0)})

    def read(self):
        return {
            name: State(**output, volt=output["set_volt"] if output["output_on"] else 0.0, ampere=0.0)
            for name, output in self.load().items()
        }

    def set(self, output, volt, ampere):
        values = {"set_volt": volt, "set_ampere": ampere}
        self.change(output, **{key: value for key, value in values.items() if value is not None})

    def set_protection(self, output, volt, ampere, watt):
        pass

    def switch(self, output, on):
        self.change(output, output_on=on)

    def switch_all_off(self):
        for output in ("ch1", "ch2"):
            self.switch(output, False)


if __name__ == "__main__":
    main(TwoOutputs)
