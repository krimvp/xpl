import glob
import os
from pathlib import Path

HERE = Path(__file__).parent


def direct():
    return open("py/data.json").read()


def beside():
    return (Path(__file__).parent / "data.json").read_text()


def joined():
    return open(os.path.join("py", "conf.toml"))


def discovered():
    return [
        glob.glob("py/pkg/*.py"),
        Path("py").rglob("*.json"),
        Path(__file__).parent.glob("*.toml"),
        Path("py").joinpath("pkg").glob("s*.py"),
    ]


def inferred(name):
    return open(name or "py/data.json")


def outside():
    return [open("/etc/passwd"), open("C:\\temp\\x"), Path("..").rglob("*.py")]
