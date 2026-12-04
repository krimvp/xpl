# The change of the live guide of py-jobrunner. `regenerate.sh` runs this in a committed copy of the fixture,
# with its helpers `insert <file> <line> <text>` and `replace <file> <line> <text>`.
replace jobrunner/runner.py 51 '        """Starts the dispatch loop in the background."""' # a changed line in Runner.start
insert jobrunner/runner.py 62 '        self._log("dispatch loop started")'               # an added line in Runner.dispatch
mkdir jobrunner/store # a new folder: a new part
: >jobrunner/store/__init__.py
cat >jobrunner/store/disk.py <<'PY'
"""Keeps jobs on disk so that they survive a restart."""

from ..queue import Job


class DiskStore:
    def __init__(self) -> None:
        self.jobs: list[Job] = []

    def save(self, job: Job) -> None:
        self.jobs.append(job)
PY
cat >jobrunner/audit.py <<'PY'
def audit(message: str) -> str:
    return f"audit: {message}"
PY
git rm -q jobrunner/metrics.py
echo '# checked by hand' >>tests/test_retry.py
