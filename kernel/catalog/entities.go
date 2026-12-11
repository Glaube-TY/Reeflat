package catalog

import (
	"context"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"slices"
	"sort"
	"strings"
	"unicode/utf16"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type publishedSource struct {
	Provider string `json:"provider"`
	contract.PluginEntitySource
}
type entityCandidate struct {
	publisher *binding
	source    contract.PluginEntitySource
}

func (e entityCandidate) key() string { return e.publisher.record.Key() + "/" + e.source.Key }
func (h *Host) entityCaller(ctx context.Context) (*binding, error) {
	caller, _ := ctx.Value(pluginBindingKey{}).(*binding)
	if caller == nil || caller.host != h || !caller.session.EntitySourcesAllowed() {
		return nil, storage.ErrForbidden
	}
	if err := caller.current(ctx); err != nil {
		return nil, err
	}
	return caller, nil
}
func (h *Host) entityCandidates(ctx context.Context, caller *binding, intent string) ([]entityCandidate, string, error) {
	if err := caller.current(ctx); err != nil {
		return nil, "", err
	}
	h.mu.Lock()
	bindings := make([]*binding, 0, len(h.bindings))
	for _, b := range h.bindings {
		bindings = append(bindings, b)
	}
	h.mu.Unlock()
	candidates := []entityCandidate{}
	for _, b := range bindings {
		for _, source := range b.declaration.EntitySources {
			matches := slices.ContainsFunc(source.Intents, func(key string) bool {
				return slices.Contains(caller.declaration.EntitySourceIntents, key) && (intent == "" || intent == key)
			})
			if !matches {
				continue
			}
			if err := b.current(ctx); err != nil {
				return nil, "", runner.ErrUnavailable
			}
			candidates = append(candidates, entityCandidate{b, source})
		}
	}
	sort.Slice(candidates, func(i, j int) bool { return candidates[i].key() < candidates[j].key() })
	proof := make([]any, len(candidates))
	for i, entry := range candidates {
		proof[i] = []any{entry.key(), entry.publisher.record.Digest(), entry.publisher.session.RuntimeContext()}
	}
	encoded, err := contract.CanonicalJSON(proof)
	if err != nil {
		return nil, "", err
	}
	hash := sha256.Sum256(encoded)
	return candidates, hex.EncodeToString(hash[:]), nil
}
func (entry entityCandidate) admit(ctx context.Context) error {
	if err := entry.publisher.current(ctx); err != nil {
		return err
	}
	entry.publisher.busy.Add(1)
	defer entry.publisher.finishCall()
	if _, err := entry.publisher.runtime(ctx); err != nil {
		if ctx.Err() == nil && entry.publisher.record.Source() != storage.PluginBundled {
			entry.publisher.failRuntime()
		}
		return err
	}
	return entry.publisher.current(ctx)
}

type entityListArgs struct {
	Intent string  `json:"intent"`
	Limit  int     `json:"limit,omitempty"`
	Cursor *string `json:"cursor,omitempty"`
}
type entityCursor struct {
	Context string
	Intent  string
	State   string
	Limit   int
	After   string
}

func (h *Host) listEntitySources(ctx context.Context, input json.RawMessage) (any, error) {
	caller, err := h.entityCaller(ctx)
	if err != nil {
		return nil, err
	}
	var args entityListArgs
	if len(input) > 16*1024-512 || contract.Decode(input, &args) != nil {
		return nil, errors.New("invalid_argument")
	}
	if !slices.Contains(caller.declaration.EntitySourceIntents, args.Intent) {
		return nil, storage.ErrForbidden
	}
	limit := args.Limit
	if limit == 0 {
		limit = 5
	}
	if limit < 1 || limit > 8 {
		return nil, errors.New("invalid_argument")
	}
	var fields map[string]json.RawMessage
	_ = json.Unmarshal(input, &fields)
	if _, present := fields["limit"]; present && args.Limit == 0 {
		return nil, errors.New("invalid_argument")
	}
	entries, state, err := h.entityCandidates(ctx, caller, args.Intent)
	if err != nil {
		return nil, err
	}
	cursor := entityCursor{Context: caller.session.RuntimeContext(), Intent: args.Intent, State: state, Limit: limit}
	if args.Cursor != nil {
		if len(*args.Cursor) > 4096 {
			return nil, errors.New("invalid_argument")
		}
		encoded, err := base64.URLEncoding.Strict().DecodeString(*args.Cursor)
		var previous entityCursor
		if err != nil || contract.Decode(encoded, &previous) != nil || previous.Context != cursor.Context || previous.Intent != cursor.Intent || previous.State != cursor.State || previous.Limit != limit || !slices.ContainsFunc(entries, func(e entityCandidate) bool { return e.key() == previous.After }) {
			return nil, errors.New("invalid_argument")
		}
		cursor.After = previous.After
	}
	items := []publishedSource{}
	more := false
	for _, entry := range entries {
		if err := entry.admit(ctx); err != nil {
			return nil, err
		}
		if cursor.After != "" && entry.key() <= cursor.After {
			continue
		}
		if len(items) == limit {
			more = true
			continue
		}
		items = append(items, publishedSource{entry.publisher.record.Key(), entry.source})
	}
	var next *string
	if more {
		cursor.After = items[len(items)-1].Provider + "/" + items[len(items)-1].Key
		encoded, err := json.Marshal(cursor)
		if err != nil {
			return nil, err
		}
		value := base64.URLEncoding.EncodeToString(encoded)
		next = &value
	}
	current, err := h.entityScopeCheck(ctx, caller, args.Intent, state)
	if err != nil {
		return nil, err
	}
	result := map[string]any{"items": items, "nextCursor": next}
	encoded, err := contract.MarshalJSON(result)
	if err != nil || len(encoded) > 15*1024 {
		return nil, storage.ErrBodyTooLarge
	}
	return broker.CallEffect{Value: result, Current: func(ctx context.Context) error { return errors.Join(caller.current(ctx), current(ctx)) }}, nil
}

type entityTargetArgs struct {
	Provider  string `json:"provider"`
	SourceKey string `json:"sourceKey"`
	EntityID  string `json:"entityId"`
}

func (h *Host) resolveEntitySource(ctx context.Context, input json.RawMessage, describe, open bool) (any, error) {
	caller, err := h.entityCaller(ctx)
	if err != nil {
		return nil, err
	}
	var args entityTargetArgs
	if len(input) > 16*1024-512 || contract.Decode(input, &args) != nil || !contract.PluginKey(args.Provider) || !contract.PluginKey(args.SourceKey) || !contract.IsID(args.EntityID) {
		return nil, errors.New("invalid_argument")
	}
	entries, state, err := h.entityCandidates(ctx, caller, "")
	if err != nil {
		return nil, err
	}
	index := slices.IndexFunc(entries, func(e entityCandidate) bool {
		return e.publisher.record.Key() == args.Provider && e.source.Key == args.SourceKey
	})
	if index < 0 {
		return nil, runner.ErrUnavailable
	}
	entry := entries[index]
	if err := entry.admit(ctx); err != nil {
		return nil, err
	}
	snapshot, err := entry.publisher.session.ReadPublishedEntity(ctx, caller.session, args.SourceKey, args.EntityID)
	if err != nil {
		return nil, err
	}
	if open {
		if !slices.Contains(caller.declaration.RequiredCapabilities, "entities.open") {
			return nil, storage.ErrForbidden
		}
		if snapshot.Status != "available" {
			return nil, storage.ErrConflict
		}
		return h.openPublishedSource(ctx, caller, entry, args.EntityID, state)
	}
	result := map[string]any{"provider": args.Provider, "sourceKey": args.SourceKey, "kind": "entity", "sourceName": entry.source.Name, "address": snapshot.Address, "status": snapshot.Status, "canOpen": snapshot.Status == "available" && entry.source.Open != nil}
	if snapshot.Revision != nil {
		result["revision"] = *snapshot.Revision
	}
	if describe && snapshot.Status == "available" && entry.source.DescribeOperation != "" {
		encoded, err := contract.MarshalJSON(map[string]any{"id": args.EntityID})
		if err != nil {
			return nil, err
		}
		projection, err := entry.publisher.invoke(contract.WithReadOnly(ctx), entry.source.DescribeOperation, encoded)
		if err != nil {
			return nil, err
		}
		var title struct {
			Title    string `json:"title"`
			Revision int64  `json:"revision"`
		}
		bytes, err := contract.MarshalJSON(projection)
		if err != nil || contract.Decode(bytes, &title) != nil || title.Title == "" || len(utf16.Encode([]rune(title.Title))) > 512 || strings.ContainsRune(title.Title, 0) || !utf8.ValidString(title.Title) || snapshot.Revision == nil || title.Revision != *snapshot.Revision {
			return nil, runner.ErrUnavailable
		}
		var fields map[string]json.RawMessage
		if json.Unmarshal(bytes, &fields) != nil || len(fields) != 2 {
			return nil, runner.ErrUnavailable
		}
		after, err := entry.publisher.session.ReadPublishedEntity(ctx, caller.session, args.SourceKey, args.EntityID)
		if err != nil || after.Status != snapshot.Status || after.Revision == nil || *after.Revision != *snapshot.Revision {
			return nil, runner.ErrUnavailable
		}
		result["title"] = title.Title
	}
	current, err := h.entityScopeCheck(ctx, caller, "", state)
	if err != nil {
		return nil, err
	}
	return broker.CallEffect{Value: result, Current: func(ctx context.Context) error {
		return errors.Join(caller.current(ctx), entry.publisher.current(ctx), current(ctx))
	}}, nil
}
func (h *Host) entityDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "entities.list", DomainOperationKey: "read"}, Call: h.listEntitySources},
		{Descriptor: broker.Descriptor{OperationID: "entities.resolve", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			return h.resolveEntitySource(ctx, input, false, false)
		}},
		{Descriptor: broker.Descriptor{OperationID: "entities.describe", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			return h.resolveEntitySource(ctx, input, true, false)
		}},
		{Descriptor: broker.Descriptor{OperationID: "entities.open", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			return h.resolveEntitySource(ctx, input, false, true)
		}},
	}
}

