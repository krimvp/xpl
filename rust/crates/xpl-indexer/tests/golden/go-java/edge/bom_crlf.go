package edge

import (
	"fmt"
	"os"
)

// Bom has a byte order mark and CRLF line ends.
type Bom struct {
	Name string
	Size int
}

func (b *Bom) Print() {
	fmt.Fprintln(os.Stderr, b.Name, "café 😀"); b.Size++
	b.Name = `raw
string`
}

func crlf() (int, error) {
	b := &Bom{}
	b.Print()
	return fmt.Println(b.
		Name)
}
