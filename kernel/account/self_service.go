package account

import (
	"context"
	"encoding/json"
	"net/http"
	"net/url"
	"regexp"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type Identity struct {
	IdentityID string  `json:"identityId"`
	Provider   string  `json:"provider"`
	Label      string  `json:"label"`
	Verified   bool    `json:"verified"`
	VerifiedAt *string `json:"verifiedAt"`
	CanUnbind  bool    `json:"canUnbind"`
}

type AccountDevice struct {
	InstallationID string `json:"installationId,omitempty"`
	DeviceID       string `json:"deviceId,omitempty"`
	Platform       string `json:"platform"`
	Label          string `json:"label"`
	LastActiveAt   string `json:"lastActiveAt"`
	Current        bool   `json:"current"`
}

type AccountDeviceSession struct {
	InstallationID *string `json:"installationId"`
	LastActiveAt   string  `json:"lastActiveAt"`
	Current        bool    `json:"current"`
}

type AccountDevices struct {
	Installations    []AccountDevice        `json:"installations"`
	Sessions         []AccountDeviceSession `json:"sessions"`
	WorkspaceDevices []AccountDevice        `json:"workspaceDevices"`
}

var accountPublicID = regexp.MustCompile(`^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$`)
var installationPublicID = regexp.MustCompile(`^[A-Za-z0-9_-]{43}$`)
var maskedPhoneLabel = regexp.MustCompile(`^•••[0-9]{2}$`)
var maskedDeviceLabel = regexp.MustCompile(`^•••[A-Za-z0-9_-]{4}$`)

func displayBool(value json.RawMessage) bool {
	return string(value) == "true" || string(value) == "false"
}

func readDisplayRows(source []byte, max int) ([]json.RawMessage, error) {
	var envelope struct {
		Rows []json.RawMessage `json:"rows"`
	}
	wrapped := append(append([]byte(`{"rows":`), source...), '}')
	if contract.Decode(wrapped, &envelope) != nil || envelope.Rows == nil || len(envelope.Rows) > max {
		return nil, ErrProtocol
	}
	return envelope.Rows, nil
}

func parseIdentities(source []byte, signedIn bool) ([]Identity, error) {
	rows, err := readDisplayRows(source, 32)
	if err != nil || !signedIn && len(rows) != 0 {
		return nil, ErrProtocol
	}
	out := make([]Identity, 0, len(rows))
	seen := map[string]bool{}
	keys := []string{"identityId", "provider", "label", "verified", "verifiedAt", "canUnbind"}
	for _, row := range rows {
		var identity Identity
		fields, err := projectDisplay(row, keys...)
		if err != nil || !displayBool(fields["canUnbind"]) || !displayBool(fields["verified"]) || displayObject(row, keys, &identity) != nil ||
			!accountPublicID.MatchString(identity.IdentityID) || seen[identity.IdentityID] {
			return nil, ErrProtocol
		}
		seen[identity.IdentityID] = true
		if identity.VerifiedAt != nil {
			if _, err := parseAccountTime(*identity.VerifiedAt); err != nil {
				return nil, ErrProtocol
			}
		}
		switch identity.Provider {
		case "email":
			if !validAccountText(identity.Label, 320) || !strings.HasPrefix(identity.Label, "•••@") {
				return nil, ErrProtocol
			}
		case "phone":
			if !maskedPhoneLabel.MatchString(identity.Label) {
				return nil, ErrProtocol
			}
		case "wechat":
			if identity.Label != "WeChat" {
				return nil, ErrProtocol
			}
		default:
			continue
		}
		out = append(out, identity)
	}
	return out, nil
}

func (c *Client) Devices(ctx context.Context, session *Session, dataSpaceID string) (AccountDevices, error) {
	if session == nil {
		return AccountDevices{}, ErrAuthentication
	}
	path := "/api/account/devices"
	if dataSpaceID != "" {
		if !accountPublicID.MatchString(dataSpaceID) {
			return AccountDevices{}, ErrProtocol
		}
		path += "?dataSpaceId=" + url.QueryEscape(dataSpaceID)
	}
	source, err := c.send(ctx, http.MethodGet, path, session.access, nil)
	if err != nil {
		return AccountDevices{}, err
	}
	return decodeAccountDevices(source)
}

func decodeAccountDevices(source []byte) (AccountDevices, error) {
	var out AccountDevices
	fields, err := projectDisplay(source, "installations", "sessions", "workspaceDevices")
	if err != nil {
		return out, err
	}
	for i, key := range []string{"installations", "sessions", "workspaceDevices"} {
		rows, err := readDisplayRows(fields[key], 100)
		if err != nil {
			return AccountDevices{}, ErrProtocol
		}
		if i == 1 {
			out.Sessions = make([]AccountDeviceSession, 0, len(rows))
		} else if i == 0 {
			out.Installations = make([]AccountDevice, 0, len(rows))
		} else {
			out.WorkspaceDevices = make([]AccountDevice, 0, len(rows))
		}
		for _, row := range rows {
			if i == 1 {
				var session AccountDeviceSession
				keys := []string{"installationId", "lastActiveAt", "current"}
				f, err := projectDisplay(row, keys...)
				if err != nil || !displayBool(f["current"]) || displayObject(row, keys, &session) != nil ||
					session.InstallationID != nil && !installationPublicID.MatchString(*session.InstallationID) {
					return AccountDevices{}, ErrProtocol
				}
				if _, err := parseAccountTime(session.LastActiveAt); err != nil {
					return AccountDevices{}, ErrProtocol
				}
				out.Sessions = append(out.Sessions, session)
				continue
			}
			var device AccountDevice
			id := "installationId"
			if i == 2 {
				id = "deviceId"
			}
			keys := []string{id, "platform", "label", "lastActiveAt", "current"}
			f, err := projectDisplay(row, keys...)
			if err != nil || !displayBool(f["current"]) || displayObject(row, keys, &device) != nil ||
				!maskedDeviceLabel.MatchString(device.Label) ||
				i == 0 && !installationPublicID.MatchString(device.InstallationID) ||
				i == 2 && !accountPublicID.MatchString(device.DeviceID) {
				return AccountDevices{}, ErrProtocol
			}
			if _, err := parseAccountTime(device.LastActiveAt); err != nil {
				return AccountDevices{}, ErrProtocol
			}
			switch device.Platform {
			case "windows", "macos", "linux", "android", "ios", "docker", "web":
			default:
				device.Platform = "other"
			}
			if i == 0 {
				out.Installations = append(out.Installations, device)
			} else {
				out.WorkspaceDevices = append(out.WorkspaceDevices, device)
			}
		}
	}
	return out, nil
}

func (c *Client) UnlinkIdentity(ctx context.Context, session *Session, identityID string) error {
	if !accountPublicID.MatchString(identityID) {
		return ErrProtocol
	}
	return c.accountMutation(ctx, session, "/api/account/identities/unlink", "unlinked", map[string]string{"identityId": identityID})
}

func (c *Client) ReleaseInstallation(ctx context.Context, session *Session, id string) error {
	if !installationPublicID.MatchString(id) {
		return ErrProtocol
	}
	return c.accountMutation(ctx, session, "/api/account/installations/release", "released", map[string]string{"installationId": id})
}

func (c *Client) RevokeWorkspaceDevice(ctx context.Context, session *Session, space, device string) error {
	if !accountPublicID.MatchString(space) || !accountPublicID.MatchString(device) {
		return ErrProtocol
	}
	return c.accountMutation(ctx, session, "/api/account/workspace-devices/revoke", "revoked", map[string]string{"dataSpaceId": space, "deviceId": device})
}

func (c *Client) accountMutation(ctx context.Context, session *Session, path, key string, request map[string]string) error {
	if session == nil {
		return ErrAuthentication
	}
	source, err := c.send(ctx, http.MethodPost, path, session.access, request)
	if err != nil {
		return err
	}
	var response map[string]bool
	if exactObject(source, []string{key}, &response) != nil || !response[key] {
		return responseFailure(http.MethodPost, ErrProtocol)
	}
	return nil
}
