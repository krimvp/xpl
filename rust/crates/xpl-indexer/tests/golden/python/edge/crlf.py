import os
from pkg import Queue

LIMIT = 1


class Windows(Queue):
    """Docstring
    over lines."""

    name: str = "w"

    def run(self, q: Queue) -> "Queue":
        self.q = q
        return os.path.join(
            "a",
            "b",
        )


def tail():
    return Windows().run(LIMIT)


value = "é😀"; other = LIMIT
last = tail()