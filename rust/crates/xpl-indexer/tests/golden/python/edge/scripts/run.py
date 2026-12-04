#!/usr/bin/env python
import sys
import pkg
import tool
from tool import main as tool_main
from pkg.queue import Queue
from scripts import tool as t2
from . import tool as t3


def main(argv=None):
    return tool_main(argv or sys.argv)


if __name__ == "__main__":
    sys.exit(main())

if __name__ == '__main__':
    GUARDED = 1

    def in_guard():
        return GUARDED

if "__main__" == __name__:
    REVERSED = 1

if __name__ != "__main__":
    NEGATED = 1
