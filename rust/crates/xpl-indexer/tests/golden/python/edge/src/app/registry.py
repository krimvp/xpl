from app import Registry as Again
from pkg.queue import Queue
from src.app import registry
import registry
import helpers
import abc
from abc import ABC, local_thing


class Registry(ABC):
    def __init__(self):
        self.queue = Queue()


def register(item):
    return Registry()
