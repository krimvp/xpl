# The change of the live guide of go-jobrunner. `regenerate.sh` runs this in a committed copy of the fixture,
# with its helpers `insert <file> <line> <text>` and `replace <file> <line> <text>`.
insert internal/runner/runner.go 76 '	r.logf("dispatch loop started")' # inside Runner.Dispatch
cat >>internal/queue/queue.go <<'GO'

// Empty is a new function: every line of it is added.
func (q *Queue) Empty() bool {
	return q.Len() == 0
}
GO
mkdir internal/store # a new folder: a new part
cat >internal/store/disk.go <<'GO'
// Package store keeps jobs on disk so that they survive a restart.
package store

// DiskStore holds the ids of the saved jobs.
type DiskStore struct {
	ids []string
}

// Save remembers one job.
func (s *DiskStore) Save(id string) {
	s.ids = append(s.ids, id)
}
GO
git rm -q -r internal/metrics            # a whole folder is gone
git rm -q internal/queue/deadletter.go   # a file of a folder that stays
git mv internal/worker/pool.go internal/worker/leases.go
echo '// checked by hand' >>internal/runner/retry_test.go
