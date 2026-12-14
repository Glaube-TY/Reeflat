package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type httpAdmission struct {
	normal, waiting, envelopes chan struct{}
	events, agents, polls      chan struct{}
	render, cleanup            chan struct{}
}

func newHTTPAdmission() *httpAdmission {
	return &httpAdmission{
		normal: make(chan struct{}, 8), waiting: make(chan struct{}, 16), envelopes: make(chan struct{}, 16),
		events: make(chan struct{}, 8), agents: make(chan struct{}, 8), polls: make(chan struct{}, 8),
		render: make(chan struct{}, 4), cleanup: make(chan struct{}, 4),
	}
}

func httpBusy(w http.ResponseWriter) {
	w.Header().Set("Retry-After", "1")
	http.Error(w, "busy", http.StatusTooManyRequests)
}

func (a *httpAdmission) acquire(w http.ResponseWriter, r *http.Request, pool chan struct{}) bool {
	if r.Context().Err() != nil {
		return false
	}
	select {
	case pool <- struct{}{}:
		return true
	default:
	}
	if pool == a.normal {
		select {
		case a.waiting <- struct{}{}:
			defer func() { <-a.waiting }()
			select {
			case pool <- struct{}{}:
				return true
			case <-r.Context().Done():
				return false
			case <-time.After(1500 * time.Millisecond):
			}
		default:
		}
	}
	httpBusy(w)
	return false
}

func (a *httpAdmission) pool(w http.ResponseWriter, r *http.Request) chan struct{} {
	switch r.URL.Path {
	case "/api/events":
		return a.events
	case "/api/agent/events":
		return a.agents
	case "/api/views/render":
		return a.render
	case "/api/views/client":
		if r.Method == http.MethodDelete {
			return a.cleanup
		}
	case "/api/broker":
		const limit = 4096
		if r.Method != http.MethodPost || r.ContentLength > limit {
			return a.normal
		}
		if !a.acquire(w, r, a.envelopes) {
			return nil
		}
		defer func() { <-a.envelopes }()
		body, err := readHTTPBody(w, io.LimitReader(r.Body, limit+1))
		if err != nil {
			http.Error(w, "bad request", http.StatusBadRequest)
			return nil
		}
		if len(body) > limit {
			r.Body = io.NopCloser(io.MultiReader(bytes.NewReader(body), r.Body))
			return a.normal
		}
		r.Body = io.NopCloser(bytes.NewReader(body))
		var request broker.Request
		if contract.Decode(body, &request) == nil {
			switch request.OperationID {
			case "platform.events.close", "platform.views.close":
				return a.cleanup
			case "platform.events.next":
				return a.polls
			}
		}
	}
	return a.normal
}

func readHTTPBody(w http.ResponseWriter, body io.Reader) ([]byte, error) {
	controller := http.NewResponseController(w)
	if err := controller.SetReadDeadline(time.Now().Add(10 * time.Second)); err != nil && !errors.Is(err, http.ErrNotSupported) {
		return nil, err
	}
	defer controller.SetReadDeadline(time.Time{})
	return io.ReadAll(body)
}

func readRenderForm(w http.ResponseWriter, r *http.Request) bool {
	controller := http.NewResponseController(w)
	_ = controller.SetReadDeadline(time.Now().Add(30 * time.Second))
	defer controller.SetReadDeadline(time.Time{})
	r.Body = http.MaxBytesReader(w, r.Body, 32*1024*1024)
	if r.Method != http.MethodPost || r.URL.RawQuery != "" || r.ParseForm() != nil || len(r.PostForm) != 2 || len(r.PostForm["accessToken"]) != 1 || len(r.PostForm["document"]) != 1 {
		http.Error(w, "invalid_argument", http.StatusBadRequest)
		return false
	}
	return true
}

func sendHTTPJSON(w http.ResponseWriter, r *http.Request, value any) {
	body, err := json.Marshal(value)
	if err != nil {
		http.Error(w, "unavailable", http.StatusServiceUnavailable)
		return
	}
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	if syncv1.WriteStreamFrame(r.Context(), w, append(body, '\n'), 10*time.Second) != nil && r.Context().Err() == nil {
		panic(http.ErrAbortHandler)
	}
}
