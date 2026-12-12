package catalog

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) syncConflictDefinitions() []broker.Definition {
	definitions := []broker.Definition{}
	selection := `"requestId":{"type":"string","format":"uuid"},"fileId":{"type":"string","format":"uuid"},"conflictFingerprint":{"type":"string","pattern":"^sha256:[a-f0-9]{64}$"},"transactionId":{"type":"string","format":"uuid"}`
	for _, operation := range []string{"list", "version", "resolve", "outcome"} {
		properties := `"context":{"type":"string","format":"uuid"},"surfaceId":{"type":"string","format":"uuid"}`
		required := `"context"`
		mode := "read"
		description := "List retained single-file sync conflicts and original versions without selecting a winner."
		output := `{"type":"object","properties":{"items":{"type":"array","items":{"type":"object"}},"unresolved":{"type":"integer"}},"required":["items","unresolved"],"additionalProperties":false}`
		if operation == "list" {
			properties += `,"target":{"type":"object","properties":{"fileId":{"type":"string","format":"uuid"},"path":{"type":"string","maxLength":512},"typeKey":{"type":"string","maxLength":126},"entityId":{"type":"string","format":"uuid"}},"additionalProperties":false}`
		}
		if operation == "version" {
			properties += `,"fingerprint":{"type":"string","pattern":"^sha256:[a-f0-9]{64}$"},"transactionId":{"type":"string","format":"uuid"},"offset":{"type":"integer","minimum":0,"default":0}`
			required += `,"fingerprint"`
			description = "Read a retained UTF-8 conflict version in bounded chunks; nextOffset continues the same original."
			output = `{"type":"object","properties":{"contentBase64":{"type":"string"},"fileId":{"type":"string","format":"uuid"},"offset":{"type":"integer"},"nextOffset":{"type":["integer","null"]},"size":{"type":"integer"}},"required":["contentBase64","fileId","offset","nextOffset","size"],"additionalProperties":false}`
		} else if operation == "resolve" || operation == "outcome" {
			properties += "," + selection
			required += `,"requestId","fileId","conflictFingerprint","transactionId"`
			description = "Check the original recovery request without resending or choosing another version."
			if operation == "resolve" {
				properties += `,"sourceBase64":{"type":"string","maxLength":5592408}`
				mode = "write"
				description = "Recover a single-file conflict by explicit original-version selection and exact conflict CAS. Retains every signed original; same request must keep identical parameters."
			}
			output = `{"type":"object","properties":{"status":{"type":"string","enum":["confirmed","unknown","rejected","not-found"]},"requestId":{"type":"string","format":"uuid"},"selection":{"type":["object","null"]},"published":{"type":"boolean"}},"required":["status","requestId","selection","published"],"additionalProperties":false}`
		}
		definitions = append(definitions, broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.sync.conflicts." + operation, DomainOperationKey: mode, Description: description, InputSchema: json.RawMessage(`{"type":"object","properties":{` + properties + `},"required":[` + required + `],"additionalProperties":false}`), OutputSchema: json.RawMessage(output)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				Context     string          `json:"context"`
				SurfaceID   string          `json:"surfaceId"`
				Target      json.RawMessage `json:"target"`
				Fingerprint string          `json:"fingerprint"`
				Offset      int64           `json:"offset"`
				storage.FileResolutionRequest
			}
			if contract.Decode(input, &request) != nil {
				return nil, errors.New("invalid_argument")
			}
			if err := h.current(ctx); err != nil {
				return nil, err
			}
			if request.Context != h.catalogContext {
				return nil, storage.ErrConflict
			}
			if request.Target != nil && (request.SurfaceID == "" || operation != "list") {
				return nil, errors.New("invalid_argument")
			}
			if request.SurfaceID != "" {
				lease, err := h.clientView(ctx, request.SurfaceID)
				if err != nil {
					return nil, err
				}
				ctx = lease.context(ctx)
				if err := lease.surface.current(ctx); err != nil {
					return nil, err
				}
				session := lease.surface.source.session
				effect := broker.CallEffect{Current: lease.surface.current}
				switch operation {
				case "list":
					target, err := storage.DecodeFileConflictTarget(request.Target)
					if err != nil {
						return nil, err
					}
					effect.Value, err = session.ReadSyncFileConflicts(ctx, target)
					return effect, err
				case "version":
					effect.Value, err = session.ReadSyncConflictVersion(ctx, request.Fingerprint, request.TransactionID, request.Offset)
				case "outcome":
					effect.Value, err = session.FileConflictOutcome(ctx, request.FileResolutionRequest)
				default:
					if err := h.write(ctx); err != nil {
						return nil, err
					}
					effect.Value, err = session.ResolveFileConflict(ctx, request.FileResolutionRequest)
					effect.MayWrite = true
				}
				return effect, err
			}
			switch operation {
			case "list":
				return h.root.ReadFileConflicts(ctx)
			case "version":
				return h.root.ReadConflictFileVersion(ctx, request.Fingerprint, request.TransactionID, request.Offset)
			case "outcome":
				return h.root.ReadFileResolution(ctx, request.FileResolutionRequest)
			default:
				if err := h.write(ctx); err != nil {
					return nil, err
				}
				return h.root.ResolveFileConflict(ctx, request.FileResolutionRequest)
			}
		}})
	}
	return definitions
}
