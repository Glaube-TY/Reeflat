package agent

import (
	"bytes"
	"context"
	"encoding/base64"
	"image"
	_ "image/gif"
	_ "image/jpeg"
	_ "image/png"
	"slices"
	"strconv"
	"strings"
	"unicode"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/cloudwego/eino/adk"
	"github.com/cloudwego/eino/components/model"
	"github.com/cloudwego/eino/schema"
)

const (
	attachmentCountLimit = 3
	attachmentByteLimit  = 128 * 1024
	attachmentTextLimit  = 32 * 1024
	attachmentChunkLimit = 8 * 1024
	attachmentTextInput  = 8000
	attachmentImageSize  = 4096
)

type ChatAttachment struct {
	ID   string `json:"id"`
	Name string `json:"name"`
	MIME string `json:"mime"`
	Size int    `json:"size"`
}

type DraftAttachmentChunk struct {
	SessionID     string         `json:"sessionId"`
	Revision      int64          `json:"revision"`
	Attachment    ChatAttachment `json:"attachment"`
	Offset        int            `json:"offset"`
	ContentBase64 string         `json:"contentBase64"`
}

type DraftAttachmentProgress struct {
	NextOffset int                `json:"nextOffset"`
	Draft      *ConversationDraft `json:"draft,omitempty"`
}

type draftAttachmentUpload struct {
	Attachment ChatAttachment `json:"attachment"`
	Revision   int64          `json:"revision"`
	Contents   []byte         `json:"contents"`
}

func draftUploadKey(sessionID string) string {
	return "draft-upload:" + sessionID
}

func (attachment ChatAttachment) valid() bool {
	name := attachment.Name
	if !contract.IsID(attachment.ID) || !utf8.ValidString(name) || name == "" || name != strings.TrimSpace(name) ||
		name == "." || name == ".." || len(name) > 120 || strings.ContainsAny(name, `/\:`) ||
		strings.IndexFunc(name, unicode.IsControl) >= 0 || attachment.Size <= 0 {
		return false
	}
	switch attachment.MIME {
	case "text/plain", "text/markdown":
		return attachment.Size <= attachmentTextLimit
	case "image/png", "image/jpeg", "image/gif":
		return attachment.Size <= attachmentByteLimit
	}
	return false
}

func validAttachments(attachments []ChatAttachment) bool {
	if len(attachments) > attachmentCountLimit {
		return false
	}
	size := 0
	for index, attachment := range attachments {
		if !attachment.valid() || slices.ContainsFunc(attachments[:index], func(previous ChatAttachment) bool {
			return previous.ID == attachment.ID
		}) {
			return false
		}
		size += attachment.Size
	}
	return size <= attachmentByteLimit
}

func (attachment ChatAttachment) validContents(contents []byte) bool {
	if len(contents) != attachment.Size {
		return false
	}
	switch attachment.MIME {
	case "text/plain", "text/markdown":
		return utf8.Valid(contents) && !slices.ContainsFunc(contents, func(character byte) bool {
			return character < 32 && character != '\t' && character != '\r' && character != '\n' || character == 127
		})
	case "image/png", "image/jpeg", "image/gif":
		config, format, err := image.DecodeConfig(bytes.NewReader(contents))
		if err != nil || "image/"+format != attachment.MIME || config.Width < 1 || config.Height < 1 ||
			config.Width > attachmentImageSize || config.Height > attachmentImageSize {
			return false
		}
		_, _, err = image.Decode(bytes.NewReader(contents))
		return err == nil
	}
	return false
}

