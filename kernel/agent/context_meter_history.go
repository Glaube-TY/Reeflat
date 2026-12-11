package agent

import (
	"context"
	"slices"

	"github.com/tiktoken-go/tokenizer"
)

type contextMeterHistoryKey struct {
	sessionID string
	runID     string
	anchorID  string
	modelID   string
	count     int
	epoch     uint64
}

type contextMeterHistory struct {
	key            contextMeterHistoryKey
	messages       []Message
	costs          []int
	latestUser     int
	latestUserCost int
}

func (s *Service) meterContextHistory(ctx context.Context, plan contextPlan, codec tokenizer.Codec) ([]Message, []int, error) {
	key := contextMeterHistoryKey{
		sessionID: plan.input.Session.ID, runID: plan.input.Session.RunID, anchorID: plan.anchor.ID,
		modelID: plan.input.Selection.ModelID, count: plan.count,
	}
	s.mutex.Lock()
	key.epoch = s.contextHistoryEpoch
	history := s.contextMeterHistory
	s.mutex.Unlock()
	if history == nil || history.key != key {
		var err error
		history, err = s.loadMeterContextHistory(ctx, plan, key, codec)
		if err != nil {
			return nil, nil, err
		}
		s.mutex.Lock()
		if key.epoch == s.contextHistoryEpoch && key.sessionID != "" {
			s.contextMeterHistory = history
		}
		s.mutex.Unlock()
	}
	messages, costs := history.messages, history.costs
	if plan.input.Draft != nil {
		draftMessage, err := storedContextMessage(*plan.input.Draft, true)
		if err != nil {
			return nil, nil, err
		}
		messages = append(messages[:len(messages):len(messages)], Message{Role: "user"})
		costs = append(costs[:len(costs):len(costs)], contextMessageTokens(codec, draftMessage))
	} else if history.latestUser >= 0 && history.latestUserCost != costs[history.latestUser] {
		costs = slices.Clone(costs)
		costs[history.latestUser] = history.latestUserCost
	}
	return messages, costs, nil
}

func (s *Service) loadMeterContextHistory(ctx context.Context, plan contextPlan, key contextMeterHistoryKey, codec tokenizer.Codec) (*contextMeterHistory, error) {
	messages, _, err := s.messagePage(ctx, plan.input.Session, plan.count, plan.count-plan.anchor.Before)
	if err != nil {
		return nil, err
	}
	history := &contextMeterHistory{
		key: key, messages: make([]Message, len(messages)), costs: make([]int, len(messages)), latestUser: latestContextUser(messages),
	}
	for index, message := range messages {
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		modelMessage, err := storedContextMessage(message, false)
		if err != nil {
			return nil, err
		}
		history.messages[index].Role = message.Role
		history.costs[index] = contextMessageTokens(codec, modelMessage)
		if index == history.latestUser {
			modelMessage, err = storedContextMessage(message, true)
			if err != nil {
				return nil, err
			}
			history.latestUserCost = contextMessageTokens(codec, modelMessage)
		}
	}
	return history, nil
}
