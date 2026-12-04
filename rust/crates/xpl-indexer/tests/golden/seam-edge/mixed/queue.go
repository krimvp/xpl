package mixed

type Queue struct {
	items []int
}

func (q *Queue) Push(x int) {
	q.items = append(q.items, x)
}

func (q *Queue) Pop() int {
	last := q.items[len(q.items)-1]
	q.items = q.items[:len(q.items)-1]
	return last
}

func NewQueue() *Queue {
	return &Queue{}
}
