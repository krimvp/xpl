from . import models
from .models import User


class Repo:
    def find(self, name: str) -> "User":
        return models.User.load(self)

    def all(self):
        user = self.find("a")
        user.save()
        return [user]
