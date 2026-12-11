package agent

import (
	"context"
	"errors"
	"slices"
	"strings"
	"time"

	"github.com/cloudwego/eino/components/tool"
	toolutils "github.com/cloudwego/eino/components/tool/utils"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type notesSearchInput struct {
	Query string `json:"query"`
}
type noteReadInput struct {
	DocID     string `json:"docId"`
	Revision  int64  `json:"revision,omitempty"`
	VersionID string `json:"versionId,omitempty"`
	Offset    int64  `json:"offset,omitempty"`
}
type calendarRange struct {
	From  string `json:"from"`
	Until string `json:"until"`
}
type tasksFilter struct {
	Collection string `json:"collection"`
	Query      string `json:"query,omitempty"`
	TaskID     string `json:"taskId,omitempty"`
}
type taskPlan struct {
	Tasks []ProposedTask `json:"tasks"`
}

type searchItem struct {
	TaskID    string  `json:"taskId"`
	Title     string  `json:"title"`
	StartAt   *string `json:"startAt"`
	DueAt     *string `json:"dueAt"`
	PlanDay   *string `json:"planDay"`
	Priority  *string `json:"priorityKey"`
	ProjectID *string `json:"projectId"`
}

func (s *Service) tools(ctx context.Context, current *run, request RunRequest, plugins []Plugin, secret string) ([]tool.BaseTool, error) {
	if request.Profile == "light" || !slices.ContainsFunc(plugins, func(plugin Plugin) bool { return plugin.Grant != NoGrant }) {
		return nil, nil
	}
	available, err := s.catalogTools(current, secret, request.Context)
	if err != nil {
		return nil, err
	}
	for _, plugin := range plugins {
		if plugin.Grant == NoGrant {
			continue
		}
		var additions []tool.BaseTool
		var err error
		switch plugin.Key {
		case "notes":
			additions, err = s.noteTools(current, plugin)
		case "calendar":
			var calendarTool tool.InvokableTool
			calendarTool, err = toolutils.InferTool("calendar_list_range", "Read scheduled calendar events in a bounded range. Supply RFC3339 from and until times with offsets.", func(ctx context.Context, input calendarRange) (string, error) {
				from, firstErr := time.Parse(time.RFC3339, input.From)
				until, lastErr := time.Parse(time.RFC3339, input.Until)
				if firstErr != nil || lastErr != nil || !until.After(from) || until.Sub(from) > 8*24*time.Hour {
					return "", invalid
				}
				days := int((until.Sub(from)-1)/(24*time.Hour)) + 1
				s.traceToolInput(current, "calendar_list_range", "", days)
				values := map[string]string{"from": from.UTC().Format("2006-01-02T15:04:05.000Z"), "until": until.UTC().Format("2006-01-02T15:04:05.000Z")}
				result, callErr := s.readTool(ctx, plugin, "events", values)
				if callErr != nil {
					return readFailure(callErr)
				}
				var page struct {
					Items []struct {
						Title   string `json:"title"`
						StartAt string `json:"startAt"`
						EndAt   string `json:"endAt"`
						AllDay  bool   `json:"allDay"`
					} `json:"items"`
					NextCursor *string `json:"nextCursor"`
				}
				if !decodeResult(result, &page) {
					return "", modelUnavailable
				}
				count := min(12, len(page.Items))
				s.toolFinished(ctx, current, "calendar_list_range", count, nil)
				return marshalTool(map[string]any{"source": "Calendar", "items": page.Items[:count], "more": page.NextCursor != nil || len(page.Items) > count})
			})
			additions = []tool.BaseTool{calendarTool}
		case "tasks":
			additions, err = s.taskTools(current, plugin, request, secret)
		case "journal":
			additions, err = s.journalTools(current, request, plugin, secret)
		case "capsules":
			additions, err = s.capsuleTools(current, plugin, secret)
		}
		if err != nil {
			return nil, err
		}
		if len(additions) == 0 {
			continue
		}
		operations := s.domain.Operations(ctx, plugin.Key, plugin.InstallationID)
		for _, candidate := range additions {
			info, err := candidate.Info(ctx)
			if err != nil {
				return nil, err
			}
			permitted := true
			for _, required := range toolOperationRequirements[info.Name] {
				if !slices.ContainsFunc(operations, func(operation broker.Descriptor) bool { return operation.OperationKey == required }) {
					permitted = false
					break
				}
			}
			if permitted {
				available = append(available, candidate)
			}
		}
	}
	return available, nil
}

var toolOperationRequirements = map[string][]string{
	"notes_search":            {"search"},
	"notes_read":              {"read-chunk"},
	"calendar_list_range":     {"events"},
	"tasks_query":             {"read", "query"},
	"tasks_create_plan":       {"create", "outcome", "organization-list"},
	"journal_list_range":      {"entries"},
	"journal_read":            {"entry"},
	"journal_search":          {"find"},
	"journal_create":          {"save-entry", "entry-outcome"},
	journalAttachmentToolName: {"entries", "entry", "save-entry", "entry-outcome", "asset-begin", "asset-state", "asset-append", "asset-commit", "input-frame"},
	"capsules_list":           {"list"},
	"capsules_read":           {"read"},
	"capsules_capture":        {"capture", "capture-outcome"},
}

func (s *Service) noteTools(current *run, plugin Plugin) ([]tool.BaseTool, error) {
	search, err := toolutils.InferTool("notes_search", "Search Reeflat notes by title or text. Pass a result's entityId as docId to notes_read. If the status is indexing, repeat the same query to continue preparing the index.", func(ctx context.Context, input notesSearchInput) (string, error) {
		query := strings.TrimSpace(input.Query)
		if query == "" || len(query) > 320 || strings.ContainsRune(query, 0) {
			return "", invalid
		}
		search := ReferenceSearch{PluginKey: plugin.Key, Query: query}
		for range searchIndexBatchLimit {
			page, err := s.readReferencePage(ctx, plugin, search)
			if err != nil {
				return readFailure(err)
			}
			if page.IndexCursor == "" {
				references := page.Items[:min(4, len(page.Items))]
				s.toolFinished(ctx, current, "notes_search", len(references), references)
				return marshalTool(references)
			}
		}
		return marshalTool(map[string]string{"status": "indexing"})
	})
	if err != nil {
		return nil, err
	}
	read, err := toolutils.InferTool("notes_read", "Read a Markdown page by docId. Continue with nextOffset and the same revision and versionId until nextOffset is null. Use the verified revision and versionId for an edit.", func(ctx context.Context, input noteReadInput) (string, error) {
		page, err := s.readNoteBodyPage(ctx, plugin, input)
		if err != nil {
			return readFailure(err)
		}
		s.toolFinished(ctx, current, "notes_read", 1, []EntityReference{{"notes", input.DocID, page.Title}})
		return marshalTool(page)
	})
	return []tool.BaseTool{search, read}, err
}

func (s *Service) taskTools(current *run, plugin Plugin, request RunRequest, secret string) ([]tool.BaseTool, error) {
	query, err := toolutils.InferTool("tasks_query", "Read unfinished, today, upcoming, or inbox tasks. Use taskId to read an attached task. Results may include a project ID.", func(ctx context.Context, input tasksFilter) (string, error) {
		if len(input.Query) > 320 {
			return "", invalid
		}
		var items []searchItem
		if input.TaskID != "" {
			if !contract.IsID(input.TaskID) {
				return "", invalid
			}
			s.traceToolInput(current, "tasks_query", "item", 0)
			result, err := s.readTool(ctx, plugin, "read", map[string]string{"taskId": input.TaskID})
			if err != nil {
				return readFailure(err)
			}
			var row searchItem
			if !decodeResult(result, &row) {
				return "", modelUnavailable
			}
			items = []searchItem{row}
		} else {
			values := map[string]any{"query": input.Query, "limit": 5}
			now := requestTime(request)
			switch input.Collection {
			case "", "unfinished":
				values["collection"], values["status"] = "all", "open"
			case "inbox":
				values["collection"], values["status"] = "inbox", "open"
			case "today", "upcoming":
				midnight := time.Date(now.Year(), now.Month(), now.Day(), 0, 0, 0, 0, now.Location())
				days := 1
				if input.Collection == "upcoming" {
					days = 8
				}
				values["collection"], values["day"] = input.Collection, midnight.Format(time.DateOnly)
				values["from"], values["until"] = midnight.UTC().Format("2006-01-02T15:04:05.000Z"), midnight.AddDate(0, 0, days).UTC().Format("2006-01-02T15:04:05.000Z")
			default:
				return "", invalid
			}
			scope := input.Collection
			if scope == "" {
				scope = "unfinished"
			}
			s.traceToolInput(current, "tasks_query", scope, 0)
			result, err := s.readTool(ctx, plugin, "query", values)
			if err != nil {
				return readFailure(err)
			}
			var page struct {
				Items []searchItem `json:"items"`
			}
			if !decodeResult(result, &page) {
				return "", modelUnavailable
			}
			items = page.Items
		}
		references := make([]EntityReference, 0, len(items))
		for _, row := range items {
			if contract.IsID(row.TaskID) {
				references = append(references, EntityReference{"tasks", row.TaskID, clip(row.Title, 180)})
			}
		}
		s.toolFinished(ctx, current, "tasks_query", len(items), references)
		return marshalTool(items)
	})
	if err != nil {
		return nil, err
	}
	if plugin.Grant != WriteGrant {
		return []tool.BaseTool{query}, nil
	}
	plan, err := toolutils.InferTool("tasks_create_plan", "Submit 1–8 tasks for creation. Use YYYY-MM-DD for planDay, RFC3339 for dueAt, and existing project IDs. Reeflat decides approval and reports the actual result.", func(ctx context.Context, input taskPlan) (string, error) {
		if secret != "" {
			arguments, err := marshalTool(input)
			if err != nil || strings.Contains(arguments, secret) {
				return "", invalid
			}
		}
		actions, err := s.taskActions(ctx, plugin, input.Tasks)
		if err != nil {
			return "", err
		}
		return s.submitActions(ctx, current, actions, "tasks_create_plan")
	})
	return []tool.BaseTool{query, plan}, err
}

func (s *Service) readTool(ctx context.Context, plugin Plugin, operation string, input any) (any, error) {
	if secret, _ := ctx.Value(modelSecretKey{}).(string); secret != "" {
		arguments, err := marshalTool(input)
		if err != nil || strings.Contains(arguments, secret) {
			return nil, invalid
		}
	}
	return s.invoke(ctx, plugin.Key, plugin.InstallationID, operation, input, false)
}

func readFailure(err error) (string, error) {
	if errors.Is(err, storage.ErrForbidden) || errors.Is(err, context.Canceled) || errors.Is(err, context.DeadlineExceeded) {
		return "", err
	}
	return marshalTool(map[string]string{"error": broker.ErrorCode(err)})
}

func (s *Service) toolFinished(ctx context.Context, current *run, name string, count int, references []EntityReference) {
	secret, _ := ctx.Value(modelSecretKey{}).(string)
	safeReferences := make([]EntityReference, 0, min(16, len(references)))
	for _, reference := range references[:min(len(references), 16)] {
		redactor := replyRedactor{secret: secret}
		reference.Title = strings.Join(strings.Fields(sanitizeTraceText(redactor.feed(reference.Title, true))), " ")
		safeReferences = append(safeReferences, reference)
	}
	s.mutex.Lock()
	defer s.mutex.Unlock()
	if step := current.activeTraceTool(name); step != nil {
		step.Count, step.HasCount = count, true
		step.References = safeReferences[:min(len(safeReferences), 4)]
		s.traceChanged(current, step)
	}
	for _, reference := range safeReferences {
		found := false
		for _, saved := range current.snapshot.References {
			if saved.PluginKey == reference.PluginKey && saved.EntityID == reference.EntityID {
				found = true
				break
			}
		}
		if !found && len(current.snapshot.References) < 16 {
			current.snapshot.References = append(current.snapshot.References, reference)
		}
	}
}
