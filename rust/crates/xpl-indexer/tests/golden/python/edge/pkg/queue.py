from __future__ import annotations

import queue
import logging.handlers
from typing import TYPE_CHECKING

from . import config
from .config import LIMIT
from .. import outside
from ... import far_outside
from .sub.deep.mod import go
from pkg import helper
from ns.tools import wrench
from tools import wrench as short

if TYPE_CHECKING:
    from .sub import Sub


class Meta(type):
    pass


class Job:
    def __init__(self, *args):
        self.args = args
        self.sub: Sub | None = None

    def run(self) -> "Job":
        return self


class Queue:
    make = Job

    def __init__(self):
        self.jobs: list[Job] = []
        self.limit = LIMIT
        self.handler = logging.handlers.QueueHandler(queue.Queue())

    def pop(self) -> Job:
        return self.jobs.pop()

    def push(self, job: Job) -> None:
        self.jobs.append(job)
        wrench.turn(job)


class Box:
    pass
