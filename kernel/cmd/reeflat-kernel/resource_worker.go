package main

import (
	"context"
	"encoding/json"
	"path/filepath"
	"slices"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func workerDirectoryChoose(ctx context.Context, system platform.System, source json.RawMessage) (any, error) {
	var request platform.DirectoryDialogRequest
	var fields map[string]json.RawMessage
	if contract.Decode(source, &request) != nil || contract.Decode(source, &fields) != nil || len(fields) != 3 || fields["ownerWindow"] == nil || fields["ownerProcessId"] == nil || fields["title"] == nil {
		return nil, platform.ErrInvalid
	}
	chooser, ok := system.(interface {
		ChooseDirectory(context.Context, platform.DirectoryDialogRequest) (*string, error)
	})
	if !ok {
		return nil, platform.ErrUnavailable
	}
	wait, cancel := context.WithTimeout(ctx, 2*time.Minute)
	defer cancel()
	return chooser.ChooseDirectory(wait, request)
}

// Only the main-owned worker accepts these private filesystem descriptors.
func workerResourceCall(ctx context.Context, system platform.System, method string, source json.RawMessage) (any, error) {
	var input struct {
		EntryKey       string                   `json:"entryKey,omitempty"`
		Kind           string                   `json:"kind,omitempty"`
		Language       string                   `json:"language,omitempty"`
		PixelSize      *int                     `json:"pixelSize,omitempty"`
		Path           string                   `json:"path,omitempty"`
		Grant          *platform.DirectoryGrant `json:"grant,omitempty"`
		Parent         string                   `json:"parent,omitempty"`
		Offset         *int                     `json:"offset,omitempty"`
		Limit          *int                     `json:"limit,omitempty"`
		Protected      []string                 `json:"protectedRoots"`
		OwnerWindow    string                   `json:"ownerWindow,omitempty"`
		OwnerProcessID uint32                   `json:"ownerProcessId,omitempty"`
	}
	var fields map[string]json.RawMessage
	if contract.Decode(source, &input) != nil || contract.Decode(source, &fields) != nil || len(input.Protected) > 16 {
		return nil, platform.ErrInvalid
	}
	allowed := []string{"protectedRoots", "grant", "parent", "offset", "limit"}
	if method == "native.resources.inspect" {
		allowed = []string{"protectedRoots", "path"}
	}
	if method == "native.resources.menu" {
		allowed = []string{"protectedRoots", "grant", "entryKey", "ownerWindow", "ownerProcessId", "kind", "language"}
	}
	if method == "native.resources.open" {
		allowed = []string{"protectedRoots", "grant", "entryKey"}
	}
	if method == "native.resources.icon" {
		allowed = []string{"protectedRoots", "grant", "entryKey", "pixelSize"}
	}
	for key := range fields {
		if !slices.Contains(allowed, key) {
			return nil, platform.ErrInvalid
		}
	}
	for _, root := range input.Protected {
		if !platform.ValidSystemText(root, 8192) || !filepath.IsAbs(root) || filepath.Clean(root) != root {
			return nil, platform.ErrInvalid
		}
	}
	switch method {
	case "native.resources.inspect":
		if len(fields) != 2 || fields["path"] == nil || fields["protectedRoots"] == nil {
			return nil, platform.ErrInvalid
		}
		return storage.InspectResourceDirectory(ctx, input.Path, input.Protected)
	case "native.resources.list":
		if input.Grant == nil || fields["protectedRoots"] == nil || len(fields) < 2 {
			return nil, platform.ErrInvalid
		}
		offset, limit := 0, 5
		if input.Offset != nil {
			offset = *input.Offset
		}
		if input.Limit != nil {
			limit = *input.Limit
		}
		if offset < 0 || offset > 4096 || limit < 1 || limit > 20 {
			return nil, platform.ErrInvalid
		}
		entries, err := storage.ListResourceDirectory(ctx, *input.Grant, input.Parent, input.Protected)
		if err != nil {
			return nil, err
		}
		items := []platform.ResourceEntry{}
		for i := offset; i < len(entries) && len(items) < limit; i++ {
			candidate := append(items, entries[i])
			encoded, err := contract.MarshalJSON(candidate)
			if err != nil {
				return nil, err
			}
			if len(encoded) > 6144 {
				if len(items) == 0 {
					return nil, storage.ErrBodyTooLarge
				}
				break
			}
			items = candidate
		}
		var next *int
		if offset+len(items) < len(entries) {
			value := offset + len(items)
			next = &value
		}
		return platform.ResourcePage{Items: items, NextOffset: next}, nil
	case "native.resources.menu":
		if input.Kind != "" {
			if input.Grant != nil || fields["protectedRoots"] == nil || len(fields) < 5 || len(fields) > 6 {
				return nil, platform.ErrInvalid
			}
			wait, cancel := context.WithTimeout(ctx, 2*time.Minute)
			defer cancel()
			return workerShellMenu(wait, system, input.Kind, input.EntryKey, platform.ResourceMenuOwner{OwnerWindow: input.OwnerWindow, OwnerProcessID: input.OwnerProcessID, Language: input.Language}, input.Protected)
		}
		if (len(fields) != 5 && len(fields) != 6) || input.Grant == nil || !contract.IsID(input.Grant.AuthorizationID) || fields["protectedRoots"] == nil || !platform.ResourceEntryKey(input.EntryKey) || input.OwnerWindow == "" || input.OwnerProcessID == 0 {
			return nil, platform.ErrInvalid
		}
		native, ok := system.(interface {
			ResourceMenu(context.Context, string, platform.ResourceMenuOwner) (platform.ResourceMenuResult, error)
		})
		if !ok {
			return nil, platform.ErrUnavailable
		}
		wait, cancel := context.WithTimeout(ctx, 2*time.Minute)
		defer cancel()
		var result platform.ResourceMenuResult
		err := storage.WithResourceMenuEntry(wait, *input.Grant, input.EntryKey, input.Protected, func(path string, _ bool, verify func(context.Context) error) error {
			var err error
			result, err = native.ResourceMenu(platform.WithDispatchCheck(wait, verify), path, platform.ResourceMenuOwner{OwnerWindow: input.OwnerWindow, OwnerProcessID: input.OwnerProcessID, Language: input.Language})
			return err
		})
		return result, err
	case "native.resources.open":
		if len(fields) != 3 || input.Grant == nil || !contract.IsID(input.Grant.AuthorizationID) || fields["protectedRoots"] == nil || !platform.ResourceEntryKey(input.EntryKey) {
			return nil, platform.ErrInvalid
		}
		opener, ok := system.(interface {
			OpenResource(context.Context, string) error
		})
		if !ok {
			return nil, platform.ErrUnavailable
		}
		err := storage.WithResourceEntry(ctx, *input.Grant, input.EntryKey, input.Protected, func(path string, _ bool) error { return opener.OpenResource(ctx, path) })
		return nil, err
	case "native.resources.icon":
		if input.Grant == nil || fields["protectedRoots"] == nil || !platform.ResourceEntryKey(input.EntryKey) {
			return nil, platform.ErrInvalid
		}
		size := 24
		if input.PixelSize != nil {
			size = *input.PixelSize
		}
		if !platform.ValidResourceIconSize(size) {
			return nil, platform.ErrInvalid
		}
		icons, ok := system.(interface {
			ResourceIcon(context.Context, string, int) ([]byte, error)
		})
		if !ok {
			return nil, platform.ErrUnavailable
		}
		var icon []byte
		err := storage.WithResourceEntry(ctx, *input.Grant, input.EntryKey, input.Protected, func(path string, _ bool) error {
			var err error
			icon, err = icons.ResourceIcon(ctx, path, size)
			return err
		})
		return icon, err
	}
	return nil, platform.ErrUnavailable
}
