package queue

type Queue struct{ items []string }

func New() *Queue { return &Queue{} }

func (q *Queue) Push(s string) { q.items = append(q.items, s) }
