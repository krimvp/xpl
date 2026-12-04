package store

type Store struct {
	items map[string]string
	inner *cache
}

type cache struct{}

func (c *cache) lookup(key string) string { return key }

func New() *Store {
	return &Store{items: map[string]string{}}
}

func (s *Store) Get(key string) string {
	s.inner.lookup(key)
	return s.items[key] + platformPath()
}

var Default = New()

func use() string {
	return Default.Get("x")
}
