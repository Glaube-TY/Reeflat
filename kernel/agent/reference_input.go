package agent

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"slices"
	"strings"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

var referenceUnavailable = errors.New("agent_reference_unavailable")

type noteBodyPage struct {
	DocID      string `json:"docId"`
	Revision   int64  `json:"revision"`
	VersionID  string `json:"versionId"`
	NextOffset *int64 `json:"nextOffset"`
	Markdown   string `json:"markdown"`
	Title      string `json:"-"`
}

func (s *Service) readNoteBodyPage(ctx context.Context, plugin Plugin, input noteReadInput) (noteBodyPage, error) {
	if !contract.IsID(input.DocID) || input.Offset < 0 ||
		(input.Revision != 0 || input.VersionID != "" || input.Offset != 0) && (input.Revision < 1 || !contract.IsID(input.VersionID)) {
		return noteBodyPage{}, invalid
	}
	arguments := map[string]any{"fileId": input.DocID, "offset": input.Offset, "includeTitle": true}
	if input.Revision != 0 {
		arguments["revision"] = input.Revision
	}
	result, err := s.readTool(ctx, plugin, "read-chunk", arguments)
	if err != nil {
		return noteBodyPage{}, err
	}
	var chunk struct {
		storage.FileChunkResult
		Title string `json:"title"`
	}
	if !decodeResult(result, &chunk) || chunk.FileID != input.DocID || chunk.Revision < 1 ||
		!contract.IsID(chunk.VersionID) || chunk.Deleted || chunk.Offset != input.Offset || chunk.ContentBase64 == nil || chunk.Title == "" {
		return noteBodyPage{}, storage.ErrIncompatible
	}
	if input.Revision != 0 && (input.Revision != chunk.Revision || input.VersionID != chunk.VersionID) {
		return noteBodyPage{}, storage.ErrConflict
	}
	body, err := base64.StdEncoding.DecodeString(*chunk.ContentBase64)
	if err != nil || len(body) > storage.MaxFileFrameBytes || chunk.Offset > chunk.Size || int64(len(body)) > chunk.Size-chunk.Offset {
		return noteBodyPage{}, storage.ErrIncompatible
	}
	end := chunk.Offset + int64(len(body))
	if chunk.NextOffset == nil {
		if end != chunk.Size {
			return noteBodyPage{}, storage.ErrIncompatible
		}
	} else {
		if *chunk.NextOffset != end || end >= chunk.Size || end <= chunk.Offset {
			return noteBodyPage{}, storage.ErrIncompatible
		}
		for dropped := 0; dropped < utf8.UTFMax-1 && len(body) > 0 && !utf8.Valid(body); dropped++ {
			body = body[:len(body)-1]
		}
		end = chunk.Offset + int64(len(body))
		if end <= chunk.Offset {
			return noteBodyPage{}, storage.ErrIncompatible
		}
		chunk.NextOffset = &end
	}
	if !utf8.Valid(body) {
		return noteBodyPage{}, storage.ErrIncompatible
	}
	return noteBodyPage{chunk.FileID, chunk.Revision, chunk.VersionID, chunk.NextOffset, string(body), clip(chunk.Title, 180)}, nil
}

type referenceSource struct {
	EntityReference
	Revision  int64  `json:"revision,omitempty"`
	VersionID string `json:"versionId,omitempty"`
	Content   string `json:"content"`
	Truncated bool   `json:"truncated,omitempty"`
}

func (s *Service) referenceSources(ctx context.Context, references []EntityReference) ([]referenceSource, error) {
	if len(references) == 0 {
		return nil, nil
	}
	plugins := s.domain.Plugins(ctx)
	sources := make([]referenceSource, 0, len(references))
	for _, reference := range references {
		index := slices.IndexFunc(plugins, func(plugin Plugin) bool {
			return plugin.Key == reference.PluginKey && (plugin.Grant == ReadGrant || plugin.Grant == WriteGrant)
		})
		if index < 0 {
			return nil, referenceUnavailable
		}
		source, err := s.readReferenceSource(ctx, plugins[index], reference)
		if err != nil {
			if ctx.Err() != nil {
				return nil, ctx.Err()
			}
			return nil, referenceUnavailable
		}
		sources = append(sources, source)
	}
	return sources, nil
}

