package platform

import (
	"context"
	"errors"
	"net/url"
	"strings"
	"unicode/utf16"
	"unicode/utf8"
)

var ErrUnavailable = errors.New("capability_unavailable")
var ErrInvalid = errors.New("invalid_argument")
var ErrNotFound = errors.New("not_found")
var ErrUnknown = errors.New("plugin_outcome_unknown")
var ErrTooLarge = errors.New("body_too_large")

type Application struct {
	ApplicationKey string `json:"applicationKey"`
	DisplayName    string `json:"displayName"`
}

// System is supplied only by trusted application composition, never by a plugin.
type System interface {
	Applications(context.Context) ([]Application, error)
	ApplicationIcon(context.Context, string, int) ([]byte, error)
	OpenApplication(context.Context, string) error
	OpenLink(context.Context, string) error
}

type dispatchCheckKey struct{}

// WithDispatchCheck is supplied by the main-owned worker, never by plugin input.
func WithDispatchCheck(ctx context.Context, check func(context.Context) error) context.Context {
	previous, _ := ctx.Value(dispatchCheckKey{}).(func(context.Context) error)
	return context.WithValue(ctx, dispatchCheckKey{}, func(now context.Context) error {
		if check != nil {
			if err := check(now); err != nil {
				return err
			}
		}
		if previous != nil {
			return previous(now)
		}
		return nil
	})
}
func checkDispatch(ctx context.Context) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	if check, _ := ctx.Value(dispatchCheckKey{}).(func(context.Context) error); check != nil {
		return check(ctx)
	}
	return nil
}

func ValidSystemText(value string, maximum int) bool {
	return value != "" && utf8.ValidString(value) && len(utf16.Encode([]rune(value))) <= maximum && !strings.ContainsRune(value, 0)
}
func ValidLink(value string) bool {
	if !ValidSystemText(value, 2048) || strings.TrimSpace(value) != value || strings.IndexFunc(value, func(r rune) bool { return r <= 32 || r == 127 }) >= 0 {
		return false
	}
	uri, err := url.Parse(value)
	return err == nil && (strings.EqualFold(uri.Scheme, "http") || strings.EqualFold(uri.Scheme, "https")) && uri.Hostname() != "" && uri.User == nil && uri.Opaque == ""
}
