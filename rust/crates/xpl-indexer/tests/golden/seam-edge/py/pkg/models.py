from __future__ import annotations

from typing import TYPE_CHECKING

from .util import EventBus, bus

if TYPE_CHECKING:
    from .repo import Repo


class Mixin:
    def describe(self) -> str:
        return "mixin"

    def save(self) -> None:
        pass


class Base:
    name: str = "base"

    def save(self) -> None:
        bus.emit("saved")

    def clone(self) -> "Base":
        return self


class User(Base, Mixin):
    repo: Repo

    def __init__(self, repo: Repo) -> None:
        self.repo = repo
        self.events = EventBus()

    @property
    def name(self) -> str:
        return "user"

    def save(self) -> None:
        super().save()
        super().describe()
        self.repo.find(self.name)
        self.events.emit("user")
        self.clone().save()

    @classmethod
    def load(cls, repo: Repo) -> "User":
        return cls(repo)


def read_name(user: User, base: Base) -> str:
    return user.name + base.name
