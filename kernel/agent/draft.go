package agent

import (
	"context"
	"slices"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type ConversationDraft struct {
	SessionID   string            `json:"sessionId"`
	Revision    int64             `json:"revision"`
	Text        string            `json:"text"`
	References  []EntityReference `json:"references"`
	Selection   *ModelSelection   `json:"selection,omitempty"`
	Attachments []ChatAttachment  `json:"attachments,omitempty"`
}

type storedConversationDraft struct {
	ConversationDraft
	AttachmentContents [][]byte `json:"attachmentContents,omitempty"`
}

func conversationDraftKey(sessionID string) string {
	return "draft:" + sessionID
}

func validReferences(references []EntityReference) bool {
	return len(references) <= 5 && !slices.ContainsFunc(references, func(reference EntityReference) bool {
		return !contract.PluginKey(reference.PluginKey) || !contract.IsID(reference.EntityID) || len(reference.Title) > 256
	})
}

func (s *Service) ReadDraft(ctx context.Context, sessionID string) (ConversationDraft, error) {
	draft, err := s.readDraft(ctx, sessionID)
	return draft.ConversationDraft, err
}

func (s *Service) readDraft(ctx context.Context, sessionID string) (storedConversationDraft, error) {
	if sessionID != "" {
		session, err := s.Session(ctx, sessionID)
		if err != nil {
			return storedConversationDraft{}, err
		}
		if session.External {
			return storedConversationDraft{}, storage.ErrForbidden
		}
	}
	draft, _, err := readRecord[storedConversationDraft](ctx, s, conversationDraftKey(sessionID))
	if err != nil {
		return storedConversationDraft{}, err
	}
	if len(draft.Attachments) != len(draft.AttachmentContents) || !validAttachments(draft.Attachments) {
		return storedConversationDraft{}, storage.ErrIncompatible
	}
	draft.SessionID = sessionID
	if draft.References == nil {
		draft.References = []EntityReference{}
	}
	return draft, nil
}

func sameDraft(left, right ConversationDraft) bool {
	return left.Text == right.Text && slices.Equal(left.References, right.References) && slices.Equal(left.Attachments, right.Attachments) &&
		(left.Selection == nil && right.Selection == nil || left.Selection != nil && right.Selection != nil && *left.Selection == *right.Selection)
}

func (s *Service) SaveDraft(ctx context.Context, draft ConversationDraft) (ConversationDraft, error) {
	if len(draft.Text) > 10000 || draft.Revision < 0 || strings.ContainsRune(draft.Text, 0) || !validReferences(draft.References) || !validAttachments(draft.Attachments) {
		return ConversationDraft{}, invalid
	}
	if draft.Selection != nil && (!contract.IsID(draft.Selection.ProviderID) || !validRemoteModelID(draft.Selection.ModelID) || len(draft.Selection.ReasoningEffort) > 32) {
		return ConversationDraft{}, invalid
	}
	s.mutex.Lock()
	defer s.mutex.Unlock()
	current, err := s.readDraft(ctx, draft.SessionID)
	if err != nil {
		return ConversationDraft{}, err
	}
	if sameDraft(current.ConversationDraft, draft) {
		return current.ConversationDraft, nil
	}
	if draft.Revision != current.Revision {
		return ConversationDraft{}, storage.ErrConflict
	}
	draft.Revision++
	if draft.References == nil {
		draft.References = []EntityReference{}
	}
	var attachmentContents [][]byte
	for _, attachment := range draft.Attachments {
		index := slices.Index(current.Attachments, attachment)
		if index == -1 {
			return ConversationDraft{}, storage.ErrConflict
		}
		attachmentContents = append(attachmentContents, current.AttachmentContents[index])
	}
	record, err := makeAgentRecord(conversationDraftKey(draft.SessionID), storedConversationDraft{draft, attachmentContents})
	if err != nil {
		return ConversationDraft{}, err
	}
	return draft, s.store.WriteBatch(ctx, []storage.AgentRecord{record, {Key: draftUploadKey(draft.SessionID)}})
}

func (s *Service) clearedDraft(ctx context.Context, request RunRequest) (storage.AgentRecord, [][]byte, error) {
	if request.DraftSessionID != "" && request.DraftSessionID != request.SessionID {
		return storage.AgentRecord{}, nil, invalid
	}
	current, err := s.readDraft(ctx, request.DraftSessionID)
	if err != nil {
		return storage.AgentRecord{}, nil, err
	}
	if current.Revision != *request.DraftRevision || strings.TrimSpace(current.Text) != request.Input ||
		!slices.Equal(current.References, request.Context) || !slices.Equal(current.Attachments, request.Attachments) {
		return storage.AgentRecord{}, nil, storage.ErrConflict
	}
	draft, err := makeAgentRecord(conversationDraftKey(request.DraftSessionID), ConversationDraft{
		SessionID: request.DraftSessionID, Revision: current.Revision + 1, References: []EntityReference{},
	})
	return draft, current.AttachmentContents, err
}
