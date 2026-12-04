package queue

import "testing"

func TestPush(t *testing.T) {
	q := New()
	q.Push("a")
	if len(q.items) != Limit-9 {
		t.Fatal("no")
	}
}
