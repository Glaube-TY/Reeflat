package storage

import (
	"context"
	"database/sql"
	"errors"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

func (s *Session) RuntimeContext() string     { return s.cursorContext }
func (s *Session) EntitySourcesAllowed() bool { return len(s.entityIntents) != 0 && s.Current() == nil }

type PublishedEntityAddress struct {
	DataClass      string `json:"dataClass"`
	OwnerDomainKey string `json:"ownerDomainKey"`
	EntityTypeKey  string `json:"entityTypeKey"`
	EntityID       string `json:"entityId"`
}
type PublishedEntitySnapshot struct {
	Address  PublishedEntityAddress `json:"address"`
	Status   string                 `json:"status"`
	Revision *int64                 `json:"revision,omitempty"`
}

// ReadPublishedEntity derives a metadata-only grant from two actual selected installations.
func (publisher *Session) ReadPublishedEntity(ctx context.Context, consumer *Session, sourceKey, id string) (PublishedEntitySnapshot, error) {
	if consumer == nil || consumer.root != publisher.root {
		return PublishedEntitySnapshot{}, ErrForbidden
	}
	r := publisher.root
	r.mu.Lock()
	defer r.mu.Unlock()
	if !consumer.EntitySourcesAllowed() || publisher.Current() != nil {
		return PublishedEntitySnapshot{}, ErrForbidden
	}
	var source *contract.PluginEntitySource
	for i := range publisher.entitySources {
		if publisher.entitySources[i].Key == sourceKey {
			source = &publisher.entitySources[i]
		}
	}
	if source == nil || !slices.ContainsFunc(source.Intents, func(intent string) bool { return slices.Contains(consumer.entityIntents, intent) }) {
		return PublishedEntitySnapshot{}, ErrForbidden
	}
	if !contract.IsID(id) {
		return PublishedEntitySnapshot{}, errors.New("invalid_argument")
	}
	tx, err := r.db["state"].BeginTx(ctx, &sql.TxOptions{ReadOnly: true})
	if err != nil {
		return PublishedEntitySnapshot{}, err
	}
	defer tx.Rollback()
	if err := r.guardState(ctx, tx); err != nil {
		return PublishedEntitySnapshot{}, err
	}
	result, err := publisher.publishedEntity(ctx, tx, *source, id)
	if err != nil {
		return PublishedEntitySnapshot{}, err
	}
	if !consumer.EntitySourcesAllowed() || publisher.Current() != nil {
		return PublishedEntitySnapshot{}, ErrForbidden
	}
	if err := r.guardState(ctx, tx); err != nil {
		return PublishedEntitySnapshot{}, err
	}
	return result, tx.Commit()
}

func (publisher *Session) publishedEntityAddress(binding contract.PluginEntityBinding, id string) PublishedEntityAddress {
	if binding.Kind == "files" || !publisher.hasTypedRecord(binding.TypeKey) {
		return PublishedEntityAddress{"platform", "platform", "managed-file", id}
	}
	return PublishedEntityAddress{"module", publisher.owner, binding.TypeKey, id}
}

func (publisher *Session) publishedEntity(ctx context.Context, tx *sql.Tx, source contract.PluginEntitySource, id string) (PublishedEntitySnapshot, error) {
	result := PublishedEntitySnapshot{Address: publisher.publishedEntityAddress(source.Binding, id), Status: "missing"}
	var revision int64
	if result.Address.DataClass == "platform" {
		file, err := publisher.publishedEntityFile(ctx, tx, source.Binding, id)
		if errors.Is(err, ErrNotFound) {
			return result, nil
		}
		if err != nil {
			return PublishedEntitySnapshot{}, err
		}
		revision = file.control.ExpectedRevision + 1
		result.Status = "available"
		if file.control.ContentDeleted {
			result.Status = "deleted"
		}
		result.Revision = &revision
	} else {
		plan, err := publisher.dataRowPlan(source.Binding.TypeKey)
		if err != nil {
			return PublishedEntitySnapshot{}, err
		}
		if err := publisher.root.requireNoSharedConflict(ctx, tx, publisher.owner+":"+plan.spec.key, id); err != nil {
			return PublishedEntitySnapshot{}, err
		}
		row, err := publisher.ownedDataRow(ctx, tx, plan, id)
		if err != nil {
			return PublishedEntitySnapshot{}, err
		}
		if row != nil {
			revision, _ = sqlInteger(row["revision"])
			result.Status = "available"
			if row["deleted_at"] != nil {
				result.Status = "deleted"
			}
			result.Revision = &revision
		}
	}
	return result, nil
}

func (publisher *Session) publishedEntityFile(ctx context.Context, tx *sql.Tx, binding contract.PluginEntityBinding, id string) (*fileRecord, error) {
	if binding.Kind == "files" {
		if err := publisher.allowed(false); err != nil {
			return nil, err
		}
		file, err := publisher.fileRecord(ctx, tx, "f.file_id=? AND v.revision=f.revision", id)
		if err == nil && !slices.Contains(binding.Extensions, file.control.Extension) {
			return nil, ErrNotFound
		}
		return file, err
	}
	if binding.Kind != "records" || !publisher.DataReadAllowed() || !flexibleTypeKey(binding.TypeKey) {
		return nil, ErrForbidden
	}
	path := publisher.flexibleTypePrefix(binding.TypeKey) + id + ".json"
	r := publisher.root
	// Identify the plugin and collection before consulting conflict state for the UUID.
	file, err := r.managedFileRecord(ctx, tx, "platform", "f.file_id=? AND f.logical_path=? AND v.revision=f.revision", id, path)
	if err != nil {
		return nil, err
	}
	if file.control.Extension != "json" {
		return nil, ErrIncompatible
	}
	if err := r.requireConflictFile(ctx, tx, "platform", id); err != nil {
		return nil, err
	}
	if err := r.requireSyncFileVisible(ctx, tx, id); err != nil {
		return nil, err
	}
	return file, nil
}
