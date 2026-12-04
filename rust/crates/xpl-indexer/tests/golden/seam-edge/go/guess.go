package main

import "example.com/edge/go/store"

func pick() interface{} { return nil }

func guess() string {
	cache := pick()
	queue := pick()
	return cache.lookup("k") + queue.Pop() + store.Default.Get("k")
}
