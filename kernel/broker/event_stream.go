package broker

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func streamFailure(w http.ResponseWriter, reply Response) {
	status := http.StatusServiceUnavailable
	switch reply.Code {
	case "unauthorized", "unauthenticated":
		status = http.StatusUnauthorized
	case "forbidden":
		status = http.StatusForbidden
	case "invalid_argument":
		status = http.StatusBadRequest
	case "body_too_large":
		status = http.StatusRequestEntityTooLarge
	case "busy", "plugin_busy", "limit_exceeded", "rate_limited":
		status = http.StatusTooManyRequests
		w.Header().Set("Retry-After", "2")
	}
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(reply)
}

func sendEvent(ctx context.Context, w http.ResponseWriter, kind string, payload []byte) error {
	return syncv1.WriteStreamFrame(ctx, w, fmt.Appendf(nil, "event: %s\ndata: %s\n\n", kind, payload), 5*time.Second)
}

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
		streamFailure(w, reply)
		return
	}
	var subscriptionID string
	if snapshot, ok := reply.Result.(map[string]any); ok {
		subscriptionID, _ = snapshot["subscriptionId"].(string)
	}
	defer func() {
		if subscriptionID == "" {
			return
		}
		ctx, stop := context.WithTimeout(context.WithoutCancel(r.Context()), 2*time.Second)
		defer stop()
		call(ctx, "platform.events.close", map[string]any{"subscriptionId": subscriptionID})
	}()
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
	subscriptionID = event.ID
	w.Header().Set("Content-Type", "text/event-stream")
	w.Header().Set("Cache-Control", "no-store")
	w.Header().Set("X-Accel-Buffering", "no")
	if sendEvent(r.Context(), w, "snapshot", raw) != nil {
		return
	}
	for {
		reply = call(r.Context(), "platform.events.next", map[string]any{"subscriptionId": event.ID, "afterSequence": event.Sequence, "waitMs": 10000})
		if r.Context().Err() != nil {
			return
		}
		if !reply.OK {
			raw, _ := json.Marshal(map[string]any{"kind": "closed", "code": reply.Code})
			sendEvent(r.Context(), w, "closed", raw)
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
			if sendEvent(r.Context(), w, "heartbeat", raw) != nil {
				return
			}
			continue
		}
		if sendEvent(r.Context(), w, "changed", raw) != nil {
			return
		}
		event.Sequence = next.Sequence
	}
}
