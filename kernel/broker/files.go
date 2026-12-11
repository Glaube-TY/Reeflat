package broker

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type FileEffect struct {
	Outcome map[string]any
	Changed bool
}

func (effect FileEffect) MarshalJSON() ([]byte, error) { return json.Marshal(effect.Outcome) }

func decodeFileArgs(input json.RawMessage, target any, required ...string) (map[string]json.RawMessage, error) {
	if len(input) > 16*1024-512 {
		return nil, storage.ErrBodyTooLarge
	}
	if contract.Decode(input, target) != nil {
		return nil, errors.New("invalid_argument")
	}
	var fields map[string]json.RawMessage
	if json.Unmarshal(input, &fields) != nil || fields == nil {
		return nil, errors.New("invalid_argument")
	}
	for key, value := range fields {
		if string(value) == "null" && key != "mime" {
			return nil, errors.New("invalid_argument")
		}
	}
	for _, key := range required {
		if _, ok := fields[key]; !ok {
			return nil, errors.New("invalid_argument")
		}
	}
	return fields, nil
}
func (d *Directory) registerFiles() {
	definitions := []Definition{
		{Descriptor{OperationID: "files.conflicts.list", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileConflictPageRequest
			if _, err := decodeFileArgs(input, &args); err != nil {
				return nil, err
			}
			return fileSession(ctx).FileConflicts(ctx, args)
		}},
		{Descriptor{OperationID: "files.conflicts.versions", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileConflictVersionRequest
			if _, err := decodeFileArgs(input, &args, "fileId", "fingerprint"); err != nil {
				return nil, err
			}
			return fileSession(ctx).FileConflictVersions(ctx, args)
		}},
		{Descriptor{OperationID: "files.conflicts.read", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileConflictReadRequest
			if _, err := decodeFileArgs(input, &args, "fileId", "fingerprint"); err != nil {
				return nil, err
			}
			return fileSession(ctx).ReadFileConflict(ctx, args)
		}},
		{Descriptor{OperationID: "files.conflicts.resolve", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileResolutionRequest
			if _, err := decodeFileArgs(input, &args, "requestId", "conflictFingerprint", "fileId", "transactionId"); err != nil {
				return nil, err
			}
			result, err := fileSession(ctx).ResolveFileConflict(ctx, args)
			if result.Status == "confirmed" {
				result.Status = "committed"
			}
			return FileEffect{map[string]any{"status": result.Status, "requestId": result.RequestID, "selection": result.Selection, "published": result.Published}, err == nil}, err
		}},
		{Descriptor{OperationID: "files.conflicts.outcome", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileResolutionRequest
			if _, err := decodeFileArgs(input, &args, "requestId", "conflictFingerprint", "fileId", "transactionId"); err != nil {
				return nil, err
			}
			result, err := fileSession(ctx).FileConflictOutcome(ctx, args)
			if result.Status == "confirmed" {
				result.Status = "committed"
			}
			return result, err
		}},
		{Descriptor{OperationID: "files.lookup", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Path        string `json:"path"`
				LogicalOnly bool   `json:"logicalOnly,omitempty"`
			}
			if _, err := decodeFileArgs(input, &args, "path"); err != nil {
				return nil, err
			}
			if args.LogicalOnly {
				return fileSession(ctx).LookupLogicalFile(ctx, args.Path)
			}
			return fileSession(ctx).LookupFile(ctx, args.Path)
		}},
		{Descriptor{OperationID: "files.index.rebuild", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileIndexRequest
			if _, err := decodeFileArgs(input, &args); err != nil {
				return nil, err
			}
			return fileSession(ctx).RebuildFileTextIndex(ctx, args)
		}},
		{Descriptor{OperationID: "files.search", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileSearchRequest
			fields, err := decodeFileArgs(input, &args, "query")
			if err != nil {
				return nil, err
			}
			if _, present := fields["limit"]; present && args.Limit == 0 {
				return nil, errors.New("invalid_argument")
			}
			return fileSession(ctx).SearchFiles(ctx, args)
		}},
		{Descriptor{OperationID: "files.candidate.capture", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileCandidateRequest
			if _, err := decodeFileArgs(input, &args, "fileId", "requestId"); err != nil {
				return nil, err
			}
			return fileSession(ctx).CaptureFileCandidate(ctx, args)
		}},
		{Descriptor{OperationID: "files.materialize", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileMaterializeRequest
			if _, err := decodeFileArgs(input, &args, "fileId", "revision"); err != nil {
				return nil, err
			}
			return fileSession(ctx).MaterializeFile(ctx, args)
		}},

		{Descriptor{OperationID: "files.edit.prepare", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileTextEditRequest
			fields, err := decodeFileArgs(input, &args, "fileId", "requestId", "expectedRevision", "edits")
			if err != nil {
				return nil, err
			}
			var edits []json.RawMessage
			if json.Unmarshal(fields["edits"], &edits) != nil || len(edits) < 1 || len(edits) > 8 {
				return nil, errors.New("invalid_argument")
			}
			for _, item := range edits {
				var edit storage.FileTextEdit
				if _, err := decodeFileArgs(item, &edit, "start", "end", "text"); err != nil {
					return nil, err
				}
			}
			return fileSession(ctx).PrepareTextFileEdits(ctx, args)
		}},

		{Descriptor{OperationID: "files.upload.begin", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileBeginRequest
			if _, err := decodeFileArgs(input, &args, "fileId", "requestId", "expectedRevision", "totalBytes"); err != nil {
				return nil, err
			}
			return fileSession(ctx).BeginFileWrite(ctx, args)
		}},
		{Descriptor{OperationID: "files.upload.append", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileAppendRequest
			if _, err := decodeFileArgs(input, &args, "requestId", "revision", "offset"); err != nil {
				return nil, err
			}
			return fileSession(ctx).AppendFileWrite(ctx, args)
		}},
		{Descriptor{OperationID: "files.upload.state", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				RequestID string `json:"requestId"`
			}
			if _, err := decodeFileArgs(input, &args, "requestId"); err != nil {
				return nil, err
			}
			return fileSession(ctx).FileWriteState(ctx, args.RequestID)
		}},
		{Descriptor{OperationID: "files.upload.read", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileInputReadRequest
			fields, err := decodeFileArgs(input, &args, "requestId")
			if err != nil {
				return nil, err
			}
			if _, present := fields["encoding"]; present && args.Encoding == "" {
				return nil, errors.New("invalid_argument")
			}
			return fileSession(ctx).ReadFileWriteChunk(ctx, args)
		}},
		{Descriptor{OperationID: "files.upload.commit", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileCommitRequest
			if _, err := decodeFileArgs(input, &args, "requestId", "revision"); err != nil {
				return nil, err
			}
			outcome, changed, err := fileSession(ctx).CommitFileWrite(ctx, args)
			return FileEffect{outcome, changed}, err
		}},
		{Descriptor{OperationID: "files.upload.discard", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileUploadDiscardRequest
			if _, err := decodeFileArgs(input, &args, "requestId", "fileId", "revision"); err != nil {
				return nil, err
			}
			return nil, fileSession(ctx).DiscardFileUpload(ctx, args)
		}},

		{Descriptor{OperationID: "files.list", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileListRequest
			fields, err := decodeFileArgs(input, &args)
			if err != nil {
				return nil, err
			}
			if _, present := fields["limit"]; present && args.Limit == 0 {
				return nil, errors.New("invalid_argument")
			}
			return fileSession(ctx).ListFiles(ctx, args)
		}},
		{Descriptor{OperationID: "files.recent", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.RecentFileRequest
			if _, err := decodeFileArgs(input, &args, "pathPrefix", "fileExtension", "limit"); err != nil {
				return nil, err
			}
			return fileSession(ctx).RecentFiles(ctx, args)
		}},
		{Descriptor{OperationID: "files.index.filtered", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FilteredFileRequest
			if _, err := decodeFileArgs(input, &args, "pathPrefix", "fileExtension", "limit", "filter"); err != nil {
				return nil, err
			}
			return fileSession(ctx).FilteredFileDisplays(ctx, args)
		}},
		{Descriptor{OperationID: "files.index.branch", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileBranchRequest
			if _, err := decodeFileArgs(input, &args, "parentId", "fileExtension", "mime", "limit"); err != nil {
				return nil, err
			}
			return fileSession(ctx).FileBranch(ctx, args)
		}},
		{Descriptor{OperationID: "files.index.references", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileReferenceRequest
			if _, err := decodeFileArgs(input, &args, "pathPrefix", "referenceMime", "fileExtension", "fileMime", "sortBy", "sortOrder"); err != nil {
				return nil, err
			}
			return fileSession(ctx).FileReferenceSummaries(ctx, args)
		}},
		{Descriptor{OperationID: "files.index.summaries", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				FileIDs []string `json:"fileIds"`
			}
			if _, err := decodeFileArgs(input, &args, "fileIds"); err != nil {
				return nil, err
			}
			return fileSession(ctx).FileSummaries(ctx, args.FileIDs)
		}},
		{Descriptor{OperationID: "files.index.displays", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Items []storage.FileDisplayUpdate `json:"items"`
			}
			if _, err := decodeFileArgs(input, &args, "items"); err != nil {
				return nil, err
			}
			return nil, fileSession(ctx).CacheFileDisplays(ctx, args.Items)
		}},
		{Descriptor{OperationID: "files.read", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileReadRequest
			fields, err := decodeFileArgs(input, &args, "fileId")
			if err != nil {
				return nil, err
			}
			if _, present := fields["encoding"]; present && args.Encoding == "" {
				return nil, errors.New("invalid_argument")
			}
			return fileSession(ctx).ReadFile(ctx, args)
		}},
		{Descriptor{OperationID: "files.read.chunk", DomainOperationKey: "read"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileChunkRequest
			fields, err := decodeFileArgs(input, &args, "fileId")
			if err != nil {
				return nil, err
			}
			if _, present := fields["encoding"]; present && args.Encoding == "" {
				return nil, errors.New("invalid_argument")
			}
			return fileSession(ctx).ReadFileChunk(ctx, args)
		}},
		{Descriptor{OperationID: "files.write", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileWriteRequest
			if _, err := decodeFileArgs(input, &args, "fileId", "requestId", "expectedRevision"); err != nil {
				return nil, err
			}
			outcome, changed, err := fileSession(ctx).WriteFile(ctx, args)
			return FileEffect{outcome, changed}, err
		}},
		{Descriptor{OperationID: "files.delete", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileMutationRequest
			if _, err := decodeFileArgs(input, &args, "fileId", "requestId", "expectedRevision"); err != nil {
				return nil, err
			}
			outcome, changed, err := fileSession(ctx).MutateFile(ctx, args, true)
			return FileEffect{outcome, changed}, err
		}},
		{Descriptor{OperationID: "files.restore", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileMutationRequest
			if _, err := decodeFileArgs(input, &args, "fileId", "requestId", "expectedRevision"); err != nil {
				return nil, err
			}
			outcome, changed, err := fileSession(ctx).MutateFile(ctx, args, false)
			return FileEffect{outcome, changed}, err
		}},
		{Descriptor{OperationID: "files.pending", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			if string(input) != "null" {
				return nil, errors.New("invalid_argument")
			}
			return fileSession(ctx).PendingFileWrites(ctx)
		}},
		{Descriptor{OperationID: "files.reconcile", DomainOperationKey: "write", Description: "Reconcile an original file write without resending it. Only obsolete requests with no admitted input are durably fenced as superseded; retained input remains unknown and is preserved.", InputSchema: json.RawMessage(`{"type":"object","properties":{"fileId":{"type":"string","format":"uuid"},"requestId":{"type":"string","format":"uuid"},"expectedRevision":{"type":"integer","minimum":0}},"required":["fileId","requestId","expectedRevision"],"additionalProperties":false}`), OutputSchema: json.RawMessage(`{"type":"object","properties":{"status":{"type":"string","enum":["unknown","committed","superseded"]}},"required":["status"]}`)}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args storage.FileMutationRequest
			fields, err := decodeFileArgs(input, &args, "fileId", "requestId", "expectedRevision")
			if err != nil {
				return nil, err
			}
			if len(fields) != 3 {
				return nil, errors.New("invalid_argument")
			}
			return fileSession(ctx).ReconcileFileWrite(ctx, args)
		}},
		{Descriptor{OperationID: "files.outcome", DomainOperationKey: "write"}, func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				RequestID string `json:"requestId"`
			}
			if _, err := decodeFileArgs(input, &args, "requestId"); err != nil {
				return nil, err
			}
			return fileSession(ctx).FileWriteOutcome(ctx, args.RequestID)
		}},
	}
	if _, err := d.Register(definitions, nil); err != nil {
		panic(err)
	}
}
