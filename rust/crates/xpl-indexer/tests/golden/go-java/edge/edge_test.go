package edge

import (
	"testing"

	"example.com/edge/sub/pkg"
	"example.com/other/queue"
)

func TestHello(t *testing.T) {
	t.Run("sub", func(t *testing.T) {
		t.Parallel()
		if _, err := Hello(); err != nil {
			t.Fatalf("hello: %v", err)
		}
	})
	_ = pkg.Run
	_ = queue.New()
}

func BenchmarkSum(b *testing.B) {
	for i := 0; i < b.N; i++ {
		Sum(1, 2, 3)
	}
}

func ExampleHello() {}
