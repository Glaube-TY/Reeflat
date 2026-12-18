package account

import (
	"encoding/json"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"slices"
	"strings"
)

// Only for display reads. Validate the entire wire document before projecting
// exact, case-sensitive field names. Session, proof and mutation decoders do not use this.
func projectDisplay(source []byte, keys ...string) (map[string]json.RawMessage, error) {
	var obj map[string]json.RawMessage
	if contract.Decode(source, &obj) != nil || obj == nil {
		return nil, ErrProtocol
	}
	hit := make(map[string]json.RawMessage, len(keys))
	for _, k := range keys {
		v, ok := obj[k]
		if !ok {
			return nil, ErrProtocol
		}
		hit[k] = v
	}
	return hit, nil
}
func displayObject(source []byte, keys []string, target any) error {
	hit, err := projectDisplay(source, keys...)
	if err != nil {
		return err
	}
	narrowed, err := json.Marshal(hit)
	if err != nil {
		return ErrProtocol
	}
	return exactObject(narrowed, keys, target)
}
func decodeDisplayStatus(source []byte, out *accountWire) error {
	var obj map[string]json.RawMessage
	if contract.Decode(source, &obj) != nil {
		return ErrProtocol
	}
	keys := []string{"account", "entitlements"}
	profileKeys := []string{"id", "email"}
	if _, ok := obj["redemptionAvailable"]; ok {
		keys = append(keys, "redemptionAvailable")
		profileKeys = append(profileKeys, "membership", "expiresAt", "membershipState")
	}
	fields, err := projectDisplay(source, keys...)
	if err != nil {
		return err
	}
	profile, err := projectDisplay(fields["account"], profileKeys...)
	if err != nil || string(profile["email"]) == "null" {
		return ErrProtocol
	}
	fields["account"], err = json.Marshal(profile)
	if err != nil {
		return ErrProtocol
	}
	filtered, err := json.Marshal(fields)
	if err != nil {
		return ErrProtocol
	}
	return decodeAccountPayload(filtered, out, out)
}

type DisplayAccountSummary struct {
	AccountID   string `json:"accountId"`
	DisplayName string `json:"displayName"`
	Membership
	Entitlements     []string `json:"entitlements"`
	Installation     string   `json:"installation"`
	Session          string   `json:"session"`
	WorkspaceDevices string   `json:"workspaceDevices"`
}

var actionKeys = []string{"passwordSignIn", "emailCodeSignIn", "register", "recover", "phoneSignIn", "wechatSignIn", "bindEmail", "bindPhone", "bindWechat", "unbindEmail", "unbindPhone", "unbindWechat"}

func decodeDisplayMethods(source []byte, session *Session) (Methods, error) {
	var obj map[string]json.RawMessage
	var m Methods
	if contract.Decode(source, &obj) != nil {
		return Methods{}, ErrProtocol
	}
	actions := map[string]bool{}
	if version, ok := obj["version"]; ok {
		if string(version) != "2" {
			return Methods{}, ErrProtocol
		}
		var flags map[string]json.RawMessage
		if contract.Decode(obj["actions"], &flags) != nil {
			return Methods{}, ErrProtocol
		}
		for i, k := range actionKeys {
			v, exists := flags[k]
			if !exists {
				if i < 6 {
					return Methods{}, ErrProtocol
				}
				continue
			}
			switch string(v) {
			case "true":
				actions[k] = true
			case "false":
				actions[k] = false
			default:
				return Methods{}, ErrProtocol
			}
		}
		m.Email, m.Phone, m.WeChat = actions["emailCodeSignIn"], actions["phoneSignIn"], actions["wechatSignIn"]
		summary, ok := obj["summary"]
		if !ok || (string(summary) == "null") != (session == nil) {
			return Methods{}, ErrProtocol
		}
		if session != nil {
			var s DisplayAccountSummary
			required := []string{"accountId", "displayName", "membership", "expiresAt", "membershipState", "entitlements", "installation", "session", "workspaceDevices"}
			fields, err := projectDisplay(summary, required...)
			if err != nil || string(fields["displayName"]) == "null" || displayObject(summary, required, &s) != nil || s.AccountID != session.AccountID() || len([]rune(s.DisplayName)) > 24 || strings.TrimSpace(s.DisplayName) != s.DisplayName || !validMembership(&s.Membership) {
				return Methods{}, ErrProtocol
			}
			if _, err := validEntitlements(s.Entitlements); err != nil {
				return Methods{}, err
			}
			if !slices.Contains([]string{"associated", "unknown"}, s.Installation) {
				s.Installation = "unknown"
			}
			if s.Session != "active" {
				s.Session = "unknown"
			}
			s.WorkspaceDevices = "unknown" // Server has no local workspace scope.
			m.Summary = &s
		}
	} else {
		keys := []string{"email", "phone", "wechat", "linked"}
		if _, err := projectDisplay(source, keys...); err != nil {
			return Methods{}, err
		}
		for _, k := range keys[:3] {
			if string(obj[k]) != "false" && string(obj[k]) != "true" {
				return Methods{}, ErrProtocol
			}
		}
		m.Email, m.Phone, m.WeChat = string(obj["email"]) == "true", string(obj["phone"]) == "true", string(obj["wechat"]) == "true"
		actions = map[string]bool{"passwordSignIn": true, "emailCodeSignIn": m.Email, "register": m.Email, "recover": m.Email, "phoneSignIn": m.Phone, "wechatSignIn": m.WeChat}
	}
	linked, ok := obj["linked"]
	if !ok || (string(linked) == "null") != (session == nil) {
		return Methods{}, ErrProtocol
	}
	if session != nil {
		keys := []string{"email", "phone", "wechat"}
		l := new(LinkedMethods)
		f, err := projectDisplay(linked, keys...)
		if err != nil || string(f["email"]) == "null" || string(f["phone"]) == "null" || string(f["wechat"]) == "null" || displayObject(linked, keys, l) != nil || len(l.Email) > 320 || len(l.Phone) > 48 {
			return Methods{}, ErrProtocol
		}
		m.Linked = l
		if _, v2 := obj["version"]; !v2 {
			actions["bindEmail"] = m.Email && l.Email == ""
			actions["bindPhone"] = m.Phone && l.Phone == ""
			actions["bindWechat"] = m.WeChat && !l.WeChat
			// A legacy service returns full contacts. Keep those inside the
			// transport boundary even when talking to an older deployment.
			if l.Email != "" {
				at := strings.LastIndex(l.Email, "@")
				if at > 0 {
					l.Email = "•••" + l.Email[at:]
				} else {
					l.Email = "•••"
				}
			}
			if l.Phone != "" {
				r := []rune(l.Phone)
				if len(r) > 2 {
					l.Phone = "•••" + string(r[len(r)-2:])
				} else {
					l.Phone = "•••"
				}
			}

		}
	}
	m.Actions = actions
	return m, nil
}
