import pytest
from simulated_dps_150 import SimulatedDps150


@pytest.fixture
def instrument():
    simulated = SimulatedDps150()
    yield simulated
    simulated.close()
