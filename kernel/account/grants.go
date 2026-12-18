package account

import (
	"context"
	"encoding/json"
	"net/http"
	"slices"
)

type Coverage struct {
	State  string  `json:"state"`
	EndsAt *string `json:"endsAt"`
}

type GrantSummary struct {
	GrantID  string  `json:"grantId"`
	Key      string  `json:"entitlementKey"`
	Type     string  `json:"grantType"`
	StartsAt string  `json:"startsAt"`
	EndsAt   *string `json:"endsAt"`
	Status   string  `json:"status"`
	Source   string  `json:"sourceType"`
}

type RedemptionSummary struct {
	RedemptionID string `json:"redemptionId"`
	Key          string `json:"entitlementKey"`
	Type         string `json:"grantType"`
	RedeemedAt   string `json:"redeemedAt"`
	Status       string `json:"status"`
}

type GrantHistory struct {
	EffectiveAccess struct {
		SelfHostedSync   Coverage `json:"selfHostedSync"`
		OfficialCloudHub Coverage `json:"officialCloudHub"`
	} `json:"effectiveAccess"`
	Grants      []GrantSummary      `json:"grants"`
	Redemptions []RedemptionSummary `json:"redemptions"`
}

func (c *Client) GrantHistory(ctx context.Context, session *Session) (GrantHistory, error) {
	if session == nil {
		return GrantHistory{}, ErrAuthentication
	}
	if !c.reeflat {
		return GrantHistory{}, ErrProtocol
	}
	body, err := c.send(ctx, http.MethodGet, "/api/account/grants", session.access, nil)
	if err != nil {
		return GrantHistory{}, err
	}
	return decodeGrantHistory(body, session.AccountID())
}

func grantTerm(kind string, ends *string) bool {
	switch kind {
	case "permanent":
		return ends == nil
	case "term":
		if ends == nil {
			return false
		}
		_, err := parseAccountTime(*ends)
		return err == nil
	default:
		return false
	}
}

func grantCoverage(payload json.RawMessage, cloud bool, cover *Coverage) error {
	keys := []string{"state", "endsAt"}
	if cloud {
		keys = append(keys, "purchasable")
	}
	fields, err := projectDisplay(payload, keys...)
	if err != nil {
		return ErrProtocol
	}
	if cloud && string(fields["purchasable"]) != "false" {
		return ErrProtocol
	}
	if displayObject(payload, keys[:2], cover) != nil {
		return ErrProtocol
	}
	switch cover.State {
	case "none", "permanent":
		if cover.EndsAt == nil {
			return nil
		}
	case "term_active", "term_expired":
		if grantTerm("term", cover.EndsAt) {
			return nil
		}
	}
	return ErrProtocol
}

func decodeGrantHistory(body []byte, accountID string) (GrantHistory, error) {
	var out GrantHistory
	fields, err := projectDisplay(body, "accountId", "effectiveAccess", "grants", "redemptions")
	if err != nil {
		return out, ErrProtocol
	}
	var id string
	if json.Unmarshal(fields["accountId"], &id) != nil || id != accountID || !accountPublicID.MatchString(id) {
		return out, ErrProtocol
	}
	coverage, err := projectDisplay(fields["effectiveAccess"], "selfHostedSync", "officialCloudHub")
	if err != nil || grantCoverage(coverage["selfHostedSync"], false, &out.EffectiveAccess.SelfHostedSync) != nil ||
		grantCoverage(coverage["officialCloudHub"], true, &out.EffectiveAccess.OfficialCloudHub) != nil {
		return GrantHistory{}, ErrProtocol
	}
	grants, err := readDisplayRows(fields["grants"], 30)
	if err != nil {
		return GrantHistory{}, ErrProtocol
	}
	redemptions, err := readDisplayRows(fields["redemptions"], 30)
	if err != nil {
		return GrantHistory{}, ErrProtocol
	}
	out.Grants = make([]GrantSummary, 0, len(grants))
	out.Redemptions = make([]RedemptionSummary, 0, len(redemptions))
	visible := []string{"self_hosted_sync", "official_cloud_hub"}
	for _, row := range grants {
		var grant GrantSummary
		keys := []string{"grantId", "entitlementKey", "grantType", "startsAt", "endsAt", "status", "sourceType"}
		if displayObject(row, keys, &grant) != nil || !accountPublicID.MatchString(grant.GrantID) ||
			!grantTerm(grant.Type, grant.EndsAt) || !slices.Contains([]string{"active", "expired", "revoked"}, grant.Status) ||
			!slices.Contains([]string{"redemption", "admin_grant", "migration_backfill"}, grant.Source) {
			return GrantHistory{}, ErrProtocol
		}
		if _, err := parseAccountTime(grant.StartsAt); err != nil {
			return GrantHistory{}, ErrProtocol
		}
		if slices.Contains(visible, grant.Key) {
			out.Grants = append(out.Grants, grant)
		}
	}
	for _, row := range redemptions {
		var record RedemptionSummary
		keys := []string{"redemptionId", "entitlementKey", "grantType", "redeemedAt", "status"}
		if displayObject(row, keys, &record) != nil || !accountPublicID.MatchString(record.RedemptionID) ||
			!slices.Contains([]string{"term", "permanent"}, record.Type) || record.Status != "redeemed" {
			return GrantHistory{}, ErrProtocol
		}
		if _, err := parseAccountTime(record.RedeemedAt); err != nil {
			return GrantHistory{}, ErrProtocol
		}
		if slices.Contains(visible, record.Key) {
			out.Redemptions = append(out.Redemptions, record)
		}
	}
	return out, nil
}
