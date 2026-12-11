package broker

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"time"
)

// ServeEventStream adapts the registered projection operations to authenticated SSE.
func ServeEventStream(w http.ResponseWriter, r *http.Request, call func(context.Context, string, any) Response) {
	if r.Method != "POST" {
		w.WriteHeader(http.StatusMethodNotAllowed)
		return
	}
	if r.Header.Get("Last-Event-ID") != "" {
		http.Error(w, "resubscribe_required", http.StatusConflict)
		return
	}
	body, err := io.ReadAll(io.LimitReader(r.Body, 16385))
	if err != nil || len(body) > 16384 {
		http.Error(w, "invalid_argument", http.StatusBadRequest)
		return
	}
	var input map[string]json.RawMessage
	if json.Unmarshal(body, &input) != nil || len(input) != 2 || input["operationId"] == nil || input["input"] == nil {
		http.Error(w, "invalid_argument", http.StatusBadRequest)
		return
	}
	reply := call(r.Context(), "platform.events.subscribe", json.RawMessage(body))
	if !reply.OK {
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(http.StatusForbidden)
		_ = json.NewEncoder(w).Encode(reply)
		return
	}
	raw, err := json.Marshal(reply.Result)
	if err != nil {
		http.Error(w, "unavailable", 503)
		return
	}
	var event struct {
		ID       string `json:"subscriptionId"`
		Sequence int64  `json:"sequence"`
	}
	if json.Unmarshal(raw, &event) != nil || event.ID == "" {
		http.Error(w, "unavailable", 503)
		return
	}
	defer func() {
		ctx, stop := context.WithTimeout(context.WithoutCancel(r.Context()), 2*time.Second)
		defer stop()
		call(ctx, "platform.events.close", map[string]any{"subscriptionId": event.ID})
	}()
	w.Header().Set("Content-Type", "text/event-stream")
	w.Header().Set("Cache-Control", "no-store")
	w.Header().Set("X-Accel-Buffering", "no")
	controller := http.NewResponseController(w)
	send := func(kind string, raw []byte) bool {
		_ = controller.SetWriteDeadline(time.Now().Add(5 * time.Second))
		if _, err := fmt.Fprintf(w, "event: %s\ndata: %s\n\n", kind, raw); err != nil {
			return false
		}
		return controller.Flush() == nil
	}
	if !send("snapshot", raw) {
		return
	}
	for {
		reply = call(r.Context(), "platform.events.next", map[string]any{"subscriptionId": event.ID, "afterSequence": event.Sequence, "waitMs": 10000})
		if r.Context().Err() != nil {
			return
		}
		if !reply.OK {
			raw, _ := json.Marshal(map[string]any{"kind": "closed", "code": reply.Code})
			send("closed", raw)
			return
		}
		raw, err = json.Marshal(reply.Result)
		if err != nil {
			return
		}
		var next struct {
			Sequence int64  `json:"sequence"`
			Kind     string `json:"kind"`
		}
		if json.Unmarshal(raw, &next) != nil {
			return
		}
		if next.Kind == "idle" {
			if !send("heartbeat", raw) {
				return
			}
			continue
		}
		if !send("changed", raw) {
			return
		}
		event.Sequence = next.Sequence
	}
}
