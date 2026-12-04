from typing import overload
from .queue import Job

LIMIT: int

class Stubbed:
    name: str
    def run(self, job: Job) -> Job: ...
    @overload
    def get(self, key: int) -> Job: ...
    @overload
    def get(self, key: str) -> None: ...

def helper(x: int = ...) -> Stubbed: ...
