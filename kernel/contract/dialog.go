package contract

import (
	"bytes"
	"encoding/json"
	"errors"
	"math"
	"regexp"
	"strconv"
	"strings"
	"unicode/utf16"
)

var ErrDialog = errors.New("invalid_argument")

type DialogSource struct {
	FileID   string `json:"fileId"`
	Revision int64  `json:"revision"`
	Offset   int64  `json:"offset"`
}
type DialogReminder struct {
	EnabledBy      string `json:"enabledBy"`
	Provider       string `json:"provider"`
	NotificationID string `json:"notificationId"`
	Registered     bool   `json:"registered"`
}
type DialogField struct {
	Key      string
	Kind     string
	Label    map[string]string
	Initial  any
	Profile  string
	Options  *MarkdownEditorOptions
	Choices  []DialogChoice
	Reminder *DialogReminder
}
type MarkdownEditorOptions struct {
	Mode        string `json:"mode,omitempty"`
	Toolbar     *bool  `json:"toolbar,omitempty"`
	Placeholder string `json:"placeholder,omitempty"`
}
type DialogChoice struct {
	Key   string            `json:"key"`
	Label map[string]string `json:"label"`
}
type DialogPrompt struct {
	Kind           string
	Title, Message map[string]string
	Fields         []DialogField
	Source         *DialogSource
	Profile        string
	Options        *MarkdownEditorOptions
	DocumentTitle  *string
}

