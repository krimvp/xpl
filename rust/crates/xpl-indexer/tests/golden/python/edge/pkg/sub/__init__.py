from .. import config
from ..queue import Queue
from . import deep
from .deep import mod
from ...too_far import x
from .... import way_too_far

__all__ = ["first", "second"]


class Sub:
    pass


def first():
    return config.LIMIT


second = third = first