func (h *Host) referenceSources(ctx context.Context, caller *binding, intent string) (storage.ReferenceSourceSet, error) {
	if caller == nil || !slices.Contains(caller.declaration.EntitySourceIntents, intent) {
		return storage.ReferenceSourceSet{}, storage.ErrForbidden
	}
	entries, state, err := h.entityCandidates(ctx, caller, intent)
	if err != nil {
		return storage.ReferenceSourceSet{}, err
	}
	sources := make([]storage.ReferenceSource, len(entries))
	for i, entry := range entries {
		if err := entry.admit(ctx); err != nil {
			return storage.ReferenceSourceSet{}, err
		}
		sources[i] = storage.ReferenceSource{Publisher: entry.publisher.session, Key: entry.source.Key}
	}
	current, err := h.entityScopeCheck(ctx, caller, intent, state)
	if err != nil {
		return storage.ReferenceSourceSet{}, err
	}
	return storage.ReferenceSourceSet{Sources: sources, Identity: state, Current: current}, nil
}

func (h *Host) entityScopeCheck(ctx context.Context, caller *binding, intent, state string) (func(context.Context) error, error) {
	current := func(ctx context.Context) error {
		_, now, err := h.entityCandidates(ctx, caller, intent)
		if err != nil || now != state {
			return runner.ErrUnavailable
		}
		return nil
	}
	if err := rememberSourceCheck(ctx, caller.session.RuntimeContext()+":"+intent+":"+state, current); err != nil {
		return nil, err
	}
	if err := current(ctx); err != nil {
		return nil, err
	}
	return current, nil
}
