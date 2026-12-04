package main

import (
	"context"
	"fmt"
	"net/http"

	"example.com/edge/go/store"
	"github.com/gin-gonic/gin"
	"github.com/go-chi/chi/v5"
)

const base = "/v1"

type handlers struct {
	store *store.Store
}

func (h *handlers) User(w http.ResponseWriter, r *http.Request) {
	h.store.Get("user")
}

func getOrder(w http.ResponseWriter, r *http.Request) {
	store.Default.Get("order")
}

func serve(w http.ResponseWriter, r *http.Request) {}

func ping(c *gin.Context) {}

func routes(h *handlers) {
	mux := http.NewServeMux()
	http.HandleFunc("GET /orders/{id}", getOrder)
	http.Handle("/static/", http.HandlerFunc(serve))
	mux.HandleFunc("/items/{$}", func(w http.ResponseWriter, r *http.Request) {
		fmt.Fprint(w, "items")
	})
	mux.HandleFunc("POST example.com/hooks/{rest...}", serve)

	r := chi.NewRouter()
	r.Route(base, func(r chi.Router) {
		r.Get("/users/{id}", h.User)
		r.Method("PUT", "/users/{id}", http.HandlerFunc(serve))
		r.Route("/admin", func(r chi.Router) {
			r.Delete("/users/{id}", serve)
		})
	})

	g := gin.Default()
	api := g.Group("/gin")
	api.GET("/ping", ping)
	v2 := api.Group("/v2")
	v2.Any("/any/:name", middleware, ping)
	r.toString("/odd", serve)
}

func middleware(c *gin.Context) {}

func calls(ctx context.Context, id int, apiClient *http.Client) {
	http.Get("http://localhost:8080/orders/" + fmt.Sprint(id))
	apiClient.Get(fmt.Sprintf("/v1/users/%d", id))
	apiClient.Post("/hooks/a/b", "application/json", nil)
	http.NewRequest(http.MethodPut, base+"/users/1", nil)
	http.NewRequestWithContext(ctx, "GET", "/gin/ping", nil)
	http.NewRequest(method(), "/odd", nil)
	http.NewRequest("DELETE", "/v1/admin/users/9", nil)
	http.Post("/gin/v2/any/x", "text/plain", nil)
	http.Get(`/items/`)
	http.Get("https://golang.org/dl")
}

func method() string { return "GET" }

func main() {
	routes(&handlers{store: store.New()})
}
