package agent

import (
	"context"
	"slices"
	"strings"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type ReferenceSearch struct {
	PluginKey   string `json:"pluginKey"`
	Query       string `json:"query"`
	Cursor      string `json:"cursor,omitempty"`
	IndexCursor string `json:"indexCursor,omitempty"`
}

type ReferencePage struct {
	Items       []EntityReference `json:"items"`
	NextCursor  string            `json:"nextCursor,omitempty"`
	IndexCursor string            `json:"indexCursor,omitempty"`
}

func (s *Service) SearchReferences(ctx context.Context, search ReferenceSearch) (ReferencePage, error) {
	page := ReferencePage{Items: []EntityReference{}}
	if !slices.Contains([]string{"notes", "tasks", "journal", "capsules"}, search.PluginKey) ||
		utf8.RuneCountInString(search.Query) > 160 || strings.ContainsRune(search.Query, 0) ||
		len(search.Cursor) > 4096 || len(search.IndexCursor) > 4096 || search.Cursor != "" && search.IndexCursor != "" {
		return page, invalid
	}
	search.Query = strings.TrimSpace(search.Query)
	plugins := s.domain.Plugins(ctx)
	selected := slices.IndexFunc(plugins, func(plugin Plugin) bool {
		return plugin.Key == search.PluginKey && (plugin.Grant == ReadGrant || plugin.Grant == WriteGrant)
	})
	if selected < 0 {
		return page, storage.ErrForbidden
	}
	return s.readReferencePage(ctx, plugins[selected], search)
}

func (s *Service) readReferencePage(ctx context.Context, plugin Plugin, search ReferenceSearch) (ReferencePage, error) {
	page := ReferencePage{Items: []EntityReference{}}
	operation, archived, arguments := referenceQuery(search)
	result, indexCursor, err := s.readSearchPage(ctx, plugin, operation, arguments, search.IndexCursor)
	page.IndexCursor = indexCursor
	if err != nil || indexCursor != "" {
		return page, err
	}
	var response struct {
		Items      []referenceHit `json:"items"`
		NextCursor string         `json:"nextCursor"`
	}
	if !decodeResult(result, &response) {
		return page, modelUnavailable
	}
	page.NextCursor = response.NextCursor
	if search.PluginKey == "capsules" && !archived && page.NextCursor == "" {
		page.NextCursor = "archive:"
	} else if search.PluginKey == "capsules" && archived && page.NextCursor != "" {
		page.NextCursor = "archive:" + page.NextCursor
	}
	for _, hit := range response.Items {
		reference := hit.reference(plugin.Key)
		if contract.IsID(reference.EntityID) && reference.Title != "" &&
			(plugin.Key != "capsules" || search.Query == "" || strings.Contains(strings.ToLower(reference.Title), strings.ToLower(search.Query))) {
			page.Items = append(page.Items, reference)
		}
	}
	return page, nil
}

const searchIndexBatchLimit = 8

func (s *Service) readSearchOperation(ctx context.Context, plugin Plugin, operation string, arguments any) (result any, preparing bool, err error) {
	cursor := ""
	for range searchIndexBatchLimit {
		result, cursor, err = s.readSearchPage(ctx, plugin, operation, arguments, cursor)
		if err != nil || cursor == "" {
			return result, false, err
		}
	}
	return nil, true, nil
}

func (s *Service) readSearchPage(ctx context.Context, plugin Plugin, operation string, arguments any, indexCursor string) (any, string, error) {
	indexOperation := ""
	switch plugin.Key + "/" + operation {
	case "notes/search":
		indexOperation = "rebuild"
	case "journal/find":
		indexOperation = "index"
	}
	if indexCursor != "" && indexOperation == "" {
		return nil, "", invalid
	}
	if indexCursor == "" {
		result, err := s.readTool(ctx, plugin, operation, arguments)
		if indexOperation == "" || broker.ErrorCode(err) != "plugin_index_not_ready" {
			return result, "", err
		}
	}
	indexArguments := map[string]any{}
	if indexCursor != "" {
		indexArguments["cursor"] = indexCursor
	}
	result, err := s.readTool(ctx, plugin, indexOperation, indexArguments)
	if err != nil {
		return nil, "", err
	}
	var progress struct {
		Complete   bool   `json:"complete"`
		NextCursor string `json:"nextCursor"`
	}
	if !decodeResult(result, &progress) || !progress.Complete && (progress.NextCursor == "" || progress.NextCursor == indexCursor) {
		return nil, "", modelUnavailable
	}
	if !progress.Complete {
		return nil, progress.NextCursor, nil
	}
	result, err = s.readTool(ctx, plugin, operation, arguments)
	return result, "", err
}

func referenceQuery(search ReferenceSearch) (operation string, archived bool, arguments map[string]any) {
	arguments = map[string]any{}
	if search.Cursor != "" {
		arguments["cursor"] = search.Cursor
	}
	switch search.PluginKey {
	case "notes":
		arguments["limit"] = 5
		if search.Query == "" {
			return "list", false, arguments
		}
		arguments["query"] = search.Query
		return "search", false, arguments
	case "tasks":
		arguments["collection"], arguments["query"], arguments["limit"] = "all", search.Query, 5
		return "query", false, arguments
	case "journal":
		if search.Query == "" {
			return "entries", false, arguments
		}
		arguments["query"] = search.Query
		return "find", false, arguments
	default:
		cursor, archived := strings.CutPrefix(search.Cursor, "archive:")
		arguments["archived"] = archived
		if cursor == "" {
			delete(arguments, "cursor")
		} else {
			arguments["cursor"] = cursor
		}
		return "list", archived, arguments
	}
}

type referenceHit struct {
	FileID    string `json:"fileId"`
	TaskID    string `json:"taskId"`
	EntryID   string `json:"entryId"`
	CapsuleID string `json:"capsuleId"`
	Title     string `json:"title"`
	Body      string `json:"body"`
	Preview   string `json:"preview"`
	Day       int    `json:"day"`
}

func (hit referenceHit) reference(plugin string) EntityReference {
	switch plugin {
	case "notes":
		return EntityReference{plugin, hit.FileID, clip(hit.Title, 180)}
	case "tasks":
		return EntityReference{plugin, hit.TaskID, clip(hit.Title, 180)}
	case "journal":
		return EntityReference{plugin, hit.EntryID, personalTitle(hit.Body, dateLabel(hit.Day))}
	default:
		return EntityReference{plugin, hit.CapsuleID, personalTitle(hit.Preview, "")}
	}
}
