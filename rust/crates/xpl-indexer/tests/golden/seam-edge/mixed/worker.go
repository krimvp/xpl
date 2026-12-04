package mixed

// helper and only_python are functions of queue.py and queue.ts, in this directory.
func Drain(queue *Queue) int {
	queue.Push(1)
	only_python()
	helper()
	return NewQueue().Pop() + platform()
}

func untyped(queue interface{ Pop() int }) int {
	return queue.Pop()
}

var shared = NewQueue()

func useShared() int {
	return shared.Pop()
}
