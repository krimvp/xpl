import config
from config import settings

counter = 0
total = 0
state = {}


class Stats:
    hits = 0

    def __init__(self):
        self.count = 0
        self.items: list[int] = []
        self.a, self.b = 1, 2
        (self.c, [self.d, *self.e]) = 1, [2, 3]
        self.nested.deep.value = 1
        self.table["k"] = 1
        self.table["k"].field = 2
        Stats.hits += 1

    def bump(self, other):
        global counter, total
        counter += 1
        total = counter
        local = 1
        local += 1
        self.count += 1
        other.count = self.count
        config.DEBUG = True
        settings.level = 3
        state["k"] = 1
        counter, self.count = 0, 0
        for self.index in range(3):
            pass
        with open("f") as self.handle:
            pass
        del self.count
        if (n := self.count) > 1:
            pass

        def inner():
            nonlocal local
            counter = 5
            local = 2
            total += 1

        return inner


def no_global():
    counter = 1
    total += 1


def with_global():
    global counter

    def inner():
        counter = 2

    counter = 3


counter += 1
total -= 1
state |= {}
config.DEBUG = False
config.NAME, counter = "x", 2
[counter, total] = 1, 2

Stats.hits = Stats.hits + 1

long_target.field = [
    1,
    2,
    3,
    4,
    5,
    6,
    7,
    8,
    9,
    10,
]
