package store

type Getter interface {
	Get(key string) string
}

type Cached struct {
	*Store
	Getter
}

func read(g Getter, c Cached) string {
	return g.Get("a") + c.Get("b")
}
