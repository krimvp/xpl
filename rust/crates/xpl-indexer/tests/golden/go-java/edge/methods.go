package edge

import (
	"errors"
	"fmt"
	"os"
	str "strings"
)

type Kind int

const (
	KindA Kind = iota
	KindB
	KindC, KindD = iota, iota * 2
	_
	kindLast
)

const single = 1 << iota

const x, y = 1, 2

var (
	ErrNotFound = errors.New("not found")
	registry    = map[Kind]string{KindA: "a", KindB: "b"}
	a, b, _     = 1, "two", 3.0
	count       int
	out         = os.Stdout
)

var lone, pair = os.Open("x")

var _ = fmt.Sprintf

func (k Kind) String() string {
	switch k {
	case KindA:
		return "A"
	case KindB, KindC:
		return registry[k]
	default:
		return str.ToUpper(fmt.Sprintf("kind(%d)", int(k)))
	}
}

func (k *Kind) Set(v int) { *k = Kind(v) }

func (Kind) unnamed() {}

func (_ Kind) blank() {}

func (k Kind) multi() (int, string, error) {
	return int(k), k.String(), nil
}

func (k Kind) named() (n int, s string, err error) {
	n, s = int(k), k.String()
	if n > count {
		err = ErrNotFound
		return
	}
	count += n
	count++
	registry[k] = s
	return n, s, err
}

func init() {
	count = 1
	registry[kindLast] = "last"
}

func init() {
	a, b = 2, "three"
	lone, pair = nil, nil
}

func Hello() (*os.File, error) {
	f, err := os.Open("hello")
	if err != nil {
		return nil, fmt.Errorf("open: %w", err)
	}
	defer f.Close()
	k := KindA
	k.Set(2)
	n, s, err := k.named()
	if n2, _, err := k.multi(); err == nil {
		n = n2
	} else if s == "" {
		n = -n
	}
	fmt.Fprintln(out, n, s, single, x, y)
	var kp *Kind = &k
	(*kp).Set(3)
	kp.unnamed()
	method := k.String
	expr := Kind.String
	ptrExpr := (*Kind).Set
	_ = method()
	_ = expr(k)
	ptrExpr(kp, 1)
	return f, err
}

func main() {
	if _, err := Hello(); err != nil {
		panic(err)
	}
	println(len(registry), cap([]int{}))
	var e error = ErrNotFound
	_ = e.Error()
	type local struct{ v int }
	l := local{v: 1}
	l.v++
	_ = new(Kind)
	_ = make([]Kind, 0)
	p := new(Top)
	p.Use()
	q := *p
	q.Use()
	r := (&q).Mid
	r.Lock()
}
