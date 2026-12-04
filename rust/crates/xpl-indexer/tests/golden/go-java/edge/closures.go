package edge

import (
	"context"
	"fmt"
	"sort"
	"sync"
	"time"
)

type Handler func(ctx context.Context, job *Job) error

type Job struct {
	ID       string
	Attempts int
	Payload  struct {
		Raw  []byte
		Meta map[string]any
	}
	done chan struct{}
}

type Runner struct {
	mu       sync.Mutex
	handlers map[string]Handler
	jobs     []*Job
	limit    int
}

var defaultRunner = &Runner{handlers: map[string]Handler{}}

var workers, timeout = 4, time.Second

func (r *Runner) Register(name string, h Handler) *Runner {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.handlers[name] = h
	return r
}

func (r *Runner) Run(ctx context.Context) (err error) {
	var wg sync.WaitGroup
	results := make(chan error, len(r.jobs))
	for i, job := range r.jobs {
		wg.Add(1)
		go func(i int, job *Job) {
			defer wg.Done()
			h, ok := r.handlers[job.ID]
			if !ok {
				results <- fmt.Errorf("no handler %d", i)
				return
			}
			results <- h(ctx, job)
		}(i, job)
	}
	go func() {
		wg.Wait()
		close(results)
	}()
	r.limit = workers
	retry := func(job *Job) bool {
		job.Attempts++
		return job.Attempts < r.limit
	}
	sort.Slice(r.jobs, func(a, b int) bool { return r.jobs[a].ID < r.jobs[b].ID })
	func() {
		r := 1
		_ = r
		r++
	}()
	for {
		select {
		case e, ok := <-results:
			if !ok {
				return err
			}
			if e != nil {
				err = e
			}
		case <-ctx.Done():
			return ctx.Err()
		case v := <-r.jobs[0].done:
			_ = v
		case results <- nil:
		case <-time.After(timeout):
			timeout *= 2
			_ = retry(r.jobs[0])
		default:
		}
	}
}

func (r *Runner) shadow(r2 *Runner) {
	r, r2 = r2, r
	r.limit = 1
	func(r int) { _ = r }(2)
	{
		r := &Job{}
		r.Attempts = 3
		r.Payload.Raw = nil
		r.Payload.Meta["k"] = 1
	}
	r.limit++
}

func labels(xs [][]int) int {
outer:
	for i := 0; i < len(xs); i++ {
	inner:
		for _, x := range xs[i] {
			switch {
			case x < 0:
				continue outer
			case x == 0:
				break inner
			case x > 100:
				goto done
			}
		}
	}
done:
	return workers
}

func typeSwitch(v any) string {
	switch t := v.(type) {
	case nil:
		return "nil"
	case *Job:
		return t.ID
	case Runner, *Runner:
		return fmt.Sprint(t)
	case fmt.Stringer:
		return t.String()
	case interface{ Name() string }:
		return t.Name()
	case []byte, string:
		return "bytes"
	default:
		_ = t
	}
	switch v.(type) {
	case error:
	}
	if j, ok := v.(*Job); ok {
		return j.ID
	}
	s := v.(fmt.Stringer).String()
	n := v.(interface{ Len() int }).Len()
	_ = n
	return s
}

func longCall() {
	defaultRunner.Register(
		"a",
		func(ctx context.Context, job *Job) error {
			_ = ctx
			_ = job
			job.Attempts = 1
			job.Attempts += 2
			job.Attempts -= 1
			job.Attempts *= 2
			return nil
		},
	).Register("b", nil).
		Run(context.Background())
	defaultRunner.
		handlers["x"] = func(ctx context.Context, job *Job) error {
		a := 1
		b := 2
		c := 3
		d := 4
		e := 5
		f := 6
		g := 7
		h := 8
		_, _, _, _, _, _, _, _ = a, b, c, d, e, f, g, h
		return nil
	}
	lit := Runner{
		handlers: map[string]Handler{
			"one": nil,
			"two": nil,
			"three": func(ctx context.Context, job *Job) error {
				return nil
			},
			"four": nil,
			"five": nil,
			"six":  nil,
		},
		limit: workers,
	}
	_ = lit
	xs := []Job{{ID: "a"}, {ID: "b"}}
	ps := []*Job{{ID: "a"}, &Job{ID: "b"}}
	m := map[Kind]Job{KindA: {ID: "a"}}
	arr := [...]Runner{{limit: 1}}
	xs[0].Attempts, ps[1].ID = 1, "c"
	xs[0], xs[1] = xs[1], xs[0]
	arr[0].limit--
	m[KindB] = Job{}
	fn := []func(){longCall}
	fn[0]()
	(longCall)()
	((defaultRunner.shadow))(nil)
	_ = (*Runner)(nil)
	_ = (Runner)(lit)
	_ = (*Job)(ps[0])
	_ = Handler(nil)
	_ = []byte("x")
	_ = struct{ X int }{X: 1}
	_ = (&Runner{}).limit
	_ = Runner{}.limit
	_ = context.Context(nil)
}
