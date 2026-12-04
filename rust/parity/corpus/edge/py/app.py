"""A small Python module: a class, a subclass, an enum, a decorator, non-ASCII names."""
from __future__ import annotations

import enum
from dataclasses import dataclass


class Farbe(enum.Enum):
    ROT = "rot"
    GRÜN = "grün"


@dataclass
class Item:
    name: str
    größe: int = 0

    def label(self) -> str:
        return f"{self.name} 😀 {self.größe}"


class Special(Item):
    def label(self) -> str:
        return "★ " + super().label()


def décor(fn):
    def wrapper(*args, **kwargs):
        return fn(*args, **kwargs)

    return wrapper


@décor
def make(name: str) -> Item:
    s = "日本語"; item = Special(name, len(s)); return item


if __name__ == "__main__":
    print(make("x").label())
