import abc
import enum
import typing
import pkg.queue
from typing import Generic, TypeVar, NamedTuple, TypedDict, Protocol
from pkg.queue import Job, Queue

T = TypeVar("T")
K = TypeVar("K")


class Plain:
    pass


class Empty(): pass


class Single(Job):
    pass


class Multi(Job, pkg.queue.Queue, abc.ABC):
    pass


class WithMeta(Job, metaclass=abc.ABCMeta):
    pass


class DottedMeta(metaclass=pkg.queue.Meta, other=Job):
    pass


class CallMeta(metaclass=make_meta()):
    pass


class Gen(Generic[T, K], Queue[Job], typing.Mapping[str, "Job"], pkg.queue.Box[T]):
    pass


class Weird(Job(), items[0], *bases, **kw, (Queue), lambda: 1, "str", Job if T else Queue):
    pass


class Call(make_base(), pkg.queue.make().Base, Queue[Job][T]):
    pass


class Color(enum.Enum):
    RED = 1
    GREEN = enum.auto()

    @property
    def pretty(self):
        return self.name.title()


class Row(NamedTuple):
    id: int
    job: Job = None


class Options(TypedDict, total=False):
    queue: Queue
    retries: int


class Runs(Protocol[T]):
    def run(self, job: T) -> T: ...


class Service:
    registry: dict[str, "Service"] = {}
    default: "Service"
    queue = Queue()
    job: Job = Job()
    count = 0
    maker = Queue.make
    alias = queue

    def __init__(self, queue: Queue, job=None, *rest, name: str = "svc", **options):
        self.queue = queue
        self.job = job or Job()
        self.name = name
        self.rest = rest
        self.options = options
        self._lock: typing.Any = None
        self.count += 1
        self.x = self.y = 0
        self.pair, self.other = queue, job
        self.count: int = 0
        if job:
            self.conditional = job
            for item in rest:
                self.in_loop = item
        else:
            self.conditional = None
            self.only_else = 1
        try:
            self.in_try = Queue()
        except Exception:
            self.in_except = None
        with queue as q:
            self.in_with = q
        match name:
            case "a":
                self.in_match = 1

        def helper():
            self.in_nested = 1

        class Local:
            def __init__(inner):
                inner.local_field = 1
                self.from_inner_class = 2

        other.attr = 1
        self.registry["k"] = self
        Service.count = 1

    def start(self):
        self.started = True
        self.queue = Queue()
        return self.queue.pop()

    def __init__(self, again):
        self.second_init = again

    @classmethod
    def create(cls, queue: Queue) -> "Service":
        instance = cls(queue)
        cls.default = instance
        cls.count += 1
        return instance

    @staticmethod
    def __init__(not_self):
        not_self.static_init = 1


class NoSelf:
    def __init__():
        pass

    def method(*args, **kwargs):
        args[0].x = 1

    def kwonly(*, self):
        self.x = 1

    def typed_self(self: "NoSelf", other: "NoSelf") -> "NoSelf":
        self.typed = other
        return other

    def default_self(self=None):
        self.d = 1

    def __init__(this, value):
        this.value = value
        self.not_receiver = 1


class Outer:
    class Inner(Job):
        class Deepest(Queue):
            field: Job

            def __init__(self):
                self.deep = Job()

        def __init__(self):
            self.inner = Outer.Inner.Deepest()

    def method(self):
        class InMethod(Outer.Inner):
            def __init__(me, v):
                me.v = v
                self.captured = v

        return InMethod(1)


def function_with_init():
    def __init__(self):
        self.x = 1

    return __init__
