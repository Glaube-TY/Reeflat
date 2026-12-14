package broker

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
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
	sequence := *input.AfterSeq
	var lastWrite time.Time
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
				streamFailure(w, reply)
			} else {
				sendEvent(ctx, w, "closed", []byte("{\"state\":\"unavailable\"}"))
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
			if sendEvent(ctx, w, "run", raw) != nil {
				return
			}
			sequence = frame.Snapshot.Sequence
			lastWrite = time.Now()
		} else if frame.Snapshot.Sequence == sequence && time.Since(lastWrite) >= 10*time.Second {
			if syncv1.WriteStreamFrame(ctx, w, []byte(": heartbeat\n\n"), 5*time.Second) != nil {
				return
			}
			lastWrite = time.Now()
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
