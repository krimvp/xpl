package edge

import (
	"io"
	"sync"

	"example.com/other/queue"
)

type Base struct {
	ID   int
	name string
}

func (b *Base) Name() string { return b.name }
func (b Base) Ident() int    { return b.ID }

type Mid struct {
	Base
	*sync.Mutex
	queue.Queue
	io.Reader
	Extra struct {
		A, B int
		Deep struct {
			C struct {
				D struct {
					E struct{ F int }
				}
			}
		}
	}
	_    int
	x, y float64 `json:"x"`
}

type Top struct {
	*Mid
	List[int]
	Pair[string, int]
	fn func(a int, b string) (c error)
	ch chan<- *Base
	m  map[string][]*Mid
}

type Reader interface {
	io.Reader
	Read2(p []byte) (n int, err error)
}

type ReadCloser interface {
	Reader
	io.Closer
	Close2() error
}

type Namer interface {
	Name() string
}

type Identer interface {
	Namer
	Ident() int
}

type cycleA struct{ *cycleB }
type cycleB struct{ *cycleA }

func (cycleA) A() {}
func (cycleB) B() {}

type AB interface {
	A()
	B()
}

type closer interface{ close() }

func (t *Top) close() {}

func (t *Top) Use() {
	t.Lock()
	defer t.Unlock()
	t.Mid.Base.ID++
	t.ID = t.Ident() + 1
	t.name = t.Name()
	t.Extra.A, t.Extra.B = 1, 2
	t.Extra.Deep.C.D.E.F--
	t.Push("x")
	_ = t.m["k"][0].Base.name
	t.fn(1, "a")
	t.ch <- &t.Mid.Base
	var c closer = t
	c.close()
	(*t).Mid.Lock()
	(&t.Mid.Base).Name()
}
