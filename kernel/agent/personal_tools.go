package agent

import (
	"context"
	"slices"
	"strings"
	"sync"
	"time"

	"github.com/cloudwego/eino/components/tool"
	toolutils "github.com/cloudwego/eino/components/tool/utils"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type journalRangeInput struct {
	From    string `json:"from"`
	Through string `json:"through"`
	Page    int    `json:"page,omitempty"`
}
type journalPagePosition struct {
	Month  time.Time
	Cursor string
}
type journalSearchInput struct {
	Query  string `json:"query"`
	Cursor string `json:"cursor,omitempty"`
}
type journalIDInput struct {
	EntryID string `json:"entryId"`
}
type journalCreateInput struct {
	Day     string `json:"day"`
	Minutes *int   `json:"minutes,omitempty"`
	Mood    string `json:"mood,omitempty"`
	Body    string `json:"body"`
}

type journalExcerpt struct {
	EntryID string  `json:"entryId"`
	Day     int     `json:"day"`
	Minutes int     `json:"minutes"`
	Mood    *string `json:"mood"`
	Body    string  `json:"body"`
}

func dateNumber(date time.Time) int { return date.Year()*10000 + int(date.Month())*100 + date.Day() }
func dateLabel(day int) string {
	if day < 10101 || day > 99991231 {
		return ""
	}
	return time.Date(day/10000, time.Month(day/100%100), day%100, 0, 0, 0, 0, time.UTC).Format(time.DateOnly)
}

func personalTitle(body, fallback string) string {
	title := clip(strings.Join(strings.Fields(body), " "), 100)
	if title != "" {
		return title
	}
	return fallback
}

func journalReferences(entries []journalExcerpt) []EntityReference {
	result := []EntityReference{}
	for _, entry := range entries {
		if contract.IsID(entry.EntryID) {
			result = append(result, EntityReference{"journal", entry.EntryID, personalTitle(entry.Body, dateLabel(entry.Day))})
		}
	}
	return result
}

func (s *Service) journalTools(current *run, request RunRequest, plugin Plugin, secret string) ([]tool.BaseTool, error) {
	const listName = "journal_list_range"
	const journalPageReadLimit = 4
	positions := map[journalRangeInput]journalPagePosition{}
	var positionsMutex sync.Mutex
	list, err := toolutils.InferTool(listName, "Read journal summaries over an inclusive YYYY-MM-DD range of up to 93 days. Start without page. When nextPage is a number, pass it as page with the same dates in this run, even if items is empty.", func(ctx context.Context, input journalRangeInput) (string, error) {
		from, fromErr := time.Parse(time.DateOnly, input.From)
		through, throughErr := time.Parse(time.DateOnly, input.Through)
		if fromErr != nil || throughErr != nil || from.Year() < 1 || through.Year() > 9999 || through.Before(from) || through.Sub(from) > 92*24*time.Hour || input.Page < 0 {
			return "", invalid
		}
		s.traceToolInput(current, listName, "", int(through.Sub(from)/(24*time.Hour))+1)
		position := journalPagePosition{Month: time.Date(from.Year(), from.Month(), 1, 0, 0, 0, 0, time.UTC)}
		if input.Page > 1 {
			positionsMutex.Lock()
			saved, found := positions[input]
			positionsMutex.Unlock()
			if !found {
				return "", invalid
			}
			position = saved
		}
		items := []journalExcerpt{}
		for range journalPageReadLimit {
			nextMonth := position.Month.AddDate(0, 1, 0)
			begin := from
			if position.Month.After(from) {
				begin = position.Month
			}
			end := nextMonth.AddDate(0, 0, -1)
			if through.Before(end) {
				end = through
			}
			parameters := map[string]any{"from": dateNumber(begin), "through": dateNumber(end)}
			if position.Cursor != "" {
				parameters["cursor"] = position.Cursor
			}
			result, err := s.readTool(ctx, plugin, "entries", parameters)
			if err != nil {
				return readFailure(err)
			}
			var page struct {
				Items      []journalExcerpt `json:"items"`
				NextCursor string           `json:"nextCursor"`
			}
			if !decodeResult(result, &page) {
				return "", modelUnavailable
			}
			items = append(items, page.Items...)
			position.Cursor = page.NextCursor
			if position.Cursor == "" {
				position.Month = nextMonth
			}
			if len(items) != 0 || position.Month.After(through) {
				break
			}
		}
		var nextPage *int
		if !position.Month.After(through) {
			following := input
			following.Page = max(1, input.Page) + 1
			positionsMutex.Lock()
			positions[following] = position
			positionsMutex.Unlock()
			nextPage = &following.Page
		}
		s.toolFinished(ctx, current, listName, len(items), journalReferences(items))
		return marshalTool(map[string]any{"items": items, "nextPage": nextPage})
	})
	if err != nil {
		return nil, err
	}
	const readName = "journal_read"
	read, err := toolutils.InferTool(readName, "Read a bounded Markdown excerpt of a journal entry by entryId.", func(ctx context.Context, input journalIDInput) (string, error) {
		if !contract.IsID(input.EntryID) {
			return "", invalid
		}
		result, err := s.readTool(ctx, plugin, "entry", input)
		if err != nil {
			return readFailure(err)
		}
		var entry journalExcerpt
		if !decodeResult(result, &entry) {
			return "", modelUnavailable
		}
		entry.Body = clip(entry.Body, 4000)
		references := journalReferences([]journalExcerpt{entry})
		s.toolFinished(ctx, current, readName, len(references), references)
		if len(references) == 0 {
			return marshalTool(nil)
		}
		return marshalTool(entry)
	})
	if err != nil {
		return nil, err
	}
	const findName = "journal_search"
	find, err := toolutils.InferTool(findName, "Search journal text by a literal keyword. Follow nextCursor for more results. If the status is indexing, repeat the same query to continue preparing the index.", func(ctx context.Context, input journalSearchInput) (string, error) {
		if strings.TrimSpace(input.Query) == "" || len(input.Query) > 400 || len(input.Cursor) > 3800 {
			return "", invalid
		}
		result, preparing, err := s.readSearchOperation(ctx, plugin, "find", input)
		if err != nil {
			return readFailure(err)
		}
		if preparing {
			return marshalTool(map[string]string{"status": "indexing"})
		}
		var page struct {
			Items      []journalExcerpt `json:"items"`
			NextCursor *string          `json:"nextCursor"`
		}
		if !decodeResult(result, &page) {
			return "", modelUnavailable
		}
		s.toolFinished(ctx, current, findName, len(page.Items), journalReferences(page.Items))
		return marshalTool(map[string]any{"items": page.Items, "nextCursor": page.NextCursor})
	})
	if err != nil {
		return nil, err
	}
	tools := []tool.BaseTool{list, read, find}
	if plugin.Grant != WriteGrant {
		return tools, nil
	}
	const createName = "journal_create"
	create, err := toolutils.InferTool(createName, "Propose a journal entry. Use YYYY-MM-DD and optionally local minutes since midnight. Mood is good, calm, neutral, low, or tired. Put other write proposals in the same tool-call batch.", func(ctx context.Context, input journalCreateInput) (string, error) {
		date, err := time.Parse(time.DateOnly, input.Day)
		if err != nil || date.Year() < 1 || !slices.Contains([]string{"", "good", "calm", "neutral", "low", "tired"}, input.Mood) || strings.TrimSpace(input.Body) == "" && input.Mood == "" || strings.ContainsRune(input.Body, 0) {
			return "", invalid
		}
		now := requestTime(request)
		minutes := now.Hour()*60 + now.Minute()
		if input.Minutes != nil {
			minutes = *input.Minutes
		}
		if minutes < 0 || minutes > 1439 {
			return "", invalid
		}
		arguments, err := writeArguments(map[string]any{"day": dateNumber(date), "minutes": minutes, "mood": nullable(input.Mood), "body": input.Body}, secret, 5000)
		if err != nil {
			return "", err
		}
		action := Action{ProposedTask: ProposedTask{Title: personalTitle(input.Body, input.Day), PlanDay: input.Day}, Kind: "journal", Safety: "routine", PluginKey: plugin.Key, InstallationID: plugin.InstallationID, PackageDigest: plugin.PackageDigest, Operation: "save-entry", Outcome: "entry-outcome", Arguments: arguments, Mood: input.Mood, Preview: clip(input.Body, 320)}
		return s.submitActions(ctx, current, []Action{action}, createName)
	})
	if err != nil {
		return nil, err
	}
	tools = append(tools, create)
	if len(request.Attachments) == 0 || plugin.Grant != WriteGrant {
		return tools, nil
	}
	attach, err := s.journalAttachmentTool(current, request, plugin, secret)
	if err != nil {
		return nil, err
	}
	return append(tools, attach), nil
}

type capsuleListInput struct {
	Archived bool   `json:"archived"`
	Cursor   string `json:"cursor,omitempty"`
}
type capsuleIDInput struct {
	CapsuleID string `json:"capsuleId"`
}
type capsuleCreateInput struct {
	Body        string `json:"body"`
	Source      string `json:"source"`
	SourceTitle string `json:"sourceTitle,omitempty"`
	SourceURL   string `json:"sourceUrl,omitempty"`
}
type capsuleExcerpt struct {
	CapsuleID   string  `json:"capsuleId"`
	Preview     string  `json:"preview"`
	Body        string  `json:"body,omitempty"`
	Source      string  `json:"source,omitempty"`
	SourceTitle string  `json:"sourceTitle,omitempty"`
	SourceURL   string  `json:"sourceUrl,omitempty"`
	ArchivedAt  *string `json:"archivedAt"`
}

func capsuleReferences(items []capsuleExcerpt) []EntityReference {
	references := []EntityReference{}
	for _, item := range items {
		if contract.IsID(item.CapsuleID) {
			references = append(references, EntityReference{"capsules", item.CapsuleID, personalTitle(item.Preview, item.SourceTitle)})
		}
	}
	return references
}

func (s *Service) capsuleTools(current *run, plugin Plugin, secret string) ([]tool.BaseTool, error) {
	const listName = "capsules_list"
	list, err := toolutils.InferTool(listName, "List paginated inbox or archived inspiration capsules. Follow nextCursor for more results.", func(ctx context.Context, input capsuleListInput) (string, error) {
		if len(input.Cursor) > 3800 {
			return "", invalid
		}
		scope := "inbox"
		if input.Archived {
			scope = "archived"
		}
		s.traceToolInput(current, listName, scope, 0)
		result, err := s.readTool(ctx, plugin, "list", input)
		if err != nil {
			return readFailure(err)
		}
		var page struct {
			Items      []capsuleExcerpt `json:"items"`
			NextCursor *string          `json:"nextCursor"`
		}
		if !decodeResult(result, &page) {
			return "", modelUnavailable
		}
		s.toolFinished(ctx, current, listName, len(page.Items), capsuleReferences(page.Items))
		return marshalTool(map[string]any{"items": page.Items, "nextCursor": page.NextCursor})
	})
	if err != nil {
		return nil, err
	}
	const readName = "capsules_read"
	read, err := toolutils.InferTool(readName, "Read a capsule and a bounded excerpt by capsuleId.", func(ctx context.Context, input capsuleIDInput) (string, error) {
		if !contract.IsID(input.CapsuleID) {
			return "", invalid
		}
		result, err := s.readTool(ctx, plugin, "read", input)
		if err != nil {
			return readFailure(err)
		}
		var item capsuleExcerpt
		if !decodeResult(result, &item) {
			return "", modelUnavailable
		}
		item.Body = clip(item.Body, 4000)
		references := capsuleReferences([]capsuleExcerpt{item})
		s.toolFinished(ctx, current, readName, len(references), references)
		return marshalTool(item)
	})
	if err != nil {
		return nil, err
	}
	tools := []tool.BaseTool{list, read}
	if plugin.Grant != WriteGrant {
		return tools, nil
	}
	const captureName = "capsules_capture"
	capture, err := toolutils.InferTool(captureName, "Propose capturing inspiration with text and a short source label. Put other write proposals in the same tool-call batch.", func(ctx context.Context, input capsuleCreateInput) (string, error) {
		input.Source = strings.TrimSpace(input.Source)
		if input.Source == "" || len([]rune(input.Source)) > 80 || strings.ContainsAny(input.Source, "\r\n\x00") || strings.TrimSpace(input.Body) == "" && input.SourceURL == "" || len(input.SourceURL) > 1200 || len([]rune(input.SourceTitle)) > 160 {
			return "", invalid
		}
		arguments, err := writeArguments(map[string]any{"body": input.Body, "source": input.Source, "sourceTitle": input.SourceTitle, "sourceUrl": input.SourceURL, "assetIds": []any{}}, secret, 5000)
		if err != nil {
			return "", err
		}
		action := Action{ProposedTask: ProposedTask{Title: personalTitle(input.Body, input.SourceTitle)}, Kind: "capsule", Safety: "routine", PluginKey: plugin.Key, InstallationID: plugin.InstallationID, PackageDigest: plugin.PackageDigest, Operation: "capture", Outcome: "capture-outcome", Arguments: arguments, Source: input.Source, Preview: clip(input.Body, 320)}
		return s.submitActions(ctx, current, []Action{action}, captureName)
	})
	if err != nil {
		return nil, err
	}
	return append(tools, capture), nil
}
