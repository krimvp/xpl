package edge

import (
	"io"
	"time"
)

type (
	Duration = time.Duration
	Writer   = io.Writer
	MyTime   time.Time
	Fn       func(int) (string, error)
	Chan     <-chan int
	Ptr      *Base
	Slice    []Base
	Arr      [4]Base
	MapT     map[string]*Base
	Named    Base
	Paren    (Base)
	Empty    struct{}
	EmptyI   interface{}
	Nested   = Slice
	Chain    = Nested
)

func (f Fn) Call(i int) (string, error) { return f(i) }
func (s Slice) First() Base              { return s[0] }
func (m MapT) Get(k string) *Base        { return m[k] }
func (n Named) Hello() string            { return n.name }
func (c Chain) Second() Base             { return c[1] }
func (d Duration) Odd() bool             { return d%2 == 1 }
func (Empty) Nothing()                   {}
func (p Ptr) Bad()                       {}
func (*Paren) Method()                   {}
func (a *Arr) Len() int                  { return len(a) }

func useAliases(w Writer, d Duration) {
	var s Slice
	s.First().Name()
	var c Chain
	c.Second().Ident()
	c.First()
	var m MapT
	m.Get("k").Name()
	m["k"].Name()
	var n Named
	n.Hello()
	n.ID = 1
	w.Write(nil)
	d.Seconds()
	var t MyTime
	_ = time.Time(t).Unix()
	var f Fn = func(i int) (string, error) { return "", nil }
	f.Call(1)
	f(2)
	var arr Arr
	arr[0].Name()
	arr.Len()
}
