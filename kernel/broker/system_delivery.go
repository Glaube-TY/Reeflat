package broker

import (
	"context"
	"sync"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type SystemReceipt struct {
	InstallationID string `json:"installationId"`
	RequestID      string `json:"requestId"`
}
type requestFrameKey struct{}

// RequestFrameID correlates private native waits to the original transport call; it grants no authority.
func RequestFrameID(ctx context.Context) string {
	id, _ := ctx.Value(requestFrameKey{}).(string)
	return id
}

type systemDeliveryKey struct{}
type systemDelivery struct {
	mu         sync.Mutex
	invocation string
	receipts   []SystemReceipt
}

func systemDeliveryContext(ctx context.Context) context.Context {
	if _, ok := ctx.Value(systemDeliveryKey{}).(*systemDelivery); ok {
		return ctx
	}
	return context.WithValue(ctx, systemDeliveryKey{}, &systemDelivery{})
}
func SystemInvocation(ctx context.Context) (string, error) {
	delivery, _ := ctx.Value(systemDeliveryKey{}).(*systemDelivery)
	if delivery == nil {
		return "", context.Canceled
	}
	delivery.mu.Lock()
	defer delivery.mu.Unlock()
	if delivery.invocation == "" {
		id, err := contract.NewID()
		if err != nil {
			return "", err
		}
		delivery.invocation = id
	}
	return delivery.invocation, nil
}
func AddSystemReceipt(ctx context.Context, receipt SystemReceipt) {
	delivery, _ := ctx.Value(systemDeliveryKey{}).(*systemDelivery)
	if delivery == nil {
		return
	}
	delivery.mu.Lock()
	defer delivery.mu.Unlock()
	delivery.receipts = append(delivery.receipts, receipt)
}
func systemReceipts(ctx context.Context) []SystemReceipt {
	delivery, _ := ctx.Value(systemDeliveryKey{}).(*systemDelivery)
	if delivery == nil {
		return nil
	}
	delivery.mu.Lock()
	defer delivery.mu.Unlock()
	return append([]SystemReceipt(nil), delivery.receipts...)
}

// CheckCurrent rechecks all captured caller scopes before a trusted native dispatch.
func CheckCurrent(ctx context.Context) error { return contextCurrent(ctx) }

type systemDispatchKey struct{}

// WithSystemDispatch rechecks native effect evidence when the trusted host claims dispatch.
func WithSystemDispatch(ctx context.Context, prepare func(context.Context) error) context.Context {
	return context.WithValue(ctx, systemDispatchKey{}, prepare)
}

func CheckSystemDispatch(ctx context.Context) error {
	if err := CheckCurrent(ctx); err != nil {
		return err
	}
	if prepare, ok := ctx.Value(systemDispatchKey{}).(func(context.Context) error); ok {
		return prepare(ctx)
	}
	return nil
}
