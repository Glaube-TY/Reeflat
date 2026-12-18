package account

import (
	"context"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"net/http"
	"regexp"
	"slices"
	"strings"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
)

const DeviceLimitReached = "device_limit_reached"
const DeviceReplacementExpired = "device_replacement_expired"

var replacementTicketPattern = regexp.MustCompile(`^[A-Za-z0-9._-]+$`)
var installationPlatformPattern = regexp.MustCompile(`^[a-z0-9-]{1,30}$`)

type Installation struct {
	directory   string
	protector   platform.SecretProtector
	Key         string `json:"key"`
	DisplayName string `json:"displayName"`
	Platform    string `json:"platform"`
}

func (Installation) String() string   { return "AccountInstallation(<redacted>)" }
func (Installation) GoString() string { return "AccountInstallation(<redacted>)" }

func (c *Client) SetInstallation(installation Installation) error {
	if !c.reeflat || !validInstallationID(installation.Key) || !validInstallationName(installation.DisplayName) || !installationPlatformPattern.MatchString(installation.Platform) {
		return ErrProtocol
	}
	source, err := json.Marshal(installation)
	if err != nil {
		return ErrProtocol
	}
	header := base64.RawURLEncoding.EncodeToString(source)
	if c.installation.CompareAndSwap(nil, &header) || *c.installation.Load() == header {
		if installation.directory != "" {
			c.workspaceDirectory.CompareAndSwap(nil, &installation.directory)
			if installation.protector != nil {
				c.keyDisk.CompareAndSwap(nil, newEntitlementCacheFile(installation.directory, c.Origin(), installation.Key, installation.protector))
			}
		}
		return nil
	}
	return ErrConflict
}

func (c *Client) HasInstallation() bool { return c.installation.Load() != nil }

func (c *Client) InstallationID() string {
	header := c.installation.Load()
	if header == nil {
		return ""
	}
	encoded, err := base64.RawURLEncoding.Strict().DecodeString(*header)
	defer clear(encoded)
	var installation Installation
	if err != nil || contract.Decode(encoded, &installation) != nil {
		return ""
	}
	key, err := base64.RawURLEncoding.Strict().DecodeString(installation.Key)
	defer clear(key)
	if err != nil || len(key) != 32 {
		return ""
	}
	digest := sha256.Sum256(key)
	return base64.RawURLEncoding.EncodeToString(digest[:])
}

type LoginDevice struct {
	ID          string `json:"id"`
	DisplayName string `json:"displayName"`
	Platform    string `json:"platform"`
	LastSeenAt  string `json:"lastSeenAt"`
}

type DeviceLimitStatus struct {
	Limit           int           `json:"limit"`
	Devices         []LoginDevice `json:"devices"`
	PendingDeviceID string        `json:"pendingDeviceId,omitempty"`
}

type DeviceLimitError struct {
	ticket string
	status DeviceLimitStatus
}

func (*DeviceLimitError) Error() string    { return DeviceLimitReached }
func (*DeviceLimitError) GoString() string { return DeviceLimitReached }

func (failure *DeviceLimitError) Status() DeviceLimitStatus {
	status := failure.status
	status.Devices = slices.Clone(status.Devices)
	return status
}

func (failure *DeviceLimitError) HasDevice(deviceID string) bool {
	return slices.ContainsFunc(failure.status.Devices, func(device LoginDevice) bool { return device.ID == deviceID })
}

func validInstallationName(name string) bool {
	return utf8.ValidString(name) && strings.TrimSpace(name) != "" && utf8.RuneCountInString(name) <= 128 &&
		!strings.ContainsFunc(name, func(character rune) bool { return character < 32 || character == 127 })
}

func validInstallationID(key string) bool {
	if len(key) != 43 {
		return false
	}
	decoded, err := base64.RawURLEncoding.Strict().DecodeString(key)
	return err == nil && len(decoded) == 32
}

func decodeDeviceLimit(source []byte) (*DeviceLimitError, error) {
	var wire struct {
		Error  string `json:"error"`
		Ticket string `json:"ticket"`
		DeviceLimitStatus
	}
	if exactObject(source, []string{"error", "ticket", "limit", "devices"}, &wire) != nil {
		return nil, nil
	}
	if wire.Error != DeviceLimitReached || len(wire.Ticket) > 7044 || !replacementTicketPattern.MatchString(wire.Ticket) || wire.Limit < 1 || wire.Limit > 50 || len(wire.Devices) < wire.Limit || len(wire.Devices) > 50 || wire.PendingDeviceID != "" {
		return nil, ErrProtocol
	}
	seen := make(map[string]bool, len(wire.Devices))
	for _, device := range wire.Devices {
		if !validInstallationID(device.ID) || seen[device.ID] || !validInstallationName(device.DisplayName) || !installationPlatformPattern.MatchString(device.Platform) {
			return nil, ErrProtocol
		}
		if _, err := parseAccountTime(device.LastSeenAt); err != nil {
			return nil, ErrProtocol
		}
		seen[device.ID] = true
	}
	return &DeviceLimitError{ticket: wire.Ticket, status: wire.DeviceLimitStatus}, nil
}

func (c *Client) ClaimLogin(ctx context.Context, session *Session) (bool, error) {
	if session == nil {
		return false, ErrAuthentication
	}
	if !c.HasInstallation() {
		return false, nil
	}
	source, err := c.send(ctx, http.MethodPost, "/api/login/claim", session.access, struct{}{})
	if err != nil {
		var failure *APIError
		if errors.As(err, &failure) && (failure.Status == http.StatusNotFound || failure.Status == http.StatusMethodNotAllowed) {
			return false, nil
		}
		return false, err
	}
	var result struct {
		Claimed bool `json:"claimed"`
	}
	if exactObject(source, []string{"claimed"}, &result) != nil || !result.Claimed {
		return false, responseFailure(http.MethodPost, ErrProtocol)
	}
	return true, nil
}

func (c *Client) ReplaceLogin(ctx context.Context, challenge *DeviceLimitError, deviceID, requestID string) (*Session, error) {
	if !c.HasInstallation() || challenge == nil || !challenge.HasDevice(deviceID) || !contract.IsID(requestID) {
		return nil, ErrProtocol
	}
	source, err := c.send(ctx, http.MethodPost, "/api/login/replace", "", map[string]string{
		"ticket": challenge.ticket, "deviceId": deviceID, "requestId": requestID,
	})
	if err != nil {
		return nil, err
	}
	session, err := DecodeSession(source)
	if err != nil {
		return nil, responseFailure(http.MethodPost, err)
	}
	return session, nil
}