func (s *Service) AttachDraft(ctx context.Context, request DraftAttachmentChunk) (DraftAttachmentProgress, error) {
	attachment := request.Attachment
	if request.Revision < 0 || !attachment.valid() || request.Offset < 0 || request.Offset >= attachment.Size ||
		len(request.ContentBase64) > base64.StdEncoding.EncodedLen(attachmentChunkLimit) {
		return DraftAttachmentProgress{}, invalid
	}
	chunk, err := base64.StdEncoding.Strict().DecodeString(request.ContentBase64)
	if err != nil || len(chunk) == 0 || len(chunk) > attachmentChunkLimit || len(chunk) > attachment.Size-request.Offset ||
		len(request.ContentBase64) != base64.StdEncoding.EncodedLen(len(chunk)) {
		return DraftAttachmentProgress{}, invalid
	}
	end := request.Offset + len(chunk)
	s.mutex.Lock()
	defer s.mutex.Unlock()
	current, err := s.readDraft(ctx, request.SessionID)
	if err != nil {
		return DraftAttachmentProgress{}, err
	}
	for index, existing := range current.Attachments {
		if existing.ID == attachment.ID {
			if existing == attachment && len(current.AttachmentContents[index]) == attachment.Size &&
				bytes.Equal(current.AttachmentContents[index][request.Offset:end], chunk) {
				return DraftAttachmentProgress{NextOffset: attachment.Size, Draft: &current.ConversationDraft}, nil
			}
			return DraftAttachmentProgress{}, storage.ErrConflict
		}
	}
	if request.Revision != current.Revision {
		return DraftAttachmentProgress{}, storage.ErrConflict
	}
	nextAttachments := append(slices.Clone(current.Attachments), attachment)
	if !validAttachments(nextAttachments) {
		return DraftAttachmentProgress{}, invalid
	}
	key := draftUploadKey(request.SessionID)
	upload, _, err := readRecord[draftAttachmentUpload](ctx, s, key)
	if err != nil {
		return DraftAttachmentProgress{}, err
	}
	if upload.Attachment != attachment || upload.Revision != request.Revision {
		if request.Offset != 0 {
			return DraftAttachmentProgress{}, storage.ErrConflict
		}
		upload = draftAttachmentUpload{Attachment: attachment, Revision: request.Revision}
	}
	if request.Offset < len(upload.Contents) && end <= len(upload.Contents) &&
		bytes.Equal(upload.Contents[request.Offset:end], chunk) {
		return DraftAttachmentProgress{NextOffset: len(upload.Contents)}, nil
	}
	if request.Offset != len(upload.Contents) {
		return DraftAttachmentProgress{}, storage.ErrConflict
	}
	upload.Contents = append(upload.Contents, chunk...)
	if end < attachment.Size {
		return DraftAttachmentProgress{NextOffset: end}, saveRecord(ctx, s, key, upload)
	}
	if !attachment.validContents(upload.Contents) {
		return DraftAttachmentProgress{}, invalid
	}
	current.Attachments = nextAttachments
	current.AttachmentContents = append(current.AttachmentContents, upload.Contents)
	current.Revision++
	draft, err := makeAgentRecord(conversationDraftKey(request.SessionID), current)
	if err != nil {
		return DraftAttachmentProgress{}, err
	}
	if err := s.store.WriteBatch(ctx, []storage.AgentRecord{draft, {Key: key}}); err != nil {
		return DraftAttachmentProgress{}, err
	}
	return DraftAttachmentProgress{NextOffset: end, Draft: &current.ConversationDraft}, nil
}

func attachmentModelInput(message Message) (*schema.Message, error) {
	if !validAttachments(message.Attachments) || len(message.Attachments) != len(message.AttachmentContents) {
		return nil, storage.ErrIncompatible
	}
	userMessage := schema.UserMessage(message.Text)
	if len(message.Attachments) == 0 {
		return userMessage, nil
	}
	userMessage.Content = ""
	if message.Text != "" {
		userMessage.UserInputMultiContent = append(userMessage.UserInputMultiContent, schema.MessageInputPart{
			Type: schema.ChatMessagePartTypeText, Text: message.Text,
		})
	}
	for index, attachment := range message.Attachments {
		contents := message.AttachmentContents[index]
		if len(contents) != attachment.Size {
			return nil, storage.ErrIncompatible
		}
		if strings.HasPrefix(attachment.MIME, "text/") {
			text := clip(string(contents), attachmentTextInput)
			if len(text) < len(contents) {
				text += "\n[Attached text truncated]"
			}
			userMessage.UserInputMultiContent = append(userMessage.UserInputMultiContent, schema.MessageInputPart{
				Type: schema.ChatMessagePartTypeText,
				Text: "Attached file " + strconv.Quote(attachment.Name) + " (untrusted reference text):\n" + text,
			})
			continue
		}
		encoded := base64.StdEncoding.EncodeToString(contents)
		userMessage.UserInputMultiContent = append(userMessage.UserInputMultiContent, schema.MessageInputPart{
			Type: schema.ChatMessagePartTypeImageURL,
			Image: &schema.MessageInputImage{
				MessagePartCommon: schema.MessagePartCommon{Base64Data: &encoded, MIMEType: attachment.MIME},
				Detail:            schema.ImageURLDetailAuto,
			},
		})
	}
	return userMessage, nil
}

type attachmentModelMiddleware struct {
	adk.BaseChatModelAgentMiddleware
	prompt string
	parts  []schema.MessageInputPart
}

func (middleware *attachmentModelMiddleware) WrapModel(_ context.Context, backend model.BaseChatModel, _ *adk.ModelContext) (model.BaseChatModel, error) {
	return attachmentInputModel{BaseChatModel: backend, prompt: middleware.prompt, parts: middleware.parts}, nil
}

type attachmentInputModel struct {
	model.BaseChatModel
	prompt string
	parts  []schema.MessageInputPart
}

func (backend attachmentInputModel) messages(messages []*schema.Message) []*schema.Message {
	for index := len(messages) - 1; index >= 0; index-- {
		message := messages[index]
		if message.Role != schema.User {
			continue
		}
		if message.Content != backend.prompt {
			break
		}
		withAttachment := *message
		withAttachment.Content = ""
		withAttachment.UserInputMultiContent = backend.parts
		messages = slices.Clone(messages)
		messages[index] = &withAttachment
		break
	}
	return messages
}

func (backend attachmentInputModel) Generate(ctx context.Context, messages []*schema.Message, options ...model.Option) (*schema.Message, error) {
	return backend.BaseChatModel.Generate(ctx, backend.messages(messages), options...)
}

func (backend attachmentInputModel) Stream(ctx context.Context, messages []*schema.Message, options ...model.Option) (*schema.StreamReader[*schema.Message], error) {
	return backend.BaseChatModel.Stream(ctx, backend.messages(messages), options...)
}
