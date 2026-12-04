import pkg
import pkg.util as u
from pkg import User, ModelBase, starred, first, util, missing
from pkg.models import *
from pkg import repo


def run(queue, user):
    pkg.util.helper()
    u.helper()
    util.bus.emit("x")
    starred()
    first()
    made = User(repo.Repo())
    made.save()
    made.repo.all()
    ModelBase().save()
    queue.pop()
    user.save()
    str.join(",", [])
    object.__new__(User)
    return read_name(made, ModelBase())


class Local:
    def go(self):
        def inner():
            return self.go()

        return inner()
