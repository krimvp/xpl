"""The package: re-exports and submodule exports."""
from .queue import Queue, Job
from .queue import Queue as Q2
from . import config
from . import config as cfg, sub
from .sub import deep
from .sub.deep import mod as deep_mod
from .config import *
from .missing import nothing
from pkg.queue import Meta
import pkg.sub
import pkg.sub.deep.mod as absolute_mod

__all__ = ["Queue", "Job", "config", "helper"]


def helper():
    return Queue(), cfg.LIMIT, deep_mod.go()


def make(*args):
    return Job(*args)
