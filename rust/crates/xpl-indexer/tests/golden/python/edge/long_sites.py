import os
from pkg import make

LIMIT = 1


class Long:
    def run(self):
        self.result = make(
            1,
            2,
            3,
            4,
            5,
            6,
            7,
            8,
            9,
        )
        self.eleven = make(
            1,
            2,
            3,
            4,
            5,
            6,
            7,
            8,
            9,
            10,
        )
        self.ten = make(
            1,
            2,
            3,
            4,
            5,
            6,
            7,
            8,
        )
        x = (
            self
            .a
            .b
            .c
            .d
            .e
            .f
            .g
            .h
            .i
            .j
            .k
            .l
        )
        y = (
            os
            .path

            .join


            (
                "a",
                "b",
                "c",
                "d",
                "e",
                "f",
                "g",
            )
        )
        (
            self
            .
            long_target
        ) = (
            1,
            2,
            3,
            4,
            5,
            6,
        )
        return self.method(lambda: [
            LIMIT,
            LIMIT,
            LIMIT,
            LIMIT,
            LIMIT,
            LIMIT,
            LIMIT,
            LIMIT,
            LIMIT,
            LIMIT,
        ])


@make(
    1,
    2,
    3,
    4,
    5,
    6,
    7,
    8,
    9,
    10,
)
class Decorated(
    Long,
    os.PathLike,
):
    pass
