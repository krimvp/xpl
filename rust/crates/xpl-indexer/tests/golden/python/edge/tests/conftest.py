import pytest
import helpers


@pytest.fixture
def queue():
    return helpers.make_job(None)


@pytest.fixture(scope="session")
def other(queue):
    return queue
