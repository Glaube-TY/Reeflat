package catalog

import (
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"slices"
	"strconv"
	"strings"
	"unicode/utf16"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type managedSearchSource struct {
	contract.PluginSearchSource
	*storage.SearchSourceAccess
}

type searchSourceRef struct {
	PluginKey string `json:"pluginKey"`
	SourceKey string `json:"sourceKey"`
	Grant     string `json:"grant"`
}

type searchQuery struct {
	searchSourceRef
	Query    string `json:"query"`
	Limit    int    `json:"limit"`
	Cursor   string `json:"cursor,omitempty"`
	Locale   string `json:"locale,omitempty"`
	EntityID string `json:"entityId,omitempty"`
	Version  string `json:"version,omitempty"`
}

type searchItem struct {
	ID      string `json:"id"`
	Title   string `json:"title"`
	Field   string `json:"field"`
	Snippet string `json:"snippet,omitempty"`
	Version string `json:"version"`
}

type searchPage struct {
	Items      []searchItem `json:"items"`
	NextCursor string       `json:"nextCursor,omitempty"`
	Preparing  bool         `json:"preparing,omitempty"`
}

func (h *Host) searchDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "platform.search.query", DomainOperationKey: "read"}, Call: h.searchContent(false)},
		{Descriptor: broker.Descriptor{OperationID: "platform.search.resolve", DomainOperationKey: "read"}, Call: h.searchContent(true)},
		{Descriptor: broker.Descriptor{OperationID: "platform.search.enable", DomainOperationKey: "write"}, Call: h.enableSearch},
	}
}

func (h *Host) searchBinding(ctx context.Context, ref searchSourceRef) (*binding, error) {
	if !mobileFrontend(ctx) || !contract.IsID(viewClient(ctx)) || ctx.Value(pluginBindingKey{}) != nil || ctx.Value(dialogSurfaceKey{}) != nil {
		return nil, storage.ErrForbidden
	}
	if !contract.PluginKey(ref.PluginKey) || !contract.PluginKey(ref.SourceKey) || len(ref.Grant) != 64 {
		return nil, errors.New("invalid_argument")
	}
	h.mu.Lock()
	b := h.bindings[ref.PluginKey]
	h.mu.Unlock()
	if b == nil || b.current(ctx) != nil {
		return nil, storage.ErrForbidden
	}
	return b, nil
}

func (b *binding) searchSource(ctx context.Context, key, grant string, enabled *bool) (managedSearchSource, contract.PluginEntitySource, error) {
	declaration := b.declaration
	for _, source := range declaration.SearchSources {
		if source.Key != key {
			continue
		}
		entity, found := declaration.EntitySource(source.EntitySourceKey)
		read, declared := declaration.Operation(source.ReadOperation)
		if !found || entity.Open == nil || !declared || read.DomainOperationKey != "read" || read.HostedCollection != nil {
			break
		}
		open, exists := declaration.Operation(entity.Open.OperationKey)
		if !exists || !b.host.supports(ctx, declaration.Environments, source.Environments, read.Environments, open.Environments) {
			break
		}
		public := slices.ContainsFunc(declaration.ProvidedAPIs, func(api contract.PluginAPI) bool {
			return slices.Contains(api.Operations, open.Key)
		})
		if !slices.ContainsFunc(declaration.Views, func(view contract.PluginView) bool {
			return view.Key == entity.Open.ViewKey && supportsMount(view, "mobilePrimary") && b.host.supports(ctx, view.Environments) && (public || slices.Contains(view.Operations, open.Key))
		}) {
			break
		}
		if entity.Binding.Kind == "files" {
			if allowed, _ := b.session.Capabilities(); !allowed {
				break
			}
		} else if !b.session.DataReadAllowed() {
			break
		}
		access, err := b.session.SearchAccess(ctx, key, grant, enabled)
		return managedSearchSource{source, &access}, entity, err
	}
	return managedSearchSource{}, contract.PluginEntitySource{}, storage.ErrForbidden
}

func (h *Host) enableSearch(ctx context.Context, input json.RawMessage) (any, error) {
	var request struct {
		searchSourceRef
		Enabled *bool `json:"enabled"`
	}
	var fields map[string]json.RawMessage
	if contract.Decode(input, &request) != nil || request.Enabled == nil || json.Unmarshal(input, &fields) != nil || len(fields) != 4 ||
		fields["pluginKey"] == nil || fields["sourceKey"] == nil || fields["grant"] == nil || fields["enabled"] == nil {
		return nil, errors.New("invalid_argument")
	}
	if err := h.write(ctx); err != nil {
		return nil, err
	}
	b, err := h.searchBinding(ctx, request.searchSourceRef)
	if err != nil {
		return nil, err
	}
	source, _, err := b.searchSource(ctx, request.SourceKey, request.Grant, request.Enabled)
	return source, err
}

func boundedSearchText(value string, maximum int) bool {
	return strings.TrimSpace(value) != "" && !strings.ContainsRune(value, 0) && len(utf16.Encode([]rune(value))) <= maximum
}

func decodeSearchQuery(input json.RawMessage, resolve bool) (searchQuery, error) {
	var query searchQuery
	var fields map[string]json.RawMessage
	if len(input) > 16384 || contract.Decode(input, &query) != nil || json.Unmarshal(input, &fields) != nil {
		return query, errors.New("invalid_argument")
	}
	for key, value := range fields {
		if string(value) == "null" || !slices.Contains([]string{"pluginKey", "sourceKey", "grant", "query", "locale", "limit", "cursor", "entityId", "version"}, key) {
			return query, errors.New("invalid_argument")
		}
	}
	query.Query = strings.TrimSpace(query.Query)
	if fields["locale"] == nil {
		query.Locale = "zh"
	}
	if !boundedSearchText(query.Query, 256) || query.Locale != "zh" && query.Locale != "en" {
		return query, errors.New("invalid_argument")
	}
	if resolve {
		if fields["limit"] != nil || fields["cursor"] != nil || !contract.IsID(query.EntityID) || !boundedSearchText(query.Version, 256) {
			return query, errors.New("invalid_argument")
		}
		query.Limit = 1
	} else if fields["entityId"] != nil || fields["version"] != nil || query.Limit < 1 || query.Limit > 20 {
		return query, errors.New("invalid_argument")
	}
	query.Limit = min(query.Limit, 5)
	return query, nil
}

