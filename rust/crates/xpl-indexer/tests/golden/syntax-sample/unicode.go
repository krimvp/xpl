package main

import "fmt"

// Größe 😀
type Größe struct{ 値 int }

func (g *Größe) Méthode(s string) string { r := "日本語" + s; fmt.Println("😀", r); return r }
