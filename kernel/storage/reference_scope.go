package storage

import (
	"context"
	"database/sql"
	"encoding/hex"
	"maps"
	"slices"
	"sort"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

// ReferenceSourceSet is supplied by native composition after actual source registration.
type ReferenceSource struct {
	Publisher *Session
	Key       string
}
type ReferenceSourceSet struct {
	Sources  []ReferenceSource
	Identity string
	Current  func(context.Context) error
}
type ReferenceSourceFactory func(context.Context, string) (ReferenceSourceSet, error)

type scopedReferenceSource struct {
	publisher          *Session
	source             contract.PluginEntitySource
	domain, entityType string
}
type referenceScope struct {
	consumer *Session
	identity string
	sources  []scopedReferenceSource
	current  func(context.Context) error
}
type recordContextKey struct{}
type recordContext struct {
	session *Session
	scopes  map[string]*referenceScope
}

// PrepareRecordContext binds native source leases, never a guest-supplied JSON scope.
func (s *Session) PrepareRecordContext(ctx context.Context, types ...string) (context.Context, error) {
	if s.Current() != nil || !s.dataRead && !s.dataWrite {
		return nil, ErrForbidden
	}
	if s.dataPlan == nil {
		return ctx, nil
	}
	scopes := map[string]*referenceScope{}
	if previous, ok := ctx.Value(recordContextKey{}).(*recordContext); ok && previous.session == s {
		scopes = maps.Clone(previous.scopes)
	}
	for _, key := range types {
		plan := s.dataPlan.rows[key]
		if plan == nil || plan.spec.reference == nil || scopes[key] != nil {
			continue
		}
		if s.referenceSources == nil || !s.EntitySourcesAllowed() {
			return nil, ErrForbidden
		}
		selected, err := s.referenceSources(ctx, plan.spec.reference.intent)
		if err != nil {
			return nil, err
		}
		if len(selected.Identity) != 64 || selected.Current == nil {
			return nil, ErrForbidden
		}
		if _, err := hex.DecodeString(selected.Identity); err != nil {
			return nil, ErrForbidden
		}
		scope := &referenceScope{consumer: s, identity: selected.Identity, current: selected.Current}
		seen := map[string]bool{}
		for _, entry := range selected.Sources {
			publisher := entry.Publisher
			if publisher == nil || publisher.root != s.root || publisher.Current() != nil {
				return nil, ErrForbidden
			}
			var definition *contract.PluginEntitySource
			for i := range publisher.entitySources {
				if publisher.entitySources[i].Key == entry.Key {
					definition = &publisher.entitySources[i]
				}
			}
			if definition == nil || !slices.Contains(definition.Intents, plan.spec.reference.intent) || !slices.Contains(s.entityIntents, plan.spec.reference.intent) {
				return nil, ErrForbidden
			}
			unique := publisher.owner + "/" + entry.Key
			if seen[unique] {
				return nil, ErrForbidden
			}
			seen[unique] = true
			address := publisher.publishedEntityAddress(definition.Binding, "")
			scope.sources = append(scope.sources, scopedReferenceSource{publisher, *definition, address.OwnerDomainKey, address.EntityTypeKey})
		}
		if err := scope.check(ctx); err != nil {
			return nil, err
		}
		scopes[key] = scope
	}
	return context.WithValue(ctx, recordContextKey{}, &recordContext{s, scopes}), nil
}
func (s *Session) recordScope(ctx context.Context, plan *RowPlan) (*referenceScope, error) {
	if plan.spec.reference == nil {
		return nil, nil
	}
	selected, _ := ctx.Value(recordContextKey{}).(*recordContext)
	if selected == nil || selected.session != s || selected.scopes[plan.spec.key] == nil {
		return nil, ErrForbidden
	}
	scope := selected.scopes[plan.spec.key]
	return scope, scope.check(ctx)
}
func (s *Session) RecordContextCurrent(ctx context.Context) error {
	if err := s.Current(); err != nil {
		return err
	}
	if selected, ok := ctx.Value(recordContextKey{}).(*recordContext); ok && selected.session == s {
		for _, scope := range selected.scopes {
			if err := scope.check(ctx); err != nil {
				return err
			}
		}
	}
	return nil
}
func (scope *referenceScope) check(ctx context.Context) error {
	if scope == nil {
		return nil
	}
	if !scope.consumer.EntitySourcesAllowed() {
		return ErrForbidden
	}
	for _, source := range scope.sources {
		if err := source.publisher.Current(); err != nil {
			return err
		}
	}
	return scope.current(ctx)
}
func (scope *referenceScope) source(row map[string]any) (*scopedReferenceSource, error) {
	for i := range scope.sources {
		entry := &scope.sources[i]
		if row["source_provider"] == entry.publisher.owner && row["source_key"] == entry.source.Key && row["source_domain_key"] == entry.domain && row["source_entity_type_key"] == entry.entityType {
			return entry, nil
		}
	}
	return nil, ErrForbidden
}
func (scope *referenceScope) predicate() (string, []any, error) {
	values := make([]any, len(scope.sources))
	for i, entry := range scope.sources {
		values[i] = []any{entry.publisher.owner, entry.source.Key, entry.domain, entry.entityType}
	}
	encoded, err := contract.CanonicalJSON(values)
	return "json_array(r.source_provider,r.source_key,r.source_domain_key,r.source_entity_type_key) IN (SELECT value FROM json_each(?))", []any{string(encoded)}, err
}
func (scope *referenceScope) queryDomains(owner string) []string {
	domains := []string{owner}
	if scope != nil {
		for _, source := range scope.sources {
			if !slices.Contains(domains, source.domain) {
				domains = append(domains, source.domain)
			}
		}
	}
	sort.Strings(domains)
	return domains
}

func recordQueryVector(ctx context.Context, db *sql.Tx, domains []string) (map[string]map[string]any, error) {
	vector := make(map[string]map[string]any, len(domains))
	for _, domain := range domains {
		var epoch string
		var revision int64
		if err := db.QueryRowContext(ctx, "SELECT context_epoch,revision FROM domain_query_states WHERE domain_key=?", domain).Scan(&epoch, &revision); err != nil {
			return nil, err
		}
		if !contract.IsID(epoch) || revision < 0 || revision > maxSafeInteger {
			return nil, ErrIncompatible
		}
		vector[domain] = map[string]any{"epoch": epoch, "revision": revision}
	}
	return vector, nil
}
