"""global / nonlocal, lambdas, comprehensions, walrus, class bodies."""
import pkg
from pkg import registry

counter = 0
names = []
handler = None
limit = 10


def use_global():
    global counter, handler
    counter += 1
    handler = lambda: counter
    return counter, handler, names


def shadow_all(counter, names=names):
    return counter, names


def assigns_later():
    print(counter)
    counter = 1
    return limit


def nonlocal_outer():
    total = 0

    def inner():
        nonlocal total
        total += counter
        return total, limit

    return inner


def lambdas():
    f = lambda counter: counter + limit
    g = lambda: counter + limit
    h = lambda *names, **limit: (names, limit, counter)
    i = lambda x=counter, y=limit: x + y
    j = lambda: (lambda counter: counter)(limit)
    k = lambda: lambda: counter
    return f, g, h, i, j, k, handler(), f(1), limit(2)


def comprehensions(items):
    a = [counter for counter in items]
    b = [limit for x in items]
    c = {counter: limit for counter, y in items}
    d = {limit for limit in names}
    e = (names for names in names)
    f = [[limit for z in counter] for counter in items]
    g = [x for x in items if x > limit if counter]
    h = [(y := limit) for x in items]
    i = [x for x in [counter for counter in names]]
    j = [x async for x in items if await pkg.check(x)]
    k = [x for x, (counter, *limit) in items]
    return a, b, c, d, e, f, g, h, i, j, k, y


def walrus(data):
    if (n := len(data)) > limit:
        return n
    while (counter := data.pop()):
        print(counter)
    return [m for x in data if (m := x + limit)], m


class Body:
    limit = 5
    doubled = limit * 2
    table = [limit for _ in range(3)]
    fn = lambda self: limit

    def method(self):
        return limit, counter

    class Nested:
        inner_limit = limit
        counter = counter

        def method(self):
            return counter, limit

    for index in range(limit):
        squares = index * index

    with pkg.open() as resource:
        pass

    try:
        pass
    except Exception as error:
        kept = error


def exceptions():
    try:
        pass
    except (ValueError, pkg.Error) as limit:
        return limit
    except* TypeError as counter:
        return counter
    finally:
        return names


def with_as():
    with pkg.open() as counter, pkg.open() as (limit, names):
        return counter, limit, names


def loops():
    for counter, (limit, *names) in registry.items():
        pass
    else:
        return counter
    async for handler in registry:
        handler()


def deletes():
    del counter
    del names[0], limit.attr
    return handler


def nested_def_binds():
    def limit():
        return counter

    class counter:
        value = limit

    return limit(), counter()


def defaults_run_outside(counter=counter, *, limit: int = limit) -> names:
    return counter


@registry.register(limit)
def decorated(limit):
    return limit


def match_statement(command):
    match command:
        case [counter, *names]:
            return counter
        case {"k": limit, **rest}:
            return limit
        case pkg.Point(x=0, y=handler) | pkg.Other(handler):
            return handler
        case str() as text if text == limit:
            return text
        case registry.CONSTANT:
            return 1
        case (1 | 2) as number:
            return number
        case _:
            LOCAL_IN_MATCH = 1
            return counter


match limit:
    case 1:
        MATCH_VAR = 1

        def in_match():
            return counter

    case other_name:
        class InCase:
            pass


match = 1
case = match
type = case
print(match, case, type)
