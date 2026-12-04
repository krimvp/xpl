from .queue import Job

LIMIT = 1


class Stubbed:
    def run(self, job):
        return job

    def get(self, key):
        return Job()


def helper(x=1):
    return Stubbed()
