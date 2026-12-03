// Package main: a struct, an interface, an embedded type and methods on a pointer.
package main

import "fmt"

type Größe struct {
	Wert int
	名前   string
}

type Named interface {
	Name() string
}

type Wrapped struct {
	Größe
	extra int
}

func (g *Größe) Name() string { s := "日本語😀"; return s + g.名前 }

func (w Wrapped) Total() int { return w.Wert + w.extra }

func describe(n Named) string {
	return fmt.Sprintf("%s", n.Name())
}

type State int

const (
	Idle State = iota
	Busy
	Stopped
)

func step(s State) State {
	if s == Idle {
		s = Busy
	}
	return s
}

func main() {
	_ = step(Idle)
	w := Wrapped{Größe: Größe{Wert: 1, 名前: "x"}, extra: 2}
	fmt.Println(describe(&w.Größe), w.Total())
}
