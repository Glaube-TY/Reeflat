package account

import (
	"context"
	"net/http"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type HubDevice struct {
	LoginDevice
	Location      *contract.HubLocation `json:"location"`
	RemoteAddress string                `json:"remoteAddress,omitempty"`
}

func (c *Client) HubDevices(ctx context.Context, session *Session) ([]HubDevice, error) {
	if session == nil {
		return nil, ErrAuthentication
	}
	if !c.HasInstallation() {
		return nil, ErrUnavailable
	}
	source, err := c.send(ctx, http.MethodGet, "/api/hub/devices?serverKey=1&routes=1", session.access, nil)
	if err != nil {
		return nil, err
	}
	var response struct {
		Devices []HubDevice `json:"devices"`
	}
	if exactObject(source, []string{"devices"}, &response) != nil || response.Devices == nil || len(response.Devices) > 50 {
		return nil, ErrProtocol
	}
	seen := make(map[string]bool, len(response.Devices))
	for _, device := range response.Devices {
		if !validInstallationID(device.ID) || seen[device.ID] || !validInstallationName(device.DisplayName) ||
			!installationPlatformPattern.MatchString(device.Platform) || device.Location != nil &&
			device.Location.ValidateAdvertisement() != nil || device.RemoteAddress != "" && (device.Location == nil || !contract.ValidServiceOrigin(device.RemoteAddress)) {
			return nil, ErrProtocol
		}
		if _, err := parseAccountTime(device.LastSeenAt); err != nil {
			return nil, ErrProtocol
		}
		seen[device.ID] = true
	}
	return response.Devices, nil
}

func (c *Client) PublishHubPresence(ctx context.Context, session *Session, location contract.HubLocation, remoteAddress string) error {
	if session == nil {
		return ErrAuthentication
	}
	if !c.HasInstallation() || location.ValidateAdvertisement() != nil || remoteAddress != "" && !contract.ValidServiceOrigin(remoteAddress) {
		return ErrProtocol
	}
	path := "/api/hub/presence"
	if location.ServerKey != "" {
		path += "?serverKey=1"
	}
	body := map[string]string{"address": location.Address, "identity": location.Identity}
	if location.ServerKey != "" {
		body["serverKey"] = location.ServerKey
	}
	if remoteAddress != "" && remoteAddress != strings.TrimSuffix(location.Address, "/") {
		if location.ServerKey != "" {
			path += "&routes=1"
		} else {
			path += "?routes=1"
		}
		body["remoteAddress"] = remoteAddress
	}
	source, err := c.send(ctx, http.MethodPost, path, session.access, body)
	if err != nil {
		return err
	}
	var response struct {
		Published bool `json:"published"`
	}
	if exactObject(source, []string{"published"}, &response) != nil || !response.Published {
		return responseFailure(http.MethodPost, ErrProtocol)
	}
	return nil
}
