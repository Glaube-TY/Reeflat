package storage

import (
	"context"
	"errors"
	"unicode/utf16"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type FileTextEdit struct {
	Start int64  `json:"start"`
	End   int64  `json:"end"`
	Text  string `json:"text"`
}
type FileTextEditRequest struct {
	FileMutationRequest
	ExpectedVersionID string         `json:"expectedVersionId,omitempty"`
	Edits             []FileTextEdit `json:"edits"`
}

func applyFileTextEdits(original []byte, edits []FileTextEdit, limit int64) ([]byte, error) {
	if len(edits) > 8 || !utf8.Valid(original) {
		return nil, errors.New("invalid_argument")
	}
	result := make([]byte, 0, len(original))
	position := int64(0)
	for _, edit := range edits {
		if edit.Start < position || edit.End < edit.Start || edit.End > int64(len(original)) || !utf8.ValidString(edit.Text) || len(utf16.Encode([]rune(edit.Text))) > 8192 ||
			edit.Start < int64(len(original)) && !utf8.RuneStart(original[edit.Start]) || edit.End < int64(len(original)) && !utf8.RuneStart(original[edit.End]) {
			return nil, errors.New("invalid_argument")
		}
		result = append(result, original[position:edit.Start]...)
		result = append(result, edit.Text...)
		position = edit.End
	}
	result = append(result, original[position:]...)
	if int64(len(result)) > limit {
		return nil, ErrBodyTooLarge
	}
	return result, nil
}
func (s *Session) PrepareTextFileEdits(ctx context.Context, request FileTextEditRequest) (map[string]any, error) {
	r := s.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := s.uploadGuard(ctx); err != nil {
		return nil, err
	}
	if err := s.allowed(false); err != nil {
		return nil, err
	}
	if !contract.IsID(request.FileID) || !contract.IsID(request.RequestID) || request.ExpectedRevision < 1 || request.ExpectedRevision >= maxSafeInteger || (len(request.Edits) == 0 || len(request.Edits) > 8) || validateFileState(request.ExpectedState, s.owner) != nil {
		return nil, errors.New("invalid_argument")
	}
	base, original, err := s.readFileVersion(ctx, FileReadRequest{FileID: request.FileID, Revision: &request.ExpectedRevision}, managedFileLimit(s.owner, "md"))
	if errors.Is(err, ErrNotFound) {
		current, currentErr := s.fileRecord(ctx, r.db["state"], "f.file_id=? AND v.revision=f.revision", request.FileID)
		if currentErr == nil && request.ExpectedRevision <= current.control.ExpectedRevision {
			if err := s.allowed(false); err != nil {
				return nil, err
			}
			return nil, ErrConflict
		}
	}
	if err != nil {
		return nil, err
	}
	if request.ExpectedVersionID != "" && request.ExpectedVersionID != base.VersionID {
		return nil, ErrConflict
	}
	body, err := applyFileTextEdits(original, request.Edits, managedProjectionLimit(&base))
	if err != nil {
		return nil, err
	}
	return s.capturePreparedFile(ctx, base, request.FileMutationRequest, body, nil)
}
