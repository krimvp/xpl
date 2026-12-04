import functools
import dataclasses
from dataclasses import dataclass, field
from contextlib import contextmanager
import app.registry
import abc


def retry(times):
    def wrap(fn):
        @functools.wraps(fn)
        def inner(*args, **kwargs):
            return fn(*args, **kwargs)

        return inner

    return wrap


@retry(3)
def flaky():
    pass


@retry
@functools.lru_cache(maxsize=None)
@app.registry.register
@app.registry.route("/x", methods=["GET"])
def stacked():
    pass


@dataclass
class Point:
    x: int
    y: int = 0
    tags: list[str] = field(default_factory=list)
    origin: "Point | None" = None

    def moved(self, dx: int) -> "Point":
        return dataclasses.replace(self, x=self.x + dx)


@dataclass(frozen=True, slots=True)
class Frozen:
    name: str
    point: Point = Point(0)


@dataclasses.dataclass
class Qualified:
    value: int = dataclasses.field(default=1)


class Props:
    def __init__(self, v):
        self._v = v

    @property
    def v(self):
        return self._v

    @v.setter
    def v(self, value):
        self._v = value

    @staticmethod
    def make(v):
        return Props(v)

    @classmethod
    def build(cls, v):
        return cls(v)

    @abc.abstractmethod
    def must(self): ...

    @functools.cached_property
    def cached(self):
        return self.v

    @staticmethod
    def static_with_self(self, other):
        self.x = other
        return self.y

    @abc.abstractstaticmethod
    def abstract_static(x):
        x.y = 1


@contextmanager
def managed():
    yield 1


@(lambda f: f)
def odd_decorator():
    pass


@decorators[0]
def subscript_decorator():
    pass


@retry(1)(2)
def call_of_call():
    pass


# a comment between a decorator and its target
@retry  # trailing
# another comment
def commented():
    pass
