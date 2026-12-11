package agent

import (
	"context"
	"errors"
	"fmt"
	"slices"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

const conversationPageSize = 28

type ConversationPage struct {
	Session
	Before         int             `json:"before,omitempty"`
	ContextMarkers []ContextMarker `json:"contextMarkers,omitempty"`
}

type ConversationPageRequest struct {
	ID     string `json:"id"`
	Before int    `json:"before,omitempty"`
}

type ConversationChange struct {
	ConversationRevision
	Title    *string `json:"title,omitempty"`
	Pinned   *bool   `json:"pinned,omitempty"`
	Archived *bool   `json:"archived,omitempty"`
	GroupID  *string `json:"groupId,omitempty"`
}

type ConversationSearch struct {
	Query string `json:"query"`
}

type ConversationFork struct {
	ID        string `json:"id"`
	MessageID string `json:"messageId"`
	BranchID  string `json:"branchId"`
}

type ReplyTarget struct {
	MessageID string `json:"messageId"`
	Position  int    `json:"position"`
}

type ReplyVersionRequest struct {
	SessionID string `json:"sessionId"`
	MessageID string `json:"messageId"`
	Version   int    `json:"version"`
}

func messagePrefix(sessionID string) string {
	return "message:" + sessionID + ":"
}

func messageKey(sessionID string, position int) string {
	return fmt.Sprintf("%s%016d", messagePrefix(sessionID), position)
}

func replyVersionPrefix(sessionID string) string {
	return "reply-version:" + sessionID + ":"
}

func replyVersionKey(sessionID, messageID string, version int) string {
	return fmt.Sprintf("%s%s:%d", replyVersionPrefix(sessionID), messageID, version)
}

func (s *Service) messagePage(ctx context.Context, session Session, before, limit int) ([]Message, int, error) {
	count := session.MessageCount
	if count == 0 {
		count = len(session.Messages)
	}
	if before < 0 || before > count {
		return nil, 0, invalid
	}
	if before == 0 {
		before = count
	}
	start := max(0, before-limit)
	if session.MessageCount == 0 {
		return session.Messages[start:before], start, nil
	}
	rows, err := s.store.ListBefore(ctx, messagePrefix(session.ID), messageKey(session.ID, before), before-start)
	if err != nil {
		return nil, 0, err
	}
	if len(rows) != before-start {
		return nil, 0, storage.ErrIncompatible
	}
	messages := make([]Message, len(rows))
	for index, raw := range rows {
		var record storedRecord[Message]
		if contract.Decode(raw, &record) != nil || record.Format != 1 {
			return nil, 0, storage.ErrIncompatible
		}
		messages[len(rows)-index-1] = record.Value
	}
	return messages, start, nil
}

func (s *Service) Conversation(ctx context.Context, request ConversationPageRequest) (ConversationPage, error) {
	s.mutex.Lock()
	defer s.mutex.Unlock()
	session, err := s.Session(ctx, request.ID)
	if err != nil {
		return ConversationPage{}, err
	}
	messages, before, err := s.messagePage(ctx, session, request.Before, conversationPageSize)
	if err != nil {
		return ConversationPage{}, err
	}
	var markers []ContextMarker
	if request.Before == 0 {
		markers, err = s.ContextMarkers(ctx, session.ID)
	}
	session.Messages = messages
	if session.Messages == nil {
		session.Messages = []Message{}
	}
	return ConversationPage{Session: session.Public(), Before: before, ContextMarkers: markers}, err
}

func (s *Service) ReplyVersion(ctx context.Context, request ReplyVersionRequest) (Message, error) {
	if !contract.IsID(request.SessionID) || !contract.IsID(request.MessageID) || request.Version < 1 {
		return Message{}, invalid
	}
	version, found, err := readRecord[Message](ctx, s, replyVersionKey(request.SessionID, request.MessageID, request.Version))
	if err == nil && !found {
		err = storage.ErrNotFound
	}
	return version, err
}

func (s *Service) regenerationHistory(ctx context.Context, session Session, target ReplyTarget) ([]Message, *Message, error) {
	count := max(session.MessageCount, len(session.Messages))
	if !contract.IsID(target.MessageID) || target.Position < 0 || target.Position >= count {
		return nil, nil, invalid
	}
	history, _, err := s.messagePage(ctx, session, target.Position+1, 17)
	if err != nil {
		return nil, nil, err
	}
	selected := history[len(history)-1]
	if selected.ID != target.MessageID {
		return nil, nil, storage.ErrConflict
	}
	if selected.Role == "assistant" && len(history) > 1 && history[len(history)-2].Role == "user" {
		return history[:len(history)-1], &selected, nil
	}
	if selected.Role == "user" && target.Position+1 == count {
		return history, nil, nil
	}
	return nil, nil, invalid
}

func conversationRecords(session Session, messages []Message) ([]storage.AgentRecord, error) {
	if session.MessageCount == 0 {
		messages = append(slices.Clone(session.Messages), messages...)
	}
	records := make([]storage.AgentRecord, 0, len(messages)+1)
	for index, message := range messages {
		record, err := makeAgentRecord(messageKey(session.ID, session.MessageCount+index), message)
		if err != nil {
			return nil, err
		}
		records = append(records, record)
	}
	session.Messages = []Message{}
	session.MessageCount += len(messages)
	record, err := makeAgentRecord("session:"+session.ID, session)
	return append(records, record), err
}

func (s *Service) ChangeConversation(ctx context.Context, change ConversationChange) (SessionSummary, error) {
	if change.Revision == nil || *change.Revision < 0 || (change.Title == nil && change.Pinned == nil && change.Archived == nil && change.GroupID == nil) {
		return SessionSummary{}, invalid
	}
	s.mutex.Lock()
	defer s.mutex.Unlock()
	session, err := s.Session(ctx, change.ID)
	if err != nil {
		return SessionSummary{}, err
	}
	if session.External {
		return SessionSummary{}, storage.ErrForbidden
	}
	if session.Revision != *change.Revision {
		return SessionSummary{}, storage.ErrConflict
	}
	if change.Title != nil {
		title := strings.TrimSpace(*change.Title)
		if title == "" || len(title) > 240 || strings.ContainsAny(title, "\x00\r\n") {
			return SessionSummary{}, invalid
		}
		session.Title = title
	}
	if change.Pinned != nil {
		session.Pinned = *change.Pinned
	}
	if change.Archived != nil {
		session.Archived = *change.Archived
	}
	if change.GroupID != nil {
		if *change.GroupID != "" {
			_, found, err := s.group(ctx, *change.GroupID)
			if err != nil {
				return SessionSummary{}, err
			}
			if !found {
				return SessionSummary{}, storage.ErrNotFound
			}
		}
		session.GroupID = *change.GroupID
	}
	session.Revision++
	return session.SessionSummary, saveRecord(ctx, s, "session:"+session.ID, session)
}

func (s *Service) SearchConversations(ctx context.Context, request ConversationSearch) ([]SessionSummary, error) {
	query := strings.ToLower(strings.TrimSpace(request.Query))
	if query == "" || len(query) > 256 || strings.ContainsRune(query, 0) {
		return nil, invalid
	}
	s.mutex.Lock()
	defer s.mutex.Unlock()
	sessions, err := s.Sessions(ctx)
	if err != nil {
		return nil, err
	}
	matches, err := s.store.MatchingMessages(ctx, query)
	if err != nil {
		return nil, err
	}
	results := []SessionSummary{}
	for _, summary := range sessions {
		if summary.External {
			continue
		}
		match := matches[summary.ID] || strings.Contains(strings.ToLower(summary.Title), query)
		if !match && summary.MessageCount == 0 {
			session, err := s.Session(ctx, summary.ID)
			if err != nil {
				return nil, err
			}
			match = slices.ContainsFunc(session.Messages, func(message Message) bool {
				return strings.Contains(strings.ToLower(message.Text), query)
			})
		}
		if match {
			results = append(results, summary)
		}
	}
	return results, nil
}

func (s *Service) ForkConversation(ctx context.Context, request ConversationFork) (ConversationPage, error) {
	if !contract.IsID(request.ID) || !contract.IsID(request.MessageID) || !contract.IsID(request.BranchID) || request.ID == request.BranchID {
		return ConversationPage{}, invalid
	}
	s.mutex.Lock()
	defer s.mutex.Unlock()
	previousBranch, err := s.Session(ctx, request.BranchID)
	if err == nil {
		if previousBranch.ForkSource != request.ID || previousBranch.ForkMessage != request.MessageID {
			return ConversationPage{}, storage.ErrConflict
		}
		messages, before, err := s.messagePage(ctx, previousBranch, 0, conversationPageSize)
		previousBranch.Messages = messages
		return ConversationPage{Session: previousBranch.Public(), Before: before}, err
	}
	if !errors.Is(err, storage.ErrNotFound) {
		return ConversationPage{}, err
	}
	original, err := s.Session(ctx, request.ID)
	if err != nil {
		return ConversationPage{}, err
	}
	if original.External {
		return ConversationPage{}, storage.ErrForbidden
	}
	if s.runs[original.RunID] != nil {
		return ConversationPage{}, busy
	}
	sessions, err := s.Sessions(ctx)
	if err != nil {
		return ConversationPage{}, err
	}
	if len(sessions) >= sessionLimit {
		return ConversationPage{}, invalid
	}
	messages, _, err := s.messagePage(ctx, original, 0, max(original.MessageCount, len(original.Messages)))
	if err != nil {
		return ConversationPage{}, err
	}
	index := slices.IndexFunc(messages, func(message Message) bool { return message.ID == request.MessageID })
	if index < 0 {
		return ConversationPage{}, storage.ErrNotFound
	}
	for index >= 0 && messages[index].Role != "user" {
		index--
	}
	if index < 0 {
		return ConversationPage{}, invalid
	}
	prompt := messages[index]
	branch := Session{
		SessionSummary: SessionSummary{
			ID: request.BranchID, Title: clip(strings.Join(strings.Fields(prompt.Text), " "), 84),
			UpdatedAt: time.Now().UTC().Format(time.RFC3339), Selection: original.Selection, ApprovalMode: RequestApproval,
			ForkSource: request.ID, ForkMessage: request.MessageID,
		},
	}
	history := messages[:index]
	for position := range history {
		history[position].ID, err = contract.NewID()
		if err != nil {
			return ConversationPage{}, err
		}
		history[position].RunID = ""
		history[position].Version = 0
	}
	records, err := conversationRecords(branch, history)
	if err != nil {
		return ConversationPage{}, err
	}
	draft, err := makeAgentRecord(conversationDraftKey(branch.ID), storedConversationDraft{
		ConversationDraft: ConversationDraft{
			Revision: 1, Text: prompt.Text, References: prompt.Context, Selection: original.Selection, Attachments: prompt.Attachments,
		},
		AttachmentContents: prompt.AttachmentContents,
	})
	if err != nil {
		return ConversationPage{}, err
	}
	if err = s.store.WriteBatch(ctx, append(records, draft)); err != nil {
		return ConversationPage{}, err
	}
	start := max(0, len(history)-conversationPageSize)
	branch.MessageCount, branch.Messages = len(history), history[start:]
	return ConversationPage{Session: branch.Public(), Before: start}, nil
}