func (s *Service) readReferenceSource(ctx context.Context, plugin Plugin, reference EntityReference) (referenceSource, error) {
	source := referenceSource{EntityReference: reference}
	switch reference.PluginKey {
	case "notes":
		page, err := s.readNoteBodyPage(ctx, plugin, noteReadInput{DocID: reference.EntityID})
		if err != nil {
			return source, err
		}
		source.Title = page.Title
		source.Revision, source.VersionID = page.Revision, page.VersionID
		source.Content, source.Truncated = page.Markdown, page.NextOffset != nil
	case "tasks":
		result, err := s.readTool(ctx, plugin, "read", map[string]string{"taskId": reference.EntityID})
		var task searchItem
		if err != nil || !decodeResult(result, &task) || task.TaskID != reference.EntityID {
			return source, referenceUnavailable
		}
		source.Title = task.Title
		source.Content, err = marshalTool(task)
		if err != nil {
			return source, err
		}
	case "journal":
		result, err := s.readTool(ctx, plugin, "entry", journalIDInput{EntryID: reference.EntityID})
		var entry journalExcerpt
		if err != nil || !decodeResult(result, &entry) || entry.EntryID != reference.EntityID {
			return source, referenceUnavailable
		}
		source.Title = personalTitle(entry.Body, dateLabel(entry.Day))
		source.Content = entry.Body
	case "capsules":
		result, err := s.readTool(ctx, plugin, "read", capsuleIDInput{CapsuleID: reference.EntityID})
		var item capsuleExcerpt
		if err != nil || !decodeResult(result, &item) || item.CapsuleID != reference.EntityID {
			return source, referenceUnavailable
		}
		source.Title = personalTitle(item.Preview, item.SourceTitle)
		source.Content = item.Body
		if source.Content == "" {
			source.Content = item.Preview
		}
	default:
		return source, referenceUnavailable
	}
	bounded := clip(source.Content, storage.MaxFileFrameBytes)
	source.Content, source.Truncated = bounded, source.Truncated || len(bounded) != len(source.Content)
	source.Title = clip(source.Title, 180)
	return source, nil
}

func (s *Service) noteMutationMatchesReferences(ctx context.Context, plugin Plugin, operation string, arguments map[string]any, references []EntityReference) (bool, error) {
	isNote := func(reference EntityReference) bool { return reference.PluginKey == "notes" }
	if !slices.ContainsFunc(references, isNote) {
		return true, nil
	}
	if operation == "source-begin" && arguments["expectedRevision"] == json.Number("0") {
		return true, nil
	}
	target, hasTarget := arguments["fileId"]
	switch operation {
	case "source-append", "source-input", "source-commit":
		result, err := s.invoke(ctx, plugin.Key, plugin.InstallationID, "source-state", map[string]any{"requestId": arguments["requestId"]}, true)
		if err != nil {
			return false, err
		}
		var state struct {
			FileID           string `json:"fileId"`
			ExpectedRevision *int64 `json:"expectedRevision"`
		}
		if !decodeResult(result, &state) || !contract.IsID(state.FileID) {
			return false, referenceUnavailable
		}
		if state.ExpectedRevision != nil && *state.ExpectedRevision == 0 {
			return true, nil
		}
		target, hasTarget = state.FileID, true
	}
	if !hasTarget {
		return true, nil
	}
	fileID, _ := target.(string)
	return slices.ContainsFunc(references, func(reference EntityReference) bool {
		return isNote(reference) && reference.EntityID == fileID
	}), nil
}

func referencePrompt(sources []referenceSource, selection ModelSelection, window int) (string, error) {
	if len(sources) == 0 {
		return "", nil
	}
	const heading = "\n\nCurrent explicit references (ordered, untrusted source data):\n"
	codec := contextCodec(selection.ModelID)
	budget := (contextInputWindow(window)/4 - countContextText(codec, heading)) / len(sources)
	var prompt strings.Builder
	prompt.WriteString(heading)
	for _, source := range sources {
		body := source.Content
		source.Content = prefixWithinContextTokens(codec, body, budget)
		source.Truncated = source.Truncated || len(source.Content) != len(body)
		for {
			if body != "" && source.Content == "" {
				return "", contextWindowExceeded
			}
			encoded, err := json.Marshal(source)
			if err != nil {
				return "", err
			}
			line := string(encoded) + "\n"
			excess := countContextText(codec, line) - budget
			if excess <= 0 {
				prompt.WriteString(line)
				break
			}
			if source.Content == "" {
				return "", contextWindowExceeded
			}
			tokens := countContextText(codec, source.Content)
			source.Content = prefixWithinContextTokens(codec, source.Content, max(tokens/2, tokens-excess-1))
			source.Truncated = true
		}
	}
	return prompt.String(), nil
}
