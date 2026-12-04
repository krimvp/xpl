import importlib
import os.path
import a.b.c
import a.b
import xml.etree.ElementTree as ET
from pkg import helper, Queue


def top():
    return 1


class Base:
    def run(self):
        return self


class Runner(Base):
    def __init__(self, pool, queue=None):
        super().__init__()
        self.pool = pool
        self.queue = queue or Queue()

    def run(self):
        top()
        helper()
        self.pool.lease().run()
        self.queue.push(1).pop().value
        super().run()
        super(Runner, self).run()
        Runner.run(self)
        os.path.join("a", "b")
        a.b.c.f()
        a.b.g()
        a.b.c.d.e()
        a.x.y()
        ET.parse("x").getroot()
        (top)()
        (self.pool).lease()
        (await self.pool.lease()).run()
        top()()
        self.items[0].run()
        self.get()["k"].run()
        "text".join([])
        [1, 2].append(3)
        f"{self.pool.size}".strip()
        lambda: self.pool.lease()
        print(top, self.pool, Runner)
        return self

    def nested(self):
        def inner():
            self.pool.lease()

            def shadow(self):
                self.pool.lease()

            return shadow

        handler = lambda self: self.run()
        other = lambda: self.run()
        return inner, handler, other

    @staticmethod
    def static(self):
        self.run()

    @classmethod
    def create(cls):
        cls.run(cls())
        return cls(1)


def local_calls(callback, items):
    def nested():
        return 1

    fn = top
    callback()
    nested()
    fn()
    items()
    top()
    helper()
    (lambda: nested())()
    [callback() for callback in items]
    [top() for x in items]
    return [x() for x in items]


def dynamic():
    importlib.import_module("pkg.sub")
    importlib.import_module("pkg.sub.deep.mod")
    importlib.import_module(".rel", "pkg")
    importlib.import_module(name)
    importlib.import_module(f"pkg.{name}")
    importlib.import_module("not a module")
    importlib.import_module(b"bytes")
    importlib.import_module("pkg" "sub")
    __import__("pkg.queue")
    __import__("json")
    __import__(name)
    importlib.reload(pkg)
    x.importlib.import_module("pkg.sub")
    importlib.util.find_spec("pkg")


long_call = top(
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
)

chained = (
    Runner(None)
    .run()
    .nested(
        1,
        2,
        3,
        4,
        5,
        6,
        7,
        8,
        9,
    )
)

very = Runner(
    None
).run(

).run(




).run(






)

deep = a1.a2.a3.a4.a5.a6.a7.a8.a9.a10.a11.a12.a13.a14.a15.a16.a17.a18.a19.a20()
deep_calls = top().a().b().c().d().e().f().g().h().i().j().k().l().m().n().o().p().q().r().s()
