package agent

import (
	"context"
	"slices"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/cloudwego/eino/components/model"
	"github.com/cloudwego/eino/schema"
)

type ContextReadRequest struct {
	ID          string            `json:"id,omitempty"`
	Selection   ModelSelection    `json:"selection"`
	Text        *string           `json:"text,omitempty"`
	References  []EntityReference `json:"references,omitempty"`
	Attachments []ChatAttachment  `json:"attachments,omitempty"`
}

type ContextCompactRequest struct {
	ID               string         `json:"id"`
	Selection        ModelSelection `json:"selection"`
	RequestID        string         `json:"requestId"`
	ExpectedRevision *int64         `json:"expectedRevision"`
}

func (s *Service) ReadContext(ctx context.Context, request ContextReadRequest) (ContextUsage, error) {
	plan, _, err := s.readContextPlan(ctx, request, true)
	return plan.Usage, err
}

func (s *Service) CompactContext(ctx context.Context, request ContextCompactRequest) (ContextUsage, error) {
	if !contract.IsID(request.ID) || !contract.IsID(request.RequestID) || request.ExpectedRevision == nil || *request.ExpectedRevision < 0 {
		return ContextUsage{}, invalid
	}
	plan, provider, err := s.readContextPlan(ctx, ContextReadRequest{ID: request.ID, Selection: request.Selection}, false)
	if err != nil {
		return ContextUsage{}, err
	}
	for _, marker := range plan.Usage.Markers {
		if marker.ID == request.RequestID {
			return plan.Usage, nil
		}
	}
	if plan.input.Session.Archived || *request.ExpectedRevision != plan.input.Session.Revision {
		return ContextUsage{}, storage.ErrConflict
	}
	s.mutex.Lock()
	active := s.closed || s.runs[plan.input.Session.RunID] != nil
	s.mutex.Unlock()
	if active {
		return ContextUsage{}, busy
	}
	if !plan.Usage.CanCompact {
		return plan.Usage, nil
	}
	selected, secret, err := s.chatModel(ctx, provider, plan.input.Selection)
	if err != nil {
		return ContextUsage{}, err
	}
	plan.input.RequestID = request.RequestID
	compacted, err := s.compactContext(ctx, plan, contextSummaryGenerator(selected, secret))
	return compacted.Usage, err
}

func (s *Service) readContextPlan(ctx context.Context, request ContextReadRequest, meterOnly bool) (contextPlan, storedModel, error) {
	if !contract.IsID(request.Selection.ProviderID) || !validRemoteModelID(request.Selection.ModelID) ||
		len(request.Selection.ReasoningEffort) > 32 || !validReferences(request.References) || !validAttachments(request.Attachments) ||
		request.Text != nil && (len(*request.Text) > 10000 || strings.ContainsRune(*request.Text, 0)) {
		return contextPlan{}, storedModel{}, invalid
	}
	configuration, err := s.settings(ctx)
	if err != nil {
		return contextPlan{}, storedModel{}, err
	}
	if !configuration.Enabled {
		return contextPlan{}, storedModel{}, storage.ErrForbidden
	}
	session := Session{}
	if request.ID != "" {
		session, err = s.Session(ctx, request.ID)
		if err != nil {
			return contextPlan{}, storedModel{}, err
		}
		if session.External {
			return contextPlan{}, storedModel{}, storage.ErrForbidden
		}
	}
	provider, err := s.modelRecord(ctx, request.Selection.ProviderID)
	if err != nil {
		return contextPlan{}, storedModel{}, err
	}
	selection, option, err := chooseModel(provider.Model, request.Selection)
	if err != nil {
		return contextPlan{}, storedModel{}, err
	}
	draft, err := s.readDraft(ctx, request.ID)
	if err != nil {
		return contextPlan{}, storedModel{}, err
	}
	message := contextDraftMessage(request, draft)
	runRequest := RunRequest{}
	if message != nil {
		runRequest.Context = message.Context
	}
	plugins := s.snapshot(ctx, configuration).Plugins
	instruction, err := s.assistantInstruction(ctx, runRequest)
	if err != nil {
		return contextPlan{}, storedModel{}, err
	}
	available, err := s.tools(ctx, &run{approvalMode: currentApproval(session.ApprovalMode)}, runRequest, plugins, "")
	if err != nil {
		return contextPlan{}, storedModel{}, err
	}
	definitions := make([]*schema.ToolInfo, 0, len(available))
	for _, operation := range available {
		definition, err := operation.Info(ctx)
		if err != nil {
			return contextPlan{}, storedModel{}, err
		}
		definitions = append(definitions, definition)
	}
	plan, err := s.prepareContext(ctx, contextInput{
		Session: session, Selection: selection, ModelRevision: provider.Model.Revision, Window: option.ContextWindow,
		Source: option.ContextWindowSource, Instruction: instruction, Tools: definitions, Draft: message, DraftRevision: &draft.Revision, MeterOnly: meterOnly,
	})
	return plan, provider, err
}

func contextDraftMessage(request ContextReadRequest, draft storedConversationDraft) *Message {
	message := Message{Role: "user", Text: draft.Text, Context: draft.References}
	if request.Text != nil {
		message.Text = *request.Text
	}
	if request.References != nil {
		message.Context = request.References
	}
	attachments := request.Attachments
	if attachments == nil {
		attachments = draft.Attachments
	}
	for _, attachment := range attachments {
		index := slices.Index(draft.Attachments, attachment)
		if index >= 0 {
			message.Attachments = append(message.Attachments, attachment)
			message.AttachmentContents = append(message.AttachmentContents, draft.AttachmentContents[index])
		}
	}
	if strings.TrimSpace(message.Text) == "" && len(message.Attachments) == 0 && len(message.Context) == 0 {
		return nil
	}
	return &message
}

func contextSummaryGenerator(provider model.BaseChatModel, secret string) func(context.Context, string) (string, error) {
	return func(ctx context.Context, transcript string) (string, error) {
		redactor := replyRedactor{secret: secret}
		transcript = redactor.feed(transcript, true)
		instruction, transcript, _ := strings.Cut(transcript, "\n\n")
		reply, err := provider.Generate(ctx, []*schema.Message{schema.SystemMessage(instruction), schema.UserMessage(transcript)})
		if err != nil {
			if isModelContextLimit(err) {
				return "", contextWindowExceeded
			}
			return "", modelUnavailable
		}
		if reply == nil || len(reply.ToolCalls) != 0 {
			return "", modelUnavailable
		}
		return redactor.feed(reply.Content, true), nil
	}
}