func dialogUnits(text string) int { return len(utf16.Encode([]rune(text))) }
func dialogNames(value any, limit int) (map[string]string, bool) {
	fields, ok := pluginObject(value, []string{"en", "zh"})
	if !ok {
		return nil, false
	}
	names := map[string]string{}
	for key, value := range fields {
		text, ok := value.(string)
		if !ok || strings.TrimSpace(text) == "" || dialogUnits(text) > limit {
			return nil, false
		}
		names[key] = text
	}
	return names, true
}
func dialogProfile(value any) (string, bool) {
	text, ok := value.(string)
	return text, ok && (text == "full" || text == "compact" || text == "input")
}
func dialogEditorOptions(value any) (*MarkdownEditorOptions, bool) {
	raw, ok := value.(map[string]any)
	if !ok || !objectFields(raw, nil, []string{"mode", "toolbar", "placeholder"}) {
		return nil, false
	}
	options := &MarkdownEditorOptions{}
	if value, present := raw["mode"]; present {
		options.Mode, ok = value.(string)
		if !ok || options.Mode != "source" && options.Mode != "live" && options.Mode != "preview" && options.Mode != "split" {
			return nil, false
		}
	}
	if value, present := raw["toolbar"]; present {
		toolbar, ok := value.(bool)
		if !ok {
			return nil, false
		}
		options.Toolbar = &toolbar
	}
	if value, present := raw["placeholder"]; present {
		options.Placeholder, ok = value.(string)
		if !ok || dialogUnits(options.Placeholder) > 512 {
			return nil, false
		}
	}
	return options, true
}
func dialogInteger(value any, minimum, maximum int64) (int64, bool) {
	number, ok := value.(json.Number)
	if !ok {
		return 0, false
	}
	n, err := number.Int64()
	return n, err == nil && n >= minimum && n <= maximum
}
func dialogDate(value any) bool {
	text, ok := value.(string)
	if !ok || len(text) > 32 {
		return false
	}
	if text == "" {
		return true
	}
	_, err := ParseUTCTime(text)
	return err == nil
}
func DecodeDialogPrompt(source []byte) (*DialogPrompt, error) {
	var raw map[string]any
	if len(source) > 16384 || Decode(source, &raw) != nil {
		return nil, ErrDialog
	}
	kind, _ := raw["kind"].(string)
	required := []string{"kind", "title"}
	optional := []string{}
	switch kind {
	case "alert", "confirm":
		required = append(required, "message")
	case "form":
		required = append(required, "fields")
		optional = append(optional, "message")
	case "editor", "markdown":
		required = append(required, "source")
		optional = append(optional, "editorProfile", "editorOptions")
		if kind == "editor" {
			optional = append(optional, "documentTitle")
		}
	default:
		return nil, ErrDialog
	}
	if !objectFields(raw, required, optional) {
		return nil, ErrDialog
	}
	title, ok := dialogNames(raw["title"], 128)
	if !ok {
		return nil, ErrDialog
	}
	prompt := &DialogPrompt{Kind: kind, Title: title, Profile: "compact"}
	if value, present := raw["message"]; present {
		prompt.Message, ok = dialogNames(value, 2048)
		if !ok {
			return nil, ErrDialog
		}
	}
	if value, present := raw["editorProfile"]; present {
		prompt.Profile, ok = dialogProfile(value)
		if !ok {
			return nil, ErrDialog
		}
	}
	if value, present := raw["documentTitle"]; present {
		text, ok := value.(string)
		if !ok || dialogUnits(text) > 512 {
			return nil, ErrDialog
		}
		prompt.DocumentTitle = &text
	}
	if value, present := raw["editorOptions"]; present {
		prompt.Options, ok = dialogEditorOptions(value)
		if !ok {
			return nil, ErrDialog
		}
	}
	if value, present := raw["source"]; present {
		fields, ok := value.(map[string]any)
		if !ok || !objectFields(fields, []string{"fileId", "revision"}, []string{"offset"}) {
			return nil, ErrDialog
		}
		file, _ := fields["fileId"].(string)
		revision, ok := dialogInteger(fields["revision"], 1, 9007199254740990)
		offset := int64(0)
		if value, present := fields["offset"]; present {
			var valid bool
			offset, valid = dialogInteger(value, 0, 1048576)
			if !valid {
				return nil, ErrDialog
			}
		}
		if !IsID(file) || !ok {
			return nil, ErrDialog
		}
		prompt.Source = &DialogSource{file, revision, offset}
	}
	if kind == "form" {
		fields, ok := raw["fields"].([]any)
		if !ok || len(fields) < 1 || len(fields) > 12 {
			return nil, ErrDialog
		}
		seen := map[string]bool{}
		for _, value := range fields {
			field, err := decodeDialogField(value)
			if err != nil || seen[field.Key] {
				return nil, ErrDialog
			}
			seen[field.Key] = true
			prompt.Fields = append(prompt.Fields, field)
		}
		for _, field := range prompt.Fields {
			if field.Reminder == nil {
				continue
			}
			matched := false
			for _, toggle := range prompt.Fields {
				matched = matched || toggle.Key == field.Reminder.EnabledBy && toggle.Kind == "toggle"
			}
			if !matched {
				return nil, ErrDialog
			}
		}
	}
	return prompt, nil
}
func decodeDialogField(value any) (DialogField, error) {
	field := DialogField{Profile: "compact"}
	raw, ok := value.(map[string]any)
	if !ok || !objectFields(raw, []string{"key", "label", "kind", "initial"}, []string{"choices", "editorProfile", "editorOptions", "reminder"}) {
		return field, ErrDialog
	}
	field.Key, _ = raw["key"].(string)
	field.Kind, _ = raw["kind"].(string)
	field.Initial = raw["initial"]
	field.Label, ok = dialogNames(raw["label"], 128)
	if !PluginKey(field.Key) || !ok {
		return field, ErrDialog
	}
	initialOK := false
	switch field.Kind {
	case "text", "markdown", "choice":
		text, ok := field.Initial.(string)
		limit := 512
		if field.Kind == "markdown" {
			limit = 8192
		}
		if field.Kind == "choice" {
			limit = 128
		}
		initialOK = ok && dialogUnits(text) <= limit
	case "number":
		n, ok := pluginNumber(field.Initial)
		initialOK = ok && math.Abs(n) <= 1e12
	case "toggle":
		_, initialOK = field.Initial.(bool)
	case "dateTime":
		initialOK = dialogDate(field.Initial)
	}
	if !initialOK {
		return field, ErrDialog
	}
	if value, present := raw["reminder"]; present {
		fields, valid := pluginObject(value, []string{"enabledBy", "provider", "notificationId", "registered"})
		if field.Kind != "dateTime" || !valid {
			return field, ErrDialog
		}
		enabledBy, _ := fields["enabledBy"].(string)
		provider, _ := fields["provider"].(string)
		notificationID, _ := fields["notificationId"].(string)
		registered, valid := fields["registered"].(bool)
		if !valid || !PluginKey(enabledBy) || !PluginKey(provider) || !IsID(notificationID) {
			return field, ErrDialog
		}
		field.Reminder = &DialogReminder{enabledBy, provider, notificationID, registered}
	}
	if value, present := raw["editorProfile"]; present {
		if field.Kind != "markdown" {
			return field, ErrDialog
		}
		field.Profile, ok = dialogProfile(value)
		if !ok {
			return field, ErrDialog
		}
	}
	if value, present := raw["editorOptions"]; present {
		if field.Kind != "markdown" {
			return field, ErrDialog
		}
		field.Options, ok = dialogEditorOptions(value)
		if !ok {
			return field, ErrDialog
		}
	}
	if field.Kind == "choice" {
		choices, ok := raw["choices"].([]any)
		if !ok || len(choices) < 1 || len(choices) > 32 {
			return field, ErrDialog
		}
		seen := map[string]bool{}
		for _, value := range choices {
			raw, ok := pluginObject(value, []string{"key", "label"})
			if !ok {
				return field, ErrDialog
			}
			key, _ := raw["key"].(string)
			label, ok := dialogNames(raw["label"], 128)
			if !PluginKey(key) || !ok || seen[key] {
				return field, ErrDialog
			}
			seen[key] = true
			field.Choices = append(field.Choices, DialogChoice{key, label})
		}
		if !seen[field.Initial.(string)] {
			return field, ErrDialog
		}
	} else if _, present := raw["choices"]; present {
		return field, ErrDialog
	}
	return field, nil
}
func (prompt *DialogPrompt) Bytes() ([]byte, error) {
	fields := prompt.Fields
	var profile *string
	if prompt.Profile != "compact" {
		profile = &prompt.Profile
	}
	return MarshalJSON(struct {
		Kind          string                 `json:"kind"`
		Title         map[string]string      `json:"title"`
		Message       map[string]string      `json:"message,omitempty"`
		Fields        []DialogField          `json:"fields,omitempty"`
		Source        *DialogSource          `json:"source,omitempty"`
		DocumentTitle *string                `json:"documentTitle,omitempty"`
		Profile       *string                `json:"editorProfile,omitempty"`
		Options       *MarkdownEditorOptions `json:"editorOptions,omitempty"`
	}{prompt.Kind, prompt.Title, prompt.Message, fields, prompt.Source, prompt.DocumentTitle, profile, prompt.Options})
}
func (prompt *DialogPrompt) InitialInputs() (map[string]json.RawMessage, error) {
	values := map[string]json.RawMessage{}
	if prompt.DocumentTitle != nil {
		value, err := CanonicalJSON(*prompt.DocumentTitle)
		if err != nil {
			return nil, err
		}
		values["title"] = value
	}
	for _, field := range prompt.Fields {
		value, err := CanonicalJSON(field.Initial)
		if err != nil {
			return nil, err
		}
		if field.Kind == "number" {
			value, err = CanonicalJSON(string(value))
			if err != nil {
				return nil, err
			}
		}
		values[field.Key] = value
	}
	return values, nil
}

