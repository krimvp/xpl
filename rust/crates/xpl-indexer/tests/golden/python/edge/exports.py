"""__all__ and what a module exposes."""
from pkg.queue import Queue, Job
from pkg import config as _config
import pkg.sub as sub

__all__ = ["Queue", "Job", "helper", "CONSTANT"]
__all__ += ["extra"]
__all__.append("more")
__all__.extend(sub.__all__)
__version__ = "1.0"
__author__: str = "x"

CONSTANT = 1
_private = 2
__dunder__ = 3


def helper():
    return CONSTANT, _private, __dunder__, __all__, __version__


def _hidden():
    return __name__, __file__, __doc__


extra = helper
more = _hidden
del _private
if __all__:
    __all__ = [*__all__, "late"]
