package edge

import (
	"encoding/json"
	"net/http"
)

var config struct {
	Host string `json:"host"`
	Port int
	TLS  struct {
		Cert, Key string
	}
	Hooks []struct {
		Name string
		Run  func() error
	}
	Lookup map[string]struct{ N int }
	ptr    *struct{ Z int }
}

var point = struct{ X, Y int }{1, 2}

var table = []struct {
	name string
	want int
}{
	{"a", 1},
	{name: "b", want: 2},
}

func handler(w http.ResponseWriter, r *http.Request) {
	var body struct {
		ID   string `json:"id"`
		Tags []string
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	config.Host = body.ID
	config.TLS.Cert = "c"
	config.Hooks[0].Name = "h"
	config.Hooks[0].Run()
	config.Lookup["a"] = struct{ N int }{1}
	config.ptr.Z++
	point.X, point.Y = point.Y, point.X
	for _, tc := range table {
		_ = tc.name
		tc.want++
	}
	for i := range table {
		table[i].want = i
	}
	resp := struct {
		OK bool `json:"ok"`
	}{OK: true}
	resp.OK = false
	json.NewEncoder(w).Encode(resp)
	w.Header().Set("a", "b")
	r.URL.Query().Get("q")
	http.HandleFunc("/", handler)
	mux := http.NewServeMux()
	mux.Handle("/x", http.HandlerFunc(handler))
	srv := &http.Server{Addr: config.Host, Handler: mux}
	srv.ListenAndServe()
	var iface interface {
		Do() error
		http.Handler
	}
	iface.Do()
	iface.ServeHTTP(w, r)
	var fn func(struct{ A int }) struct{ B int }
	_ = fn(struct{ A int }{1}).B
	ch := make(chan struct{ V int }, 1)
	v := <-ch
	v.V++
	v2, ok := <-ch
	_, _ = v2.V, ok
	arr := [2]struct{ Q int }{}
	arr[0].Q = 1
	for k, val := range config.Lookup {
		_, _ = k, val.N
	}
	for range table {
	}
	for idx := range 10 {
		_ = idx
	}
}