var dialogDecimal = regexp.MustCompile(`^[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?$`)

func ParseDialogNumber(text string) (any, error) {
	text = strings.TrimSpace(text)
	sign := ""
	digits := text
	if strings.HasPrefix(digits, "-") || strings.HasPrefix(digits, "+") {
		sign, digits = digits[:1], digits[1:]
	}
	if strings.HasPrefix(strings.ToLower(digits), "0x") {
		n, err := strconv.ParseInt(sign+digits[2:], 16, 64)
		if err != nil || math.Abs(float64(n)) > 1e12 {
			return nil, ErrDialog
		}
		return n, nil
	}
	if !dialogDecimal.MatchString(text) {
		return nil, ErrDialog
	}
	if n, err := strconv.ParseInt(text, 10, 64); err == nil {
		if math.Abs(float64(n)) > 1e12 {
			return nil, ErrDialog
		}
		return n, nil
	}
	n, err := strconv.ParseFloat(text, 64)
	if err != nil || math.IsNaN(n) || math.IsInf(n, 0) || math.Abs(n) > 1e12 {
		return nil, ErrDialog
	}
	return n, nil
}
func (prompt *DialogPrompt) Inputs(values map[string]json.RawMessage, typed bool) (map[string]json.RawMessage, error) {
	if prompt.Kind != "form" || len(values) != len(prompt.Fields) {
		return nil, ErrDialog
	}
	output := map[string]json.RawMessage{}
	for _, field := range prompt.Fields {
		raw, ok := values[field.Key]
		if !ok {
			return nil, ErrDialog
		}
		if field.Kind == "toggle" {
			if !bytes.Equal(raw, []byte("true")) && !bytes.Equal(raw, []byte("false")) {
				return nil, ErrDialog
			}
			output[field.Key] = bytes.Clone(raw)
			continue
		}
		limit := 512
		if field.Kind == "markdown" {
			limit = 8192
		}
		if field.Kind == "number" || field.Kind == "dateTime" {
			limit = 32
		}
		if field.Kind == "choice" {
			limit = 128
		}
		text, err := DecodeProtectedText(raw, limit)
		if err != nil {
			return nil, err
		}
		if field.Kind == "choice" || field.Kind == "dateTime" || typed {
			value, err := text.UTF8()
			if err != nil {
				return nil, err
			}
			if field.Kind == "choice" {
				found := false
				for _, choice := range field.Choices {
					found = found || choice.Key == value
				}
				if !found {
					return nil, ErrDialog
				}
			}
			if field.Kind == "dateTime" && !dialogDate(value) {
				return nil, ErrDialog
			}
			if typed && field.Kind == "number" {
				number, err := ParseDialogNumber(value)
				if err != nil {
					return nil, err
				}
				raw, err = CanonicalJSON(number)
				if err != nil {
					return nil, err
				}
				output[field.Key] = raw
				continue
			}
		}
		output[field.Key] = text.JSON()
	}
	return output, nil
}

func (field DialogField) MarshalJSON() ([]byte, error) {
	var profile *string
	if field.Profile != "compact" {
		profile = &field.Profile
	}
	return MarshalJSON(struct {
		Key      string                 `json:"key"`
		Label    map[string]string      `json:"label"`
		Kind     string                 `json:"kind"`
		Initial  any                    `json:"initial"`
		Profile  *string                `json:"editorProfile,omitempty"`
		Choices  []DialogChoice         `json:"choices,omitempty"`
		Options  *MarkdownEditorOptions `json:"editorOptions,omitempty"`
		Reminder *DialogReminder        `json:"reminder,omitempty"`
	}{field.Key, field.Label, field.Kind, field.Initial, profile, field.Choices, field.Options, field.Reminder})
}