func (h *Host) searchCursor(ctx context.Context, query searchQuery, cursor string) string {
	mac := hmac.New(sha256.New, []byte(h.searchKey))
	mac.Write([]byte(strings.Join([]string{viewClient(ctx), query.Grant, query.Query, query.Locale, strconv.Itoa(query.Limit), cursor}, "\x00")))
	return base64.RawURLEncoding.EncodeToString(mac.Sum(nil)) + "." + cursor
}

func (h *Host) searchContent(resolve bool) func(context.Context, json.RawMessage) (any, error) {
	return func(ctx context.Context, input json.RawMessage) (any, error) {
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		query, err := decodeSearchQuery(input, resolve)
		if err != nil {
			return nil, err
		}
		b, err := h.searchBinding(ctx, query.searchSourceRef)
		if err != nil {
			return nil, err
		}
		source, entity, err := b.searchSource(ctx, query.SourceKey, query.Grant, nil)
		if err != nil || !source.Enabled {
			return nil, storage.ErrForbidden
		}
		current := func(now context.Context) error {
			if err := ctx.Err(); err != nil {
				return err
			}
			if err := b.current(now); err != nil {
				return err
			}
			_, err := b.session.SearchAccess(now, source.Key, source.Grant, nil)
			return err
		}
		args := map[string]any{"query": query.Query, "limit": query.Limit, "locale": query.Locale}
		if resolve {
			args["entityId"] = query.EntityID
		} else if query.Cursor != "" {
			_, cursor, ok := strings.Cut(query.Cursor, ".")
			if !ok || cursor == "" || !hmac.Equal([]byte(query.Cursor), []byte(h.searchCursor(ctx, query, cursor))) {
				return nil, storage.ErrConflict
			}
			args["cursor"] = cursor
		}
		scope := broker.WithCurrent(broker.WithSearchQuery(ctx, entity.Binding), current)
		pagedResolve := resolve && query.PluginKey == "notes" && source.ReadOperation == "search"
		if query.PluginKey == "notes" {
			var release func()
			scope, release = b.session.WithVerifiedFileReads(scope)
			defer release()
		}
		if pagedResolve {
			args["cursor"] = "resolve"
		}
		var page searchPage
		var versions map[string]string
		for turn := 0; ; turn++ {
			if err := current(ctx); err != nil {
				return nil, err
			}
			encoded, err := json.Marshal(args)
			if err != nil {
				return nil, err
			}
			result, err := b.invoke(scope, source.ReadOperation, encoded)
			if ctx.Err() != nil {
				return nil, ctx.Err()
			}
			if err != nil {
				return nil, err
			}
			if err := current(ctx); err != nil {
				return nil, err
			}
			page, versions, err = source.decodePage(result, query.Limit)
			if err != nil {
				return nil, err
			}
			if !pagedResolve || page.NextCursor == "" || len(versions) != 0 {
				break
			}
			if turn >= 2559 || !page.Preparing || args["cursor"] == page.NextCursor {
				return nil, storage.ErrConflict
			}
			args["cursor"] = page.NextCursor
		}
		if resolve && versions[query.EntityID] != query.Version {
			return nil, storage.ErrConflict
		}
		if len(versions) > 0 {
			if err := ctx.Err(); err != nil {
				return nil, err
			}
			if err := b.session.VerifySearchEntities(ctx, entity.Key, versions); err != nil {
				return nil, err
			}
		}
		if resolve {
			open := entity.Open
			target := map[string]any{"moduleKey": query.PluginKey, "viewKey": open.ViewKey, "focus": open.Focus, "detail": ViewNavigationDetail{OperationKey: open.OperationKey, EntityID: query.EntityID}}
			return broker.CallEffect{Value: target, Current: current}, nil
		}
		if page.NextCursor != "" {
			page.NextCursor = h.searchCursor(ctx, query, page.NextCursor)
		}
		return broker.CallEffect{Value: page, Current: current}, nil
	}
}

func (source managedSearchSource) decodePage(result any, limit int) (searchPage, map[string]string, error) {
	var page searchPage
	raw, ok := result.(json.RawMessage)
	if !ok || contract.Decode(raw, &page) != nil || page.Items == nil || len(page.Items) > limit || len(page.NextCursor) > 4096 || strings.ContainsRune(page.NextCursor, 0) {
		return searchPage{}, nil, runner.ErrUnavailable
	}
	versions := make(map[string]string, len(page.Items))
	items := page.Items[:0]
	for _, item := range page.Items {
		if !contract.IsID(item.ID) || !slices.Contains(source.Fields, item.Field) || !boundedSearchText(item.Title, 1024) || !boundedSearchText(item.Version, 256) || item.Snippet != "" && !boundedSearchText(item.Snippet, 512) {
			return searchPage{}, nil, runner.ErrUnavailable
		}
		if version, seen := versions[item.ID]; seen {
			if version != item.Version {
				return searchPage{}, nil, storage.ErrConflict
			}
			continue
		}
		items = append(items, item)
		versions[item.ID] = item.Version
	}
	page.Items = items
	return page, versions, nil
}
