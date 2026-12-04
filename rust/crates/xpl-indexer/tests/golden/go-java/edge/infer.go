package edge

import (
	"bytes"
	"errors"
	"os"
	"strings"
	"sync"
	"time"
)

type Store struct {
	mu    sync.RWMutex
	items map[string]*Item
	clock func() time.Time
	next  *Store
	buf   bytes.Buffer
}

type Item struct {
	Key     string
	Expires time.Time
	owner   *Store
}

func NewStore() *Store            { return &Store{items: map[string]*Item{}} }
func newItem(k string) (*Item, error) { return &Item{Key: k}, nil }
func both() (*Store, *Item)       { return nil, nil }
func value() Item                 { return Item{} }
func (s *Store) Get(k string) *Item { return s.items[k] }
func (s *Store) Next() *Store     { return s.next }
func (i *Item) Owner() *Store     { return i.owner }
func (i Item) Copy() Item         { return i }

var global = NewStore()
var globalItem, globalErr = newItem("g")
var typed *Store = nil
var viaNew = new(Store)
var viaLit = Store{}
var viaAddr = &Item{}
var viaField = global.next
var viaMethod = global.Get("x")
var viaConv = (*Store)(nil)
var viaFunc = func() *Store { return nil }
var viaSlice = []*Item{}
var viaMap = map[string]Item{}
var viaChan = make(chan *Item)
var viaPkg = strings.NewReader("x")
var viaErr = errors.New("x")

func infer(param *Store, items []*Item, byKey map[string]Item, variadic ...*Item) {
	a := NewStore()
	a.Get("k").Owner().Next().Get("z")
	b, err := newItem("k")
	b.Owner().mu.Lock()
	_ = err
	c, d := both()
	c.Next()
	d.Owner()
	e := value()
	e.Copy().Owner()
	f := &e
	f.Copy()
	g := *f
	g.Owner()
	h := a.items["k"]
	h.Owner()
	i := items[0]
	i.Owner()
	j := byKey["k"]
	j.Copy()
	k := variadic[0]
	k.Owner()
	l := param
	l.Next()
	m := a.next.next
	m.Get("q")
	n := new(Item)
	n.Owner()
	o := Item{Key: "o"}
	o.Copy()
	p := &Store{}
	p.Next()
	q := (*Store)(nil)
	q.Next()
	r := a.clock()
	r.Unix()
	s := time.Now()
	s.Add(time.Second)
	t := global
	t.Next()
	u := viaMethod
	u.Owner()
	var v *Item
	v.Owner()
	var w, x Store
	w.Next()
	x.Next()
	var y = a
	y.Next()
	var z, zz = both()
	z.Next()
	zz.Owner()
	for _, it := range items {
		it.Owner()
	}
	for key, it := range byKey {
		_ = key
		it.Copy()
	}
	for _, it := range a.items {
		it.Owner()
	}
	for it := range viaChan {
		it.Owner()
	}
	if aa := a.Get("k"); aa != nil {
		aa.Owner()
	}
	switch bb := a.Next(); {
	case bb != nil:
		bb.Get("k")
	}
	func(inner *Item) { inner.Owner() }(b)
	cb := func(inner Item) (out *Store) {
		out = inner.Owner()
		out.Next()
		return
	}
	cb(e).Next()
	a = nil
	a.Next()
	b, again := newItem("b")
	_ = again
	b.Owner()
	f1, _ := os.Open("f")
	f1.Close()
	var buf bytes.Buffer
	buf.WriteString("x")
	a.buf.Reset()
	pkg := viaPkg
	pkg.Len()
	shadow := a
	{
		shadow := b
		shadow.Owner()
	}
	shadow.Next()
	NewStore().Get("k").Copy()
	(&Store{}).Get("k")
	Store{}.items["k"].Owner()
	viaFunc().Next()
	viaSlice[0].Owner()
	viaMap["k"].Copy()
	(<-viaChan).Owner()
	typed.Next()
	viaNew.Next()
	viaLit.Next()
	viaAddr.Owner()
	viaField.Next()
	viaConv.Next()
	viaErr.Error()
	globalItem.Owner()
	_ = globalErr
}
