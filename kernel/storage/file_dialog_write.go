package storage

import (
	"context"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type DialogFileWriteRequest struct {
	FileMutationRequest
	Input         DialogTextReference `json:"input"`
	FileExtension *string             `json:"fileExtension,omitempty"`
	MIME          *string             `json:"mime,omitempty"`
	PrefixEdits   []FileTextEdit      `json:"prefixEdits,omitempty"`
}

func (input *ConfirmedDialogInput) PrepareFileWrite(ctx context.Context, session *Session, request DialogFileWriteRequest) (map[string]any, error) {
	retention := input.retention
	retention.mu.Lock()
	defer retention.mu.Unlock()
	r := retention.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if !input.open.Load() || session == nil || session.root != r || session.installation != retention.draft.installation || session.owner != retention.draft.module || session.selection == nil || session.selection.digest != retention.draft.digest || contract.IsReadOnly(ctx) {
		return nil, ErrForbidden
	}
	if err := session.uploadGuard(ctx); err != nil {
		return nil, err
	}
	if err := session.allowed(false); err != nil {
		return nil, err
	}
	draft, text, err := readDialog(ctx, r.db["runtime"], retention.draft.id)
	if err != nil {
		return nil, err
	}
	if !sameDialog(draft, retention.draft) || text == nil || retention.text == nil || text.session != retention.text.session || request.Input != input.reference || text.reference() != input.reference || draft.phase != "submitting" {
		return nil, ErrForbidden
	}
	payload, _ := decodeDialogPayload(draft.body)
	if payload.confirmed == nil || !*payload.confirmed || payload.prompt.Kind != "editor" {
		return nil, ErrForbidden
	}
	source := payload.prompt.Source
	if request.FileID != source.FileID || request.ExpectedRevision != source.Revision {
		return nil, ErrConflict
	}
	if !contract.IsID(request.RequestID) || validateFileState(request.ExpectedState, session.owner) != nil {
		return nil, errors.New("invalid_argument")
	}
	base, original, err := session.readFileVersion(ctx, FileReadRequest{FileID: source.FileID, Revision: &source.Revision}, MaxFileBytes)
	if err != nil {
		return nil, err
	}
	if source.Offset > int64(len(original)) || len(retention.prefix) != int(source.Offset) {
		return nil, ErrConflict
	}
	prefix, err := applyFileTextEdits(retention.prefix, request.PrefixEdits, MaxFileBytes)
	if err != nil {
		return nil, err
	}
	value, err := text.text.UTF8()
	if err != nil {
		return nil, err
	}
	body := append(prefix, []byte(value)...)
	if len(body) > MaxFileBytes {
		return nil, ErrBodyTooLarge
	}
	extension := "txt"
	if request.FileExtension != nil {
		extension = *request.FileExtension
	}
	base.Extension, base.MIME = extension, request.MIME
	if !input.open.Load() {
		return nil, ErrForbidden
	}
	return session.capturePreparedFile(ctx, base, request.FileMutationRequest, body, func() bool { return input.open.Load() })
}

// The caller holds the Root writer and has verified the complete immutable source.
func (session *Session) capturePreparedFile(ctx context.Context, base fileControl, request FileMutationRequest, body []byte, current func() bool) (map[string]any, error) {
	if err := session.requireFreshFileRequest(ctx, request.RequestID); err != nil {
		return nil, err
	}
	version, err := contract.NewID()
	if err != nil {
		return nil, err
	}
	object, err := contract.NewID()
	if err != nil {
		return nil, err
	}
	base.RequestID, base.VersionID, base.ObjectID = request.RequestID, version, object
	base.ExpectedRevision, base.ExpectedState, base.ContentHash, base.Size = request.ExpectedRevision, request.ExpectedState, digest(body), int64(len(body))
	revision := int64(0)
	if len(body) > 0 {
		revision = 1
	}
	upload := &fileUpload{protectedFileInput{base, body}, session.installation, int64(len(body)), revision, time.Now().Unix()}
	tx, err := session.root.db["runtime"].BeginTx(ctx, nil)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	if err := session.insertFileUpload(ctx, tx, upload); err != nil {
		return nil, err
	}
	if session.allowed(false) != nil || session.allowed(true) != nil || current != nil && !current() {
		return nil, ErrForbidden
	}
	if err := tx.Commit(); err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	if current != nil && !current() {
		return nil, ErrUnknown
	}
	return upload.progress(), session.uploadBarrier("upload-prepared")
}
