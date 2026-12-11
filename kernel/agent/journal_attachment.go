package agent

import (
	"context"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"regexp"
	"slices"
	"strings"
	"time"
	"unicode/utf16"

	"github.com/cloudwego/eino/components/tool"
	toolutils "github.com/cloudwego/eino/components/tool/utils"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

const (
	journalAttachmentToolName   = "journal_attach"
	journalAttachmentActionKind = "journal-attachment"
	journalBodyLimit            = 64 * 1024
)

type journalAttachmentInput struct {
	EntryID        string `json:"entryId,omitempty"`
	Day            string `json:"day,omitempty"`
	AttachmentName string `json:"attachmentName,omitempty"`
}

type journalAttachmentTarget struct {
	EntryID         string `json:"entryId"`
	Revision        int64  `json:"revision"`
	VersionID       string `json:"versionId"`
	AttachmentID    string `json:"attachmentId"`
	MessagePosition int    `json:"messagePosition"`
}

type journalEntryPage struct {
	journalExcerpt
	Revision   int64  `json:"revision"`
	VersionID  string `json:"versionId"`
	NextOffset *int64 `json:"nextOffset"`
	Text       string `json:"text"`
}

func (s *Service) journalAttachmentTool(current *run, request RunRequest, plugin Plugin, secret string) (tool.InvokableTool, error) {
	return toolutils.InferTool(journalAttachmentToolName, "Attach a file supplied in the current user message to an existing journal entry. Use this for journal attachments. Pass the selected entryId, or day as YYYY-MM-DD (defaults to today). If there is exactly one journal mention, omit entryId and day to use it. Omit attachmentName if there is one file. Ask the user to select when the result needs a choice. Reeflat manages file bytes, upload IDs and versions after approval.", func(ctx context.Context, input journalAttachmentInput) (string, error) {
		names := make([]string, 0, len(request.Attachments))
		var selected ChatAttachment
		matches := 0
		for _, attachment := range request.Attachments {
			names = append(names, attachment.Name)
			if input.AttachmentName == attachment.Name || input.AttachmentName == "" && len(request.Attachments) == 1 {
				selected = attachment
				matches++
			}
		}
		if matches != 1 {
			return marshalTool(map[string]any{"status": "selection_required", "field": "attachmentName", "choices": names})
		}
		entryID, choices, more, err := s.journalAttachmentEntry(ctx, request, plugin, input)
		if err != nil {
			return readFailure(err)
		}
		if entryID == "" {
			return marshalTool(map[string]any{"status": "selection_required", "field": "entryId", "choices": choices, "more": more})
		}
		result, err := s.readTool(ctx, plugin, "entry", journalIDInput{EntryID: entryID})
		if err != nil {
			return readFailure(err)
		}
		var entry journalEntryPage
		if !decodeResult(result, &entry) || entry.EntryID != entryID || entry.Revision < 1 || !contract.IsID(entry.VersionID) {
			return readFailure(storage.ErrNotFound)
		}
		arguments, err := writeArguments(map[string]any{
			"entryId": entryID, "revision": entry.Revision, "versionId": entry.VersionID,
			"attachmentId": selected.ID, "messagePosition": current.userMessagePosition,
		}, secret, 1024)
		if err != nil {
			return readFailure(err)
		}
		day := dateLabel(entry.Day)
		redactor := replyRedactor{secret: secret}
		title := redactor.feed(personalTitle(entry.Body, day), true)
		redactor = replyRedactor{secret: secret}
		action := Action{
			ProposedTask: ProposedTask{Title: title, PlanDay: day}, Kind: journalAttachmentActionKind,
			PluginKey: plugin.Key, PluginName: plugin.Name, InstallationID: plugin.InstallationID,
			PackageDigest: plugin.PackageDigest, Safety: contract.AgentRoutine,
			Operation: "save-entry", Outcome: "entry-outcome", Arguments: arguments,
			Allocate: []string{"assetId", "metadataId", "uploadRequestId", "metadataRequestId", "transferId"},
			Preview:  redactor.feed(selected.Name, true),
		}
		return s.submitActions(ctx, current, []Action{action}, journalAttachmentToolName)
	})
}

func (s *Service) journalAttachmentEntry(ctx context.Context, request RunRequest, plugin Plugin, input journalAttachmentInput) (string, []EntityReference, bool, error) {
	var references []EntityReference
	for _, reference := range request.Context {
		if reference.PluginKey == "journal" {
			references = append(references, reference)
		}
	}
	if input.EntryID != "" {
		if input.Day != "" || !contract.IsID(input.EntryID) ||
			len(references) != 0 && !slices.ContainsFunc(references, func(reference EntityReference) bool { return reference.EntityID == input.EntryID }) {
			return "", nil, false, invalid
		}
		return input.EntryID, nil, false, nil
	}
	if len(references) != 0 {
		if input.Day == "" && len(references) == 1 {
			return references[0].EntityID, nil, false, nil
		}
		return "", references, false, nil
	}
	day := requestTime(request)
	if input.Day != "" {
		var err error
		day, err = time.Parse(time.DateOnly, input.Day)
		if err != nil || day.Year() < 1 {
			return "", nil, false, invalid
		}
	}
	parameters := map[string]any{"day": dateNumber(day)}
	for pageNumber := 0; pageNumber < 4; pageNumber++ {
		result, err := s.readTool(ctx, plugin, "entries", parameters)
		if err != nil {
			return "", nil, false, err
		}
		var page struct {
			Items      []journalExcerpt `json:"items"`
			NextCursor string           `json:"nextCursor"`
		}
		if !decodeResult(result, &page) {
			return "", nil, false, storage.ErrIncompatible
		}
		references = append(references, journalReferences(page.Items)...)
		if len(references) > 1 {
			return "", references, page.NextCursor != "", nil
		}
		if page.NextCursor == "" {
			if len(references) == 1 {
				return references[0].EntityID, nil, false, nil
			}
			return "", nil, false, storage.ErrNotFound
		}
		parameters["cursor"] = page.NextCursor
	}
	return "", references, true, nil
}

func (s *Service) applyJournalAttachment(ctx context.Context, plan Confirmation, action Action) (any, error) {
	var approved journalAttachmentTarget
	if contract.Decode(action.Arguments, &approved) != nil || approved.MessagePosition < 0 {
		return nil, storage.ErrIncompatible
	}
	message, found, err := readRecord[Message](ctx, s, messageKey(plan.SessionID, approved.MessagePosition))
	if err != nil {
		return nil, err
	}
	if !found || message.Role != "user" || message.RunID != plan.RunID || len(message.Attachments) != len(message.AttachmentContents) {
		return nil, storage.ErrNotFound
	}
	position := slices.IndexFunc(message.Attachments, func(attachment ChatAttachment) bool { return attachment.ID == approved.AttachmentID })
	if position < 0 {
		return nil, storage.ErrNotFound
	}
	file, contents := message.Attachments[position], message.AttachmentContents[position]
	if !file.valid() || !file.validContents(contents) {
		return nil, invalid
	}
	entry, err := s.journalEntryForAttachment(ctx, action, approved)
	if err != nil {
		return nil, err
	}
	if len(entry.Body)+2*len(file.Name)+110 > journalBodyLimit {
		return nil, storage.ErrBodyTooLarge
	}
	asset, err := s.publishJournalAttachment(ctx, action, file, contents)
	if err != nil {
		return nil, err
	}
	caption := strings.NewReplacer("\\", "\\\\", "[", "\\[", "]", "\\]").Replace(file.Name)
	reference := "[" + caption + "](attachments/" + asset.ID + "." + asset.Extension + " \"rf-asset:" + asset.ID + "\")"
	if strings.HasPrefix(asset.MIME, "image/") {
		reference = "!" + reference
	}
	body := entry.Body + "\n\n" + reference + "\n"
	input := map[string]any{
		"entryId": entry.EntryID, "requestId": action.RequestID, "revision": entry.Revision, "versionId": entry.VersionID,
		"day": entry.Day, "minutes": entry.Minutes, "mood": entry.Mood, "body": body,
	}
	if len(body) > 1800 {
		transferID := action.Allocated["transferId"]
		offset := 0
		for text := []rune(body); len(text) > 0; {
			end := min(len(text), 1200)
			frame := text[:end]
			result, err := s.invoke(ctx, action.PluginKey, action.InstallationID, "input-frame", map[string]any{"transferId": transferID, "offset": offset, "text": string(frame)}, true)
			if err != nil {
				return nil, err
			}
			var next int
			if !decodeResult(result, &next) || next != offset+len(utf16.Encode(frame)) {
				return nil, storage.ErrUnknown
			}
			text, offset = text[end:], next
		}
		input["body"], input["transferId"] = "", transferID
	}
	return s.invoke(ctx, action.PluginKey, action.InstallationID, action.Operation, input, true)
}

func (s *Service) journalEntryForAttachment(ctx context.Context, action Action, approved journalAttachmentTarget) (journalEntryPage, error) {
	result, err := s.invoke(ctx, action.PluginKey, action.InstallationID, "entry", journalIDInput{EntryID: approved.EntryID}, false)
	if err != nil {
		return journalEntryPage{}, err
	}
	var entry journalEntryPage
	if !decodeResult(result, &entry) || entry.EntryID != approved.EntryID || entry.VersionID != approved.VersionID || entry.Revision != approved.Revision {
		return journalEntryPage{}, storage.ErrConflict
	}
	var body strings.Builder
	body.WriteString(entry.Body)
	for next := entry.NextOffset; next != nil; {
		result, err := s.invoke(ctx, action.PluginKey, action.InstallationID, "entry", map[string]any{"entryId": entry.EntryID, "revision": entry.Revision, "offset": *next}, false)
		if err != nil {
			return journalEntryPage{}, err
		}
		var page journalEntryPage
		if !decodeResult(result, &page) || page.VersionID != entry.VersionID || page.Text == "" ||
			len(page.Text)+body.Len() > journalBodyLimit || page.NextOffset != nil && *page.NextOffset <= *next {
			return journalEntryPage{}, storage.ErrIncompatible
		}
		body.WriteString(page.Text)
		next = page.NextOffset
	}
	entry.Body = body.String()
	return entry, nil
}

type journalAttachmentAsset struct {
	ID        string `json:"assetId"`
	Extension string `json:"extension"`
	MIME      string `json:"mime"`
	Size      int    `json:"size"`
	Hash      string `json:"hash"`
	Revision  int64  `json:"revision"`
}

type journalUploadProgress struct {
	FileID        string `json:"fileId"`
	RequestID     string `json:"requestId"`
	Revision      int64  `json:"revision"`
	TotalBytes    int    `json:"totalBytes"`
	ReceivedBytes int    `json:"receivedBytes"`
	Status        string `json:"status"`
	Ready         bool   `json:"ready"`
}

var journalAssetExtension = regexp.MustCompile(`^[a-z0-9]{1,16}$`)

func (s *Service) publishJournalAttachment(ctx context.Context, action Action, file ChatAttachment, contents []byte) (journalAttachmentAsset, error) {
	extension := map[string]string{"image/png": "png", "image/jpeg": "jpg", "image/gif": "gif", "text/plain": "txt", "text/markdown": "md"}[file.MIME]
	digest := sha256.Sum256(contents)
	hash := hex.EncodeToString(digest[:])
	assetID, requestID := action.Allocated["assetId"], action.Allocated["uploadRequestId"]
	call := func(operation string, input map[string]any) (any, error) {
		uploadContext := context.WithValue(ctx, invocationRequestKey{}, requestID)
		return s.invoke(uploadContext, action.PluginKey, action.InstallationID, operation, input, true)
	}
	result, err := call("asset-begin", map[string]any{
		"assetId": assetID, "metadataId": action.Allocated["metadataId"], "requestId": requestID,
		"metadataRequestId": action.Allocated["metadataRequestId"], "hash": hash, "name": file.Name,
		"extension": extension, "totalBytes": file.Size,
	})
	if err != nil {
		return journalAttachmentAsset{}, err
	}
	var receipt struct {
		Asset  journalAttachmentAsset `json:"asset"`
		Status string                 `json:"status"`
	}
	if !decodeResult(result, &receipt) || !contract.IsID(receipt.Asset.ID) || receipt.Asset.Hash != hash ||
		receipt.Asset.Size != file.Size || !journalAssetExtension.MatchString(receipt.Asset.Extension) {
		return journalAttachmentAsset{}, storage.ErrUnknown
	}
	if receipt.Status == "reused" && receipt.Asset.Revision > 0 {
		return receipt.Asset, nil
	}
	if receipt.Status != "uploading" || receipt.Asset.ID != assetID {
		return journalAttachmentAsset{}, storage.ErrConflict
	}
	parameters := map[string]any{"assetId": assetID, "requestId": requestID, "hash": hash}
	result, err = call("asset-state", parameters)
	if err != nil {
		return journalAttachmentAsset{}, err
	}
	validProgress := func(progress journalUploadProgress) bool {
		return progress.FileID == assetID && progress.RequestID == requestID && progress.Revision >= 0 &&
			progress.Status == "uploading" && progress.TotalBytes == len(contents) &&
			progress.ReceivedBytes >= 0 && progress.ReceivedBytes <= len(contents) &&
			progress.Ready == (progress.ReceivedBytes == len(contents))
	}
	var progress journalUploadProgress
	if !decodeResult(result, &progress) || !validProgress(progress) {
		return journalAttachmentAsset{}, storage.ErrUnknown
	}
	for !progress.Ready {
		offset := progress.ReceivedBytes
		end := min(len(contents), offset+attachmentChunkLimit)
		result, err = call("asset-append", map[string]any{
			"assetId": assetID, "requestId": requestID, "hash": hash, "revision": progress.Revision,
			"offset": offset, "contentBase64": base64.StdEncoding.EncodeToString(contents[offset:end]),
		})
		if err != nil {
			return journalAttachmentAsset{}, err
		}
		var next journalUploadProgress
		if !decodeResult(result, &next) || !validProgress(next) || next.ReceivedBytes != end || next.Revision != progress.Revision+1 {
			return journalAttachmentAsset{}, storage.ErrUnknown
		}
		progress = next
	}
	parameters["revision"] = progress.Revision
	result, err = call("asset-commit", parameters)
	if err != nil {
		return journalAttachmentAsset{}, err
	}
	if !decodeResult(result, &receipt) || receipt.Status != "ready" || receipt.Asset.ID != assetID ||
		receipt.Asset.Hash != hash || receipt.Asset.Size != file.Size || receipt.Asset.Revision < 1 ||
		!journalAssetExtension.MatchString(receipt.Asset.Extension) {
		return journalAttachmentAsset{}, storage.ErrUnknown
	}
	return receipt.Asset, nil
}
