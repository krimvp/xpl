package pkg

import (
	"example.com/edge"
	"example.com/edge/sub/api/v1"
	v2 "example.com/edge/sub/v2"
	"example.com/other/queue"
)

type Service struct {
	Q   *queue.Queue
	API v1.Client
}

func Run(s *Service) {
	edge.Hello()
	s.Q.Push(v2.Name)
	s.API.Call()
}
