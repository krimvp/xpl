package edge

func init() { dup() }

func init() { dup() }

func init() {}

func dup() {}

func dup() {}

func dup(x int) int { return x }

type Dup struct{ A int }

type Dup struct{ B string }

type Dup interface{ M() }

func (d Dup) M()  {}
func (d *Dup) M() {}
func (d Dup) M()  {}

var dupVar = 1
var dupVar = 2

const dupVar = 3

func _() {}
func _() {}

var _, _ = 1, 2

type _ struct{ hidden int }

type T1 struct {
	A int
	A string
	_ int
	_ int
}

type I1 interface {
	M()
	M()
}

func (T1) init() {}
