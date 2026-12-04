package edge

import (
	"cmp"
	"fmt"
)

type Number interface {
	~int | ~int64 | ~float64
}

type Stringish interface {
	~string
	fmt.Stringer
}

type Ordered[T cmp.Ordered] interface {
	Less(other T) bool
}

type Pair[K comparable, V any] struct {
	Key   K
	Value V
	next  *Pair[K, V]
}

type List[T any] []T

type Tree[T interface{ ~int | ~string }] struct {
	Left, Right *Tree[T]
	Val         T
}

type Alias = Pair[string, int]
type GenericAlias[T any] = List[T]

func Map[T, U any](xs []T, f func(T) U) []U {
	out := make([]U, 0, len(xs))
	for _, x := range xs {
		out = append(out, f(x))
	}
	return out
}

func Sum[T Number](xs ...T) (total T) {
	for _, x := range xs {
		total += x
	}
	return
}

func (p *Pair[K, V]) Swap() Pair[K, V] { return Pair[K, V]{Key: p.Key, Value: p.Value} }

func (p Pair[K, _]) First() K { return p.Key }

func (l List[T]) Len() int { return len(l) }

func (t *Tree[T]) Insert(v T) *Tree[T] {
	if t == nil {
		return &Tree[T]{Val: v}
	}
	t.Left = t.Left.Insert(v)
	return t
}

func useGenerics() {
	p := Pair[string, int]{Key: "a", Value: 1}
	q := &Pair[string, List[int]]{}
	_ = p.Swap()
	_ = q.First()
	ys := Map[int, string]([]int{1}, func(i int) string { return fmt.Sprint(i) })
	zs := Map([]string{"a"}, func(s string) int { return len(s) })
	n := Sum[float64](1, 2)
	m := Sum[int](3)
	var l List[string]
	_ = l.Len()
	var a Alias
	a.Key = "k"
	var t *Tree[int]
	t = t.Insert(1)
	_, _, _, _ = ys, zs, n, m
	conv := List[int](nil)
	_ = conv
}

type Constraint interface {
	Number
	String() string
}

type Embeds interface {
	fmt.Stringer
	error
	any
	Ordered[int]
	comparable
}

type Literal interface {
	[]byte | map[string]int
}

type any2 = interface{}
