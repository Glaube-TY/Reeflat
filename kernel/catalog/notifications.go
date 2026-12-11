package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type projectedNotification struct {
	key, sourceKey string
	item           contract.NotificationPlanItem
}
type notificationProjection struct {
	installation, provider string
	items                  []projectedNotification
	generation             uint64
	current                func(context.Context) error
}

// notificationPlans stages a complete validated projection; it does not submit or persist a receipt.
func (h *Host) notificationPlans(parent context.Context, provider string) (notificationProjection, error) {
	ctx, cancel := context.WithTimeout(withSourceChecks(parent), 5*time.Second)
	defer cancel()
	if !contract.PluginKey(provider) {
		return notificationProjection{}, errors.New("invalid_argument")
	}
	h.mu.Lock()
	b := h.bindings[provider]
	h.mu.Unlock()
	if b == nil || len(b.declaration.NotificationSources) == 0 {
		return notificationProjection{}, storage.ErrForbidden
	}
	generation := h.root.StateGeneration()
	signal, stop, err := h.root.ObserveState()
	if err != nil {
		return notificationProjection{}, err
	}
	defer stop()
	check := func() error {
		if err := b.current(ctx); err != nil {
			return err
		}
		select {
		case <-signal:
			return storage.ErrConflict
		default:
			return nil
		}
	}
	result := notificationProjection{installation: b.record.ID(), provider: provider, items: []projectedNotification{}, generation: generation}
	seen := map[[2]string]bool{}
	for _, source := range b.declaration.NotificationSources {
		cursor := ""
		first := true
		cursors := map[string]bool{}
		for page := 0; page < 256; page++ {
			if err := check(); err != nil {
				return notificationProjection{}, err
			}
			input := map[string]any{}
			if !first {
				input["cursor"] = cursor
			}
			encoded, err := contract.MarshalJSON(input)
			if err != nil {
				return notificationProjection{}, err
			}
			value, err := b.invoke(contract.WithReadOnly(ctx), source.Operation, encoded)
			if err != nil {
				return notificationProjection{}, err
			}
			output, err := contract.MarshalJSON(value)
			if err != nil {
				return notificationProjection{}, err
			}
			projection, err := contract.DecodeNotificationPlan(output)
			if err != nil {
				return notificationProjection{}, err
			}
			if err := check(); err != nil {
				return notificationProjection{}, err
			}
			for _, item := range projection.Items {
				logical := [2]string{item.ID, item.OccurrenceKey}
				fire, err := contract.ParseUTCTime(item.FireAt)
				if err != nil {
					return notificationProjection{}, err
				}
				key, err := contract.NotificationKey(result.installation, provider, item.ID, item.OccurrenceKey, fire.UnixMilli())
				if err != nil {
					return notificationProjection{}, err
				}
				if item.Target != nil {
					if _, found := b.declaration.EntitySource(item.Target.SourceKey); !found {
						return notificationProjection{}, storage.ErrForbidden
					}
				}
				if seen[logical] {
					return notificationProjection{}, errors.New("invalid_argument")
				}
				seen[logical] = true
				result.items = append(result.items, projectedNotification{key, source.Key, item})
				if len(result.items) > 2048 {
					return notificationProjection{}, storage.ErrBodyTooLarge
				}
			}
			if projection.NextCursor == nil {
				break
			}
			cursor = *projection.NextCursor
			if cursors[cursor] || page == 255 {
				return notificationProjection{}, errors.New("invalid_argument")
			}
			cursors[cursor] = true
			first = false
		}
	}
	if err := check(); err != nil {
		return notificationProjection{}, err
	}
	if h.root.StateGeneration() != generation {
		return notificationProjection{}, storage.ErrConflict
	}
	receipt := sourceChecksReceipt(ctx)
	result.current = func(ctx context.Context) error { return errors.Join(b.current(ctx), receipt(ctx)) }
	return result, nil
}
func (h *Host) notificationDefinitions() []broker.Definition {
	return []broker.Definition{{Descriptor: broker.Descriptor{OperationID: "notifications.conflicts", DomainOperationKey: "read"}, Call: h.notificationConflicts}, {Descriptor: broker.Descriptor{OperationID: "notifications.status", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
		caller, err := h.sourceBinding(ctx)
		if err != nil {
			return nil, err
		}
		if string(input) != "null" {
			return nil, errors.New("invalid_argument")
		}
		status, err := caller.session.NotificationStatus(ctx, h.NotificationPolicy(), true)
		if err == nil {
			status["supported"] = true
			_, native := h.system.(platform.NotificationSender)
			status["nativeSupported"] = native
		}
		return broker.CallEffect{Value: status, Current: caller.current}, err
	}}}
}
