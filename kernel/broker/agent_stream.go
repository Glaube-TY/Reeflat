package broker

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"time"
)

func ServeAgentStream(w http.ResponseWriter, r *http.Request, call func(context.Context, string, any) Response) {
	body, err := io.ReadAll(io.LimitReader(r.Body, 16385))
	if err != nil || len(body) > 16384 {
		http.Error(w, "invalid_argument", http.StatusBadRequest)
		return
	}
	var input struct {
		RunID    string `json:"runId"`
		AfterSeq *int64 `json:"afterSeq"`
	}
	decoder := json.NewDecoder(bytes.NewReader(body))
	decoder.DisallowUnknownFields()
	if !json.Valid(body) || decoder.Decode(&input) != nil || input.RunID == "" || input.AfterSeq == nil {
		http.Error(w, "invalid_argument", http.StatusBadRequest)
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), 3*time.Minute)
	defer cancel()
	controller := http.NewResponseController(w)
	sequence := *input.AfterSeq
	writeFrame := func(kind string, source []byte) bool {
		_ = controller.SetWriteDeadline(time.Now().Add(5 * time.Second))
		_, err := fmt.Fprintf(w, "event: %s\ndata: %s\n\n", kind, source)
		return err == nil && controller.Flush() == nil
	}
	ticker := time.NewTicker(240 * time.Millisecond)
	defer ticker.Stop()
	initial := true
	for {
		reply := call(ctx, "platform.agent.run.events", map[string]any{"runId": input.RunID, "afterSeq": sequence})
		if ctx.Err() != nil {
			return
		}
		if !reply.OK {
			if initial {
				w.Header().Set("Content-Type", "application/json")
				w.WriteHeader(http.StatusForbidden)
				_ = json.NewEncoder(w).Encode(reply)
			} else {
				writeFrame("closed", []byte("{\"state\":\"unavailable\"}"))
			}
			return
		}
		raw, err := json.Marshal(reply.Result)
		var frame struct {
			Snapshot struct {
				Sequence int64  `json:"sequence"`
				State    string `json:"state"`
			} `json:"snapshot"`
		}
		if err != nil || json.Unmarshal(raw, &frame) != nil || frame.Snapshot.State == "" {
			return
		}
		if initial {
			w.Header().Set("Content-Type", "text/event-stream")
			w.Header().Set("Cache-Control", "no-store")
			w.Header().Set("X-Accel-Buffering", "no")
		}
		if initial || frame.Snapshot.Sequence > sequence || frame.Snapshot.State != "running" {
			if !writeFrame("run", raw) {
				return
			}
			sequence = frame.Snapshot.Sequence
		}
		if frame.Snapshot.State != "running" {
			return
		}
		initial = false
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
		}
	}
}
