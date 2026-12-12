package main

import (
	"context"
	"crypto/rand"
	"net/http"
	"sync"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/catalog"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const viewClientHeader = "X-Reeflat-View-Client"
const viewClientLifetime = 5 * time.Minute

type webViewClient struct {
	id      string
	expires time.Time
	timer   *time.Timer
}

type webViewClients struct {
	mu      sync.Mutex
	active  map[string]*webViewClient
	release func(string)
}

func (clients *webViewClients) expire(token string, force bool) {
	clients.mu.Lock()
	client := clients.active[token]
	if client == nil {
		clients.mu.Unlock()
		return
	}
	if remaining := time.Until(client.expires); !force && remaining > 0 {
		client.timer.Reset(remaining)
		clients.mu.Unlock()
		return
	}
	delete(clients.active, token)
	client.timer.Stop()
	clients.mu.Unlock()
	clients.release(client.id)
}

func (clients *webViewClients) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	if browserFrontend(r) != "browser-mobile" || r.URL.RawQuery != "" || r.ContentLength != 0 {
		http.Error(w, "forbidden", http.StatusForbidden)
		return
	}
	switch r.Method {
	case http.MethodPost:
		clients.mu.Lock()
		defer clients.mu.Unlock()
		if clients.active == nil || len(clients.active) >= 128 {
			http.Error(w, "busy", http.StatusTooManyRequests)
			return
		}
		id, err := contract.NewID()
		if err != nil {
			http.Error(w, "unavailable", http.StatusServiceUnavailable)
			return
		}
		token := rand.Text()
		client := &webViewClient{id: id, expires: time.Now().Add(viewClientLifetime)}
		clients.active[token] = client
		client.timer = time.AfterFunc(viewClientLifetime, func() { clients.expire(token, false) })
		w.Header().Set(viewClientHeader, token)
		w.WriteHeader(http.StatusNoContent)
	case http.MethodDelete:
		clients.expire(r.Header.Get(viewClientHeader), true)
		w.WriteHeader(http.StatusNoContent)
	default:
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
	}
}

func (clients *webViewClients) bind(ctx context.Context, r *http.Request) (context.Context, func(), bool) {
	token := r.Header.Get(viewClientHeader)
	if token == "" {
		return ctx, nil, true
	}
	clients.mu.Lock()
	client := clients.active[token]
	if client == nil || time.Now().After(client.expires) || browserFrontend(r) != "browser-mobile" {
		clients.mu.Unlock()
		return ctx, nil, false
	}
	client.expires = time.Now().Add(viewClientLifetime)
	clients.mu.Unlock()
	finish := func() {
		clients.mu.Lock()
		closed := clients.active[token] != client
		clients.mu.Unlock()
		if closed {
			clients.release(client.id)
		}
	}
	return catalog.WithViewClient(ctx, client.id), finish, true
}

func (clients *webViewClients) close() {
	clients.mu.Lock()
	active := clients.active
	clients.active = nil
	clients.mu.Unlock()
	for _, client := range active {
		client.timer.Stop()
		clients.release(client.id)
	}
}
