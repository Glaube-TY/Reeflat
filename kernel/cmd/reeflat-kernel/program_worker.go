package main

import (
	"context"
	"encoding/json"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"path/filepath"
	"time"
)

func workerProgramCall(ctx context.Context, system platform.System, method string, source json.RawMessage) (any, error) {
	if method == "native.programs.choose" {
		var request platform.DirectoryDialogRequest
		var fields map[string]json.RawMessage
		if contract.Decode(source, &request) != nil || contract.Decode(source, &fields) != nil || len(fields) != 3 {
			return nil, platform.ErrInvalid
		}
		native, ok := system.(interface {
			ChoosePrograms(context.Context, platform.DirectoryDialogRequest) ([]string, error)
		})
		if !ok {
			return nil, platform.ErrUnavailable
		}
		wait, cancel := context.WithTimeout(ctx, 2*time.Minute)
		defer cancel()
		return native.ChoosePrograms(wait, request)
	}
	var input struct {
		Paths     []string `json:"paths"`
		Protected []string `json:"protectedRoots"`
	}
	var fields map[string]json.RawMessage
	if contract.Decode(source, &input) != nil || contract.Decode(source, &fields) != nil || len(fields) != 2 || len(input.Paths) < 1 || len(input.Paths) > 20 || len(input.Protected) < 1 || len(input.Protected) > 16 {
		return nil, platform.ErrInvalid
	}
	result := []platform.LocalProgram{}
	for _, path := range input.Paths {
		if !filepath.IsAbs(path) || filepath.Clean(path) != path || !platform.ValidSystemText(path, 8192) || !platform.ProgramExtension(filepath.Ext(path)) {
			return nil, platform.ErrInvalid
		}
		grant, err := storage.InspectResourceDirectory(ctx, filepath.Dir(path), input.Protected)
		if err != nil {
			return nil, err
		}
		key := filepath.Base(path)
		err = storage.WithResourceEntry(ctx, grant, key, input.Protected, func(_ string, directory bool) error {
			if directory {
				return platform.ErrInvalid
			}
			return nil
		})
		if err != nil {
			return nil, err
		}
		result = append(result, platform.LocalProgram{Grant: grant, EntryKey: key})
	}
	return result, nil
}
