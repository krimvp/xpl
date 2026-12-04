"""Symbols: classes, functions, variables, conditional definitions, overloads, the main guard."""
import os
from typing import overload, Callable, Final

LIMIT = 10
name: str
count: int = 0
first, second = 1, 2
(third, fourth) = (3, 4)
a = b = 5
Alias = Callable[..., int]
items[0] = 1
obj.attr = 2
type Pair = tuple[int, int]
type Box[T] = list[T]


class Outer:
    """A class with nested classes and functions."""

    size: int = 1
    label = "outer"
    x, y = 0, 0

    class Inner:
        depth = 2

        class Innermost:
            def method(self):
                def helper():
                    class Local:
                        def run(self):
                            return 1

                    return Local()

                return helper()

        def method(self) -> "Outer.Inner":
            return self

    def method(self, value):
        def nested(inner):
            def deeper():
                return inner

            return deeper

        return nested(value)

    async def fetch(self):
        async def inner():
            return await self.method(1)

        return await inner()

    if os.name == "nt":
        sep = "\\"

        def platform(self):
            return "windows"
    else:
        sep = "/"

        def platform(self):
            return "posix"

    type Row = dict[str, int]


def outer(a, b=1, *args, c, d=2, **kwargs):
    def inner():
        def innermost():
            return a

        return innermost

    class InFunction:
        field = 1

        def method(self):
            return b

    local = 1
    return inner, InFunction, local


async def main_async():
    async with open("x") as f:
        async for line in f:
            yield line


@overload
def convert(value: int) -> str: ...
@overload
def convert(value: str) -> int: ...
def convert(value):
    return value


@overload
def only_stubs(value: int) -> str: ...
@overload
def only_stubs(value: str) -> int: ...


class Shapes:
    @overload
    def area(self, r: int) -> int: ...
    @overload
    def area(self, r: float) -> float: ...
    def area(self, r):
        return r * r


if LIMIT > 5:
    BIG = True
    LIMIT = 20
    os = None

    def chosen():
        return "big"
elif LIMIT > 2:
    BIG = False
    MEDIUM = True
else:
    SMALL = True

    class Fallback:
        pass

try:
    import json as fast
    FAST = True
except ImportError:
    fast = None
    FAST = False
    EXTRA = 0
else:
    ELSE_VAR = 1
finally:
    DONE = True

with open("f") as handle:
    CONTENT = handle.read()
    first = 9

for i in range(3):
    LOOP_VAR = i

    def in_loop():
        return i
else:
    LOOP_ELSE = 1

while count < 3:
    WHILE_VAR = 1

    class InWhile:
        pass

if True:
    if LIMIT:
        try:
            DEEP = 1
        except* ValueError:
            DEEP_GROUP = 2
        for _ in ():
            if True:
                NOT_A_SYMBOL = 1

if __name__ == "__main__":
    MAIN_ONLY = 1

    def run_main():
        return outer(1, c=2)

    run_main()
elif LIMIT:
    AFTER_MAIN = 1

if "__main__" == __name__:
    convert(1)

if __name__ == "__main__" and LIMIT:
    NOT_GUARDED = 1

if (__name__ == "__main__"):
    PAREN_GUARD = 1

CONSTANT: Final = 3
lambda_var = lambda q, *rest, key=LIMIT, **kw: q + key
