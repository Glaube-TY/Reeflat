package agent

import (
	"context"
	"slices"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

const conversationGroupLimit = 128
const conversationGroupPrefix = "group:"

type ConversationGroup struct {
	ID        string `json:"id"`
	Name      string `json:"name"`
	Revision  int64  `json:"revision"`
	CreatedAt string `json:"createdAt"`
	UpdatedAt string `json:"updatedAt"`
}

type ConversationRevision struct {
	ID       string `json:"id"`
	Revision *int64 `json:"revision"`
}

type GroupCreate struct {
	ID      string                `json:"id"`
	Name    string                `json:"name"`
	Session *ConversationRevision `json:"session,omitempty"`
}

type GroupUpdate struct {
	ConversationRevision
	Name string `json:"name"`
}

func (s *Service) Groups(ctx context.Context) ([]ConversationGroup, error) {
	groups, err := listRecords[ConversationGroup](ctx, s, conversationGroupPrefix, conversationGroupLimit)
	slices.SortFunc(groups, func(left, right ConversationGroup) int {
		if left.CreatedAt != right.CreatedAt {
			return strings.Compare(left.CreatedAt, right.CreatedAt)
		}
		return strings.Compare(left.ID, right.ID)
	})
	return groups, err
}

func (s *Service) group(ctx context.Context, id string) (ConversationGroup, bool, error) {
	if !contract.IsID(id) {
		return ConversationGroup{}, false, invalid
	}
	return readRecord[ConversationGroup](ctx, s, conversationGroupPrefix+id)
}

func groupName(value string) (string, error) {
	name := strings.TrimSpace(value)
	if name == "" || utf8.RuneCountInString(name) > 60 || strings.ContainsAny(name, "\x00\r\n") {
		return "", invalid
	}
	return name, nil
}

func (s *Service) CreateGroup(ctx context.Context, request GroupCreate) (ConversationGroup, error) {
	name, err := groupName(request.Name)
	if err != nil {
		return ConversationGroup{}, err
	}
	if request.ID == "" {
		request.ID, err = contract.NewID()
		if err != nil {
			return ConversationGroup{}, err
		}
	}
	s.mutex.Lock()
	defer s.mutex.Unlock()
	existing, found, err := s.group(ctx, request.ID)
	if err != nil {
		return ConversationGroup{}, err
	}
	var session Session
	if request.Session != nil {
		if request.Session.Revision == nil {
			return ConversationGroup{}, invalid
		}
		session, err = s.Session(ctx, request.Session.ID)
		if err != nil {
			return ConversationGroup{}, err
		}
		if session.External {
			return ConversationGroup{}, storage.ErrForbidden
		}
	}
	if found {
		if existing.Name == name && existing.Revision == 0 && (request.Session == nil || session.GroupID == existing.ID) {
			return existing, nil
		}
		return ConversationGroup{}, storage.ErrConflict
	}
	groups, err := listRecords[ConversationGroup](ctx, s, conversationGroupPrefix, conversationGroupLimit)
	if err != nil {
		return ConversationGroup{}, err
	}
	if len(groups) >= conversationGroupLimit {
		return ConversationGroup{}, invalid
	}
	now := time.Now().UTC().Format(time.RFC3339)
	group := ConversationGroup{ID: request.ID, Name: name, CreatedAt: now, UpdatedAt: now}
	record, err := makeAgentRecord(conversationGroupPrefix+group.ID, group)
	if err != nil {
		return ConversationGroup{}, err
	}
	records := []storage.AgentRecord{record}
	if request.Session != nil {
		if session.Revision != *request.Session.Revision {
			return ConversationGroup{}, storage.ErrConflict
		}
		session.GroupID = group.ID
		session.Revision++
		record, err := makeAgentRecord("session:"+session.ID, session)
		if err != nil {
			return ConversationGroup{}, err
		}
		records = append(records, record)
	}
	return group, s.store.WriteBatch(ctx, records)
}

func (s *Service) groupAtRevision(ctx context.Context, request ConversationRevision) (ConversationGroup, error) {
	if request.Revision == nil || *request.Revision < 0 {
		return ConversationGroup{}, invalid
	}
	group, found, err := s.group(ctx, request.ID)
	switch {
	case err != nil:
		return ConversationGroup{}, err
	case !found:
		return ConversationGroup{}, storage.ErrNotFound
	case group.Revision != *request.Revision:
		return ConversationGroup{}, storage.ErrConflict
	default:
		return group, nil
	}
}

func (s *Service) UpdateGroup(ctx context.Context, request GroupUpdate) (ConversationGroup, error) {
	name, err := groupName(request.Name)
	if err != nil {
		return ConversationGroup{}, err
	}
	s.mutex.Lock()
	defer s.mutex.Unlock()
	group, err := s.groupAtRevision(ctx, request.ConversationRevision)
	if err != nil {
		return ConversationGroup{}, err
	}
	if group.Name == name {
		return group, nil
	}
	group.Name, group.UpdatedAt = name, time.Now().UTC().Format(time.RFC3339)
	group.Revision++
	return group, saveRecord(ctx, s, conversationGroupPrefix+group.ID, group)
}

func (s *Service) DeleteGroup(ctx context.Context, request ConversationRevision) (bool, error) {
	s.mutex.Lock()
	defer s.mutex.Unlock()
	group, err := s.groupAtRevision(ctx, request)
	if err != nil {
		return false, err
	}
	sessions, err := s.Sessions(ctx)
	if err != nil {
		return false, err
	}
	records := []storage.AgentRecord{{Key: conversationGroupPrefix + group.ID}}
	for _, summary := range sessions {
		if summary.GroupID != group.ID {
			continue
		}
		session, err := s.Session(ctx, summary.ID)
		if err != nil {
			return false, err
		}
		session.GroupID = ""
		session.Revision++
		record, err := makeAgentRecord("session:"+session.ID, session)
		if err != nil {
			return false, err
		}
		records = append(records, record)
	}
	err = s.store.WriteBatch(ctx, records)
	return err == nil, err
}
