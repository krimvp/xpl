"""Duplicate names: the framework numbers them ~2, ~3."""


def twice():
    return 1


def twice():
    return 2


def twice():
    return 3


value = 1
value = 2
value: int = 3


class Temp:
    def __init__(self):
        self._c = 0
        self._c = 1
        self.other, self.pair = 1, 2

    @property
    def celsius(self):
        return self._c

    @celsius.setter
    def celsius(self, v):
        self._c = v

    @celsius.deleter
    def celsius(self):
        del self._c

    def same(self):
        return 1

    def same(self):
        return 2

    same = 3


class Temp:
    pass


def Temp():
    pass


if value:
    twice = None

    def twice():
        return 4
