package contract

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"slices"
	"strings"
	"unicode"
	"unicode/utf16"
	"unicode/utf8"
)

type PluginNotificationSource struct {
	Key       string `json:"key"`
	Operation string `json:"operation"`
}

func (p *PluginDeclaration) decodeNotifications(raw map[string]any) error {
	values := []any{}
	if value, present := raw["notificationSources"]; present {
		var ok bool
		values, ok = pluginList(value, 8)
		if !ok {
			return ErrPluginDeclaration
		}
	}
	if (len(values) != 0) != slices.Contains(p.RequiredCapabilities, "notifications.publish") {
		return ErrPluginDeclaration
	}
	seen := map[string]bool{}
	for _, value := range values {
		item, ok := pluginObject(value, []string{"key", "operation"})
		if !ok {
			return ErrPluginDeclaration
		}
		key, keyOK := item["key"].(string)
		operation, operationOK := item["operation"].(string)
		op, found := p.Operation(operation)
		if !keyOK || !operationOK || !PluginKey(key) || seen[key] || !found || op.DomainOperationKey != "read" {
			return ErrPluginDeclaration
		}
		seen[key] = true
		p.NotificationSources = append(p.NotificationSources, PluginNotificationSource{key, operation})
	}
	return nil
}

type NotificationTarget struct {
	SourceKey string `json:"sourceKey"`
	EntityID  string `json:"entityId"`
}

func DecodeNotificationTarget(encoded []byte) (NotificationTarget, error) {
	var target NotificationTarget
	if len(encoded) > 256 || Decode(encoded, &target) != nil || !PluginKey(target.SourceKey) || !IsID(target.EntityID) {
		return NotificationTarget{}, errors.New("invalid_argument")
	}
	return target, nil
}

type NotificationPlanItem struct {
	ID            string              `json:"id"`
	OccurrenceKey string              `json:"occurrenceKey"`
	FireAt        string              `json:"fireAt"`
	Title         map[string]string   `json:"title"`
	Body          map[string]string   `json:"body"`
	Target        *NotificationTarget `json:"target,omitempty"`
}
type NotificationPlanPage struct {
	Items      []NotificationPlanItem `json:"items"`
	NextCursor *string                `json:"nextCursor"`
}

func notificationText(value any, maximum int, required bool) (map[string]string, error) {
	raw, ok := pluginObject(value, []string{"en", "zh"})
	if !ok {
		return nil, errors.New("invalid_argument")
	}
	text := map[string]string{}
	for _, key := range []string{"en", "zh"} {
		value, ok := raw[key].(string)
		if !ok || len(utf16.Encode([]rune(value))) > maximum || strings.ContainsRune(value, 0) || required && strings.TrimFunc(value, func(r rune) bool { return unicode.IsSpace(r) || r == '\ufeff' }) == "" {
			return nil, errors.New("invalid_argument")
		}
		text[key] = value
	}
	return text, nil
}
func DecodeNotificationPlan(source []byte) (NotificationPlanPage, error) {
	invalid := errors.New("invalid_argument")
	var raw struct {
		Items      []json.RawMessage `json:"items"`
		NextCursor *string           `json:"nextCursor"`
	}
	var fields map[string]json.RawMessage
	if len(source) > 15*1024 || Decode(source, &raw) != nil || json.Unmarshal(source, &fields) != nil || len(fields) != 2 || fields["items"] == nil || fields["nextCursor"] == nil || bytes.Equal(bytes.TrimSpace(fields["items"]), []byte("null")) || len(raw.Items) > 5 || raw.NextCursor != nil && len(utf16.Encode([]rune(*raw.NextCursor))) > 4096 {
		return NotificationPlanPage{}, invalid
	}
	page := NotificationPlanPage{Items: []NotificationPlanItem{}, NextCursor: raw.NextCursor}
	for _, encoded := range raw.Items {
		var value map[string]any
		if Decode(encoded, &value) != nil || !objectFields(value, []string{"id", "occurrenceKey", "fireAt", "title", "body"}, []string{"target"}) {
			return NotificationPlanPage{}, invalid
		}
		id, idOK := value["id"].(string)
		occurrence, occurrenceOK := value["occurrenceKey"].(string)
		fire, fireOK := value["fireAt"].(string)
		at, err := ParseUTCTime(fire)
		if !idOK || !IsID(id) || !occurrenceOK || occurrence == "" || len(utf16.Encode([]rune(occurrence))) > 128 || strings.ContainsRune(occurrence, 0) || !fireOK || err != nil || at.UnixMilli() < 0 || at.Nanosecond()%1000000 != 0 {
			return NotificationPlanPage{}, invalid
		}
		title, err := notificationText(value["title"], 512, true)
		if err != nil {
			return NotificationPlanPage{}, err
		}
		body, err := notificationText(value["body"], 1024, false)
		if err != nil {
			return NotificationPlanPage{}, err
		}
		payload, err := MarshalJSON(struct {
			Title map[string]string `json:"title"`
			Body  map[string]string `json:"body"`
		}{title, body})
		if err != nil || len(payload) > 8192 {
			return NotificationPlanPage{}, invalid
		}
		item := NotificationPlanItem{ID: id, OccurrenceKey: occurrence, FireAt: fire, Title: title, Body: body}
		if value, present := value["target"]; present {
			encoded, err := MarshalJSON(value)
			if err != nil {
				return NotificationPlanPage{}, invalid
			}
			target, err := DecodeNotificationTarget(encoded)
			if err != nil {
				return NotificationPlanPage{}, invalid
			}
			item.Target = &target
		}
		page.Items = append(page.Items, item)
	}
	return page, nil
}

// NotificationKey is a device intent identity; the reminder UUID remains Canonical.
func NotificationKey(installation, module, id, occurrence string, fireAt int64) (string, error) {
	if !IsID(installation) || !PluginKey(module) || !IsID(id) || !utf8.ValidString(occurrence) || occurrence == "" || len(utf16.Encode([]rune(occurrence))) > 128 || strings.ContainsRune(occurrence, 0) || fireAt < 0 || fireAt > 253402300799999 {
		return "", errors.New("invalid_argument")
	}
	encoded, err := MarshalJSON([]any{installation, module, id, occurrence, fireAt})
	if err != nil {
		return "", err
	}
	hash := sha256.Sum256(encoded)
	return hex.EncodeToString(hash[:]), nil
}
