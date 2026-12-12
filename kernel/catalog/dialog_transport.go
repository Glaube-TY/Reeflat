package catalog

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type dialogTransportRequest struct {
	SurfaceID    string  `json:"surfaceId"`
	RequestID    string  `json:"requestId"`
	Revision     int64   `json:"revision,omitempty"`
	Part         string  `json:"part,omitempty"`
	Offset       int     `json:"offset,omitempty"`
	Start        int     `json:"start,omitempty"`
	End          int     `json:"end,omitempty"`
	InsertBase64 *string `json:"insertBase64,omitempty"`
	TitleBase64  *string `json:"titleBase64,omitempty"`
	ValuesBase64 *string `json:"valuesBase64,omitempty"`
	Confirmed    *bool   `json:"confirmed,omitempty"`
}

func dialogBytes(value *string) (json.RawMessage, error) {
	if value == nil || len(*value) > 90000 {
		return nil, errors.New("invalid_argument")
	}
	raw, err := base64.StdEncoding.Strict().DecodeString(*value)
	if err != nil || len(raw) > 65536 || !json.Valid(raw) {
		return nil, errors.New("invalid_argument")
	}
	return raw, nil
}
func (h *Host) dialogTransportDefinitions() []broker.Definition {
	definitions := []broker.Definition{}
	for _, action := range []string{"read", "edit", "submit", "ack"} {
		effect := "read"
		if action == "edit" || action == "submit" {
			effect = "write"
		}
		definitions = append(definitions, broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.dialogs." + action, DomainOperationKey: effect}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			return h.dialogTransport(ctx, action, input)
		}})
	}
	return definitions
}
func (h *Host) dialogTransport(ctx context.Context, action string, input json.RawMessage) (value any, err error) {
	var request dialogTransportRequest
	var fields map[string]json.RawMessage
	allowed := map[string][]string{"read": {"revision", "part", "offset"}, "edit": {"revision", "start", "end", "insertBase64", "titleBase64", "valuesBase64"}, "submit": {"revision", "confirmed"}, "ack": {}}
	if len(input) > 190000 || contract.Decode(input, &request) != nil || contract.Decode(input, &fields) != nil || !contract.IsID(request.RequestID) {
		return nil, errors.New("invalid_argument")
	}
	for key := range fields {
		if key != "surfaceId" && key != "requestId" && !slices.Contains(allowed[action], key) {
			return nil, errors.New("invalid_argument")
		}
	}
	lease, err := h.clientView(ctx, request.SurfaceID)
	if err != nil {
		return nil, err
	}
	surface := lease.surface
	if err := surface.current(ctx); err != nil {
		return nil, err
	}
	defer func() {
		value = broker.CallEffect{Value: value, MayWrite: action == "edit" || action == "submit", Current: surface.current}
	}()
	surface.mu.Lock()
	var content *DialogContent
	for _, candidate := range surface.presented {
		if candidate.id == request.RequestID {
			content = candidate
			break
		}
	}
	surface.mu.Unlock()
	if content == nil {
		return nil, storage.ErrForbidden
	}
	if action == "submit" {
		if request.Confirmed == nil || request.Revision <= 0 {
			return nil, errors.New("invalid_argument")
		}
		return nil, content.submit(ctx, *request.Confirmed, request.Revision)
	}
	content.mu.Lock()
	defer content.mu.Unlock()
	if action == "ack" {
		if content.result == nil {
			return nil, storage.ErrConflict
		}
		surface.mu.Lock()
		surface.presented = slices.DeleteFunc(surface.presented, func(candidate *DialogContent) bool { return candidate == content })
		surface.mu.Unlock()
		return nil, nil
	}
	if action == "read" && request.Part == "" && content.result != nil {
		return map[string]any{"requestId": content.id, "completed": true, "code": content.result.Code}, nil
	}
	if action == "read" && request.Part == "" && content.queued {
		prompt, err := content.prompt.Bytes()
		if err != nil {
			return nil, err
		}
		// The original row may already be released before delivery publishes its result.
		return map[string]any{"requestId": content.id, "revision": 0, "phase": "submitting", "prompt": json.RawMessage(prompt), "readOnly": true, "textBytes": 0, "valuesBytes": 0, "completed": false}, nil
	}
	if content.result != nil || content.cancelled {
		return nil, storage.ErrConflict
	}
	snapshot, err := content.retention.Snapshot(ctx)
	if err != nil {
		return nil, err
	}
	text := snapshot.Text
	if content.prompt.Kind == "markdown" {
		text = content.retention.Preview()
	}
	if action == "read" {
		if request.Part == "" {
			return map[string]any{"requestId": content.id, "revision": snapshot.Revision, "phase": snapshot.Phase, "prompt": snapshot.Prompt, "readOnly": snapshot.ReadOnly, "textBytes": len(text), "valuesBytes": len(snapshot.Values), "completed": false}, nil
		}
		if request.Revision != snapshot.Revision {
			return nil, storage.ErrConflict
		}
		body := text
		if request.Part == "values" {
			body = snapshot.Values
		} else if request.Part != "text" {
			return nil, errors.New("invalid_argument")
		}
		if request.Offset < 0 || request.Offset > len(body) {
			return nil, errors.New("invalid_argument")
		}
		end := min(request.Offset+49152, len(body))
		return map[string]any{"offset": request.Offset, "totalBytes": len(body), "contentBase64": base64.StdEncoding.EncodeToString(body[request.Offset:end])}, nil
	}
	if action != "edit" || content.queued || snapshot.ReadOnly || contract.IsReadOnly(ctx) {
		return nil, storage.ErrForbidden
	}
	if request.Revision <= 0 || request.Revision != snapshot.Revision {
		return nil, storage.ErrConflict
	}
	if request.ValuesBase64 != nil {
		if request.InsertBase64 != nil || request.TitleBase64 != nil || request.Start != 0 || request.End != 0 || content.prompt.Kind != "form" {
			return nil, errors.New("invalid_argument")
		}
		values, err := dialogBytes(request.ValuesBase64)
		if err != nil {
			return nil, err
		}
		err = content.retention.SaveValues(ctx, values)
		if err != nil {
			return nil, err
		}
	} else {
		if content.prompt.Kind != "editor" {
			return nil, errors.New("invalid_argument")
		}
		encoded, err := dialogBytes(request.InsertBase64)
		if err != nil {
			return nil, err
		}
		insert, err := contract.DecodeProtectedText(encoded, 8192)
		if err != nil {
			return nil, err
		}
		before, err := contract.DecodeProtectedText(snapshot.Text, 1024*1024)
		if err != nil {
			return nil, err
		}
		after, err := before.Splice(request.Start, request.End, insert, 1024*1024)
		if err != nil {
			return nil, err
		}
		var title *json.RawMessage
		if request.TitleBase64 != nil {
			raw, err := dialogBytes(request.TitleBase64)
			if err != nil {
				return nil, err
			}
			title = &raw
		}
		if err := content.retention.SaveText(ctx, after.JSON(), title); err != nil {
			return nil, err
		}
	}
	next, err := content.retention.Snapshot(ctx)
	if err != nil {
		return nil, err
	}
	return map[string]any{"revision": next.Revision}, nil
}
