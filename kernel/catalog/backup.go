package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/agent"
	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func (h *Host) snapshotAccess(ctx context.Context) bool {
	if agent.InvocationRequestID(ctx) != "" || agent.ExternalTransport(ctx) != "" {
		return false
	}
	transport, frontend := broker.Transport(ctx), platform.Frontend(ctx)
	return transport == "" || transport == "http" && h.backend == "docker" &&
		(frontend == "browser-desktop" || frontend == "browser-mobile")
}

func (h *Host) backupDefinitions() []broker.Definition {
	return []broker.Definition{
		{
			Descriptor: broker.Descriptor{OperationID: "platform.backup.snapshots", DomainOperationKey: "read", Available: h.snapshotAccess},
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				var request struct {
					Context string `json:"context"`
				}
				if contract.Decode(input, &request) != nil || request.Context != h.catalogContext {
					return nil, storage.ErrForbidden
				}
				if err := h.current(ctx); err != nil {
					return nil, err
				}
				snapshots, lastFailure, err := h.root.Snapshots()
				if err != nil {
					return nil, err
				}
				pin, _ := h.root.PinnedSnapshot(ctx)
				items := make([]map[string]any, 0, len(snapshots))
				for _, snapshot := range snapshots {
					item := map[string]any{"id": snapshot.ID, "kind": snapshot.Kind, "createdAt": snapshot.Created}
					if pin == snapshot {
						item["pinnedForUpdate"] = true
					}
					items = append(items, item)
				}
				return map[string]any{
					"formatVersion":      h.root.FormatVersion(),
					"snapshotsSupported": h.root.SnapshotsSupported(),
					"offline":            h.root.RecoveryOffline(),
					"lastFailure":        lastFailure,
					"items":              items,
				}, nil
			},
		},
		{
			Descriptor: broker.Descriptor{OperationID: "platform.backup.recover", DomainOperationKey: "write", Available: h.snapshotAccess},
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				var request struct {
					Context string `json:"context"`
					ID      string `json:"id"`
					Created int64  `json:"createdAt"`
				}
				if contract.Decode(input, &request) != nil || !contract.IsID(request.ID) || request.Created <= 0 {
					return nil, errors.New("invalid_argument")
				}
				if request.Context != h.catalogContext {
					return nil, storage.ErrForbidden
				}
				if err := h.write(ctx); err != nil {
					return nil, err
				}
				target, err := h.root.RestoreSnapshot(ctx, request.ID, request.Created)
				if err != nil {
					return nil, err
				}
				return map[string]string{"targetDir": target}, nil
			},
		},
		{
			Descriptor: broker.Descriptor{OperationID: "platform.backup.list", DomainOperationKey: "read",
				Description: "List archives in this workspace's backup directory.", InputSchema: json.RawMessage(agentEmpty)},
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				backupDir := filepath.Join(h.root.Path(), "backups")
				entries, err := os.ReadDir(backupDir)
				if err != nil && !errors.Is(err, os.ErrNotExist) {
					return nil, err
				}
				type BackupItem struct {
					Name      string `json:"name"`
					Path      string `json:"path"`
					SizeBytes int64  `json:"sizeBytes"`
					ModTime   int64  `json:"modTime"`
				}
				items := make([]BackupItem, 0)
				for _, e := range entries {
					if e.Type().IsRegular() && (strings.HasSuffix(e.Name(), ".zip") || strings.HasSuffix(e.Name(), ".tar.gz")) {
						info, err := e.Info()
						if err == nil {
							items = append(items, BackupItem{
								Name:      e.Name(),
								Path:      filepath.Join(backupDir, e.Name()),
								SizeBytes: info.Size(),
								ModTime:   info.ModTime().Unix(),
							})
						}
					}
				}
				return map[string]any{"items": items}, nil
			},
		},
		{
			Descriptor: broker.Descriptor{OperationID: "platform.backup.create", DomainOperationKey: "write",
				Description: "Create a ZIP of committed workspace data. Agent calls use the workspace backup directory.",
				InputSchema: json.RawMessage(`{"type":"object","properties":{"destination":{"type":"string"},"requestId":{"type":"string"}},"additionalProperties":false}`)},
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				if err := h.write(ctx); err != nil {
					return nil, err
				}
				var request struct {
					Destination string `json:"destination,omitempty"`
					RequestID   string `json:"requestId,omitempty"`
				}
				if len(input) > 0 && string(input) != "null" {
					if contract.Decode(input, &request) != nil {
						return nil, errors.New("invalid_argument")
					}
				}
				dest := request.Destination
				if operationID := agent.InvocationRequestID(ctx); operationID != "" {
					if dest != "" {
						return nil, storage.ErrForbidden
					}
					request.RequestID = operationID
				}
				if dest == "" {
					backupID := request.RequestID
					if backupID == "" {
						var err error
						backupID, err = contract.NewID()
						if err != nil {
							return nil, err
						}
					}
					if !contract.IsID(backupID) {
						return nil, errors.New("invalid_argument")
					}
					dest = filepath.Join(h.root.Path(), "backups", fmt.Sprintf("backup-%s.zip", backupID))
				}
				meta, err := h.root.CreateBackup(ctx, dest)
				if err != nil {
					return nil, err
				}
				return map[string]any{
					"backupId":    meta.BackupID,
					"dataSpaceId": meta.DataSpaceID,
					"createdAt":   meta.CreatedAt,
					"filesCount":  meta.FilesCount,
					"destination": dest,
				}, nil
			},
		},
		{
			Descriptor: broker.Descriptor{OperationID: "platform.backup.restore", DomainOperationKey: "write",
				Description: "Restore a managed ZIP by its backupName into a new recovery copy. The active workspace stays open.",
				InputSchema: json.RawMessage(`{"type":"object","properties":{"backupName":{"type":"string"},"requestId":{"type":"string"},"sourceBackup":{"type":"string"},"targetDir":{"type":"string"}},"additionalProperties":false}`)},
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				if err := h.write(ctx); err != nil {
					return nil, err
				}
				var request struct {
					SourceBackup string `json:"sourceBackup"`
					TargetDir    string `json:"targetDir"`
					BackupName   string `json:"backupName"`
					RequestID    string `json:"requestId"`
				}
				if contract.Decode(input, &request) != nil {
					return nil, errors.New("invalid_argument")
				}
				if operationID := agent.InvocationRequestID(ctx); operationID != "" {
					if request.SourceBackup != "" || request.TargetDir != "" {
						return nil, storage.ErrForbidden
					}
					request.RequestID = operationID
				}
				var restored storage.BackupMetadata
				var err error
				if request.BackupName != "" {
					if request.SourceBackup != "" || request.TargetDir != "" || !contract.IsID(request.RequestID) {
						return nil, errors.New("invalid_argument")
					}
					restored, request.TargetDir, err = h.root.PrepareManagedBackupRestore(ctx, request.BackupName, request.RequestID)
				} else {
					if request.SourceBackup == "" || request.TargetDir == "" || request.RequestID != "" {
						return nil, errors.New("invalid_argument")
					}
					restored, err = h.root.PrepareBackupRestore(ctx, request.SourceBackup, request.TargetDir)
				}
				if err != nil {
					return nil, err
				}
				return map[string]any{
					"restored":    true,
					"dataSpaceId": restored.DataSpaceID,
					"targetDir":   request.TargetDir,
				}, nil
			},
		},
	}
}
