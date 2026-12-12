package storage

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"slices"
	"strings"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const mobileHomeKey = "mobile-home"
const mobileHomePath = "settings/k-mobile-home.json"

type mobileCard struct {
	ID      string             `json:"id"`
	View    string             `json:"view"`
	Size    string             `json:"size"`
	Options *map[string]string `json:"options,omitempty"`
}

type mobileLayout struct {
	Schema int          `json:"schema"`
	Icons  []string     `json:"icons"`
	Cards  []mobileCard `json:"cards"`
	Tabs   []string     `json:"tabs"`
}

func newMobileHome() (json.RawMessage, error) {
	layout := mobileLayout{
		Schema: 1,
		Icons:  []string{"notes/main", "tasks/main", "calendar/main", "journal/main", "accounting/main", "capsules/main", "launcher/main", "assistant/main", "welcome/main"},
		Tabs:   []string{"notes/main", "tasks/main", "calendar/main"},
		Cards:  []mobileCard{{View: "notes/recent", Size: "W"}, {View: "tasks/today", Size: "S"}, {View: "notes/favorites", Size: "S"}},
	}
	for index := range layout.Cards {
		id, err := contract.NewID()
		if err != nil {
			return nil, err
		}
		layout.Cards[index].ID = id
	}
	return contract.MarshalJSON(layout)
}

func mobileViewKey(route string) bool {
	module, key, ok := strings.Cut(route, "/")
	return ok && contract.PluginKey(module) && contract.PluginKey(key)
}

func decodeMobileLayout(value json.RawMessage) (mobileLayout, error) {
	var layout mobileLayout
	invalid := errors.New("invalid_argument")
	canonical, err := normalizeSharedSetting(value)
	if err != nil || contract.Decode(value, &layout) != nil || layout.Schema != 1 || layout.Cards == nil || len(layout.Icons) > 9 || len(layout.Tabs) > 3 {
		return mobileLayout{}, invalid
	}
	encoded, err := contract.MarshalJSON(layout)
	if err != nil {
		return mobileLayout{}, err
	}
	strict, err := normalizeSharedSetting(encoded)
	if err != nil || !bytes.Equal(canonical, strict) {
		return mobileLayout{}, invalid
	}
	for _, entries := range [][]string{layout.Icons, layout.Tabs} {
		if entries == nil {
			return mobileLayout{}, invalid
		}
		for index, key := range entries {
			if !mobileViewKey(key) || slices.Contains(entries[:index], key) {
				return mobileLayout{}, invalid
			}
		}
	}
	seen := map[string]bool{}
	for _, card := range layout.Cards {
		if !contract.IsID(card.ID) || strings.ToLower(card.ID) != card.ID || seen[card.ID] || !mobileViewKey(card.View) || card.Size != "S" && card.Size != "W" {
			return mobileLayout{}, invalid
		}
		seen[card.ID] = true
		if card.Options == nil {
			continue
		}
		if len(*card.Options) > 8 {
			return mobileLayout{}, invalid
		}
		for key, text := range *card.Options {
			if !contract.PluginKey(key) || utf8.RuneCountInString(text) > 1024 || strings.ContainsRune(text, 0) {
				return mobileLayout{}, invalid
			}
		}
	}
	return layout, nil
}

func validateMobileHome(value json.RawMessage) error {
	_, err := decodeMobileLayout(value)
	return err
}

func decodeMobileHomeDocument(source []byte) (json.RawMessage, error) {
	var document sharedSettingDocument
	if len(source) > 8192 || contract.Decode(source, &document) != nil || !bareHashPattern.MatchString(document.PriorState) || validateMobileHome(document.Value) != nil {
		return nil, ErrIncompatible
	}
	return normalizeSharedSetting(document.Value)
}

func (r *Root) validateMobilePlacement(ctx context.Context, layout mobileLayout) error {
	installed, err := r.pluginInstallations(ctx, r.localDeviceID)
	if err != nil {
		return err
	}
	views := make(map[string]contract.PluginView)
	for _, record := range installed {
		if !record.Enabled() || !record.Installed() {
			continue
		}
		declaration, err := contract.DecodePluginDeclaration(record.descriptor)
		if err != nil {
			continue
		}
		for _, view := range declaration.Views {
			views[record.Key()+"/"+view.Key] = view
		}
	}
	invalid := errors.New("invalid_argument")
	for _, route := range append(slices.Clone(layout.Icons), layout.Tabs...) {
		if view, ok := views[route]; ok && (view.Role != "primary" || !slices.Contains(view.Hosts, "mobilePage")) {
			return invalid
		}
	}
	counts := map[string]int64{}
	for _, card := range layout.Cards {
		view, known := views[card.View]
		if !known {
			continue
		}
		counts[card.View]++
		if view.Role != "secondary" || view.Bento == nil || !slices.Contains(view.Bento.Sizes, card.Size) || view.MaxInstances != nil && counts[card.View] > *view.MaxInstances {
			return invalid
		}
		if card.Options != nil {
			for key, value := range *card.Options {
				if !slices.ContainsFunc(view.Bento.Options, func(field contract.PluginBentoOption) bool {
					return field.Key == key && utf8.RuneCountInString(value) <= field.MaxLength
				}) {
					return invalid
				}
			}
		}
	}
	return nil
}
