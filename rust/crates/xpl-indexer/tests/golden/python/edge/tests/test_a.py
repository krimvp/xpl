import helpers
from helpers import make_job
from . import helpers as rel
import conftest
import pkg
from pkg.queue import Queue
import app.registry
import test_a


def test_queue():
    assert make_job(Queue()) is not None
