package storage

import (
	"context"
	"crypto/ed25519"
	"crypto/sha256"
	"database/sql"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type SyncMaintenanceMember struct {
	DeviceID     string `json:"deviceId"`
	Generation   string `json:"generation"`
	Platform     string `json:"platform"`
	State        string `json:"state"`
	PositionHash string `json:"positionHash,omitempty"`
}

type SyncDifferenceSummary struct {
	ID       string `json:"id"`
	DeviceID string `json:"deviceId"`
	Count    int    `json:"count"`
	Hash     string `json:"hash"`
}

type SyncMaintenance struct {
	syncv1.MaintenanceSeal
	Role     string                  `json:"role"`
	Epoch    string                  `json:"epoch"`
	Protocol int                     `json:"protocol"`
	Members  []SyncMaintenanceMember `json:"members"`
	Imports  []SyncDifferenceSummary `json:"imports"`
}

type SyncMaintenanceReview struct {
	SyncMaintenance
	Pending   int  `json:"pending"`
	Unknown   int  `json:"unknown"`
	Conflicts int  `json:"conflicts"`
	Drafts    int  `json:"drafts"`
	CanManage bool `json:"canManage"`
}

func readSyncDecision(ctx context.Context, db stateReader, epoch string) (SyncMaintenance, error) {
	var decision SyncMaintenance
	var body string
	err := db.QueryRowContext(ctx, "SELECT value FROM plugin_metadata WHERE plugin_key='platform' AND setting_key=?", "sync-maintenance:"+epoch).Scan(&body)
	if errors.Is(err, sql.ErrNoRows) {
		return SyncMaintenance{Epoch: epoch, Protocol: syncv1.CurrentProtocol, Members: []SyncMaintenanceMember{}, Imports: []SyncDifferenceSummary{}, MaintenanceSeal: syncv1.MaintenanceSeal{Stage: "pending"}}, nil
	}
	if err != nil {
		return decision, err
	}
	if contract.Decode([]byte(body), &decision) != nil || decision.Epoch != epoch || decision.Protocol != syncv1.CurrentProtocol || decision.Role != "hub" && decision.Role != "client" || decision.Stage != "active" && decision.Stage != "sealed" && decision.Stage != "retired" || decision.Stage != "retired" && (!contract.IsID(decision.DecisionID) || !syncv1.ValidDigest(decision.SealHash)) {
		return decision, ErrIncompatible
	}
	return decision, nil
}

func writeSyncDecision(ctx context.Context, tx *sql.Tx, decision SyncMaintenance) error {
	body, err := json.Marshal(decision)
	if err != nil {
		return err
	}
	_, err = tx.ExecContext(ctx, "INSERT INTO plugin_metadata(plugin_key,setting_key,value) VALUES('platform',?,?) ON CONFLICT(plugin_key,setting_key) DO UPDATE SET value=excluded.value", "sync-maintenance:"+decision.Epoch, string(body))
	return err
}

func (r *Root) checkSyncWrite(ctx context.Context, tx *sql.Tx, epoch string) error {
	if epoch == "" {
		return nil
	}
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil || binding == nil {
		return err
	}
	if binding.Epoch != epoch {
		return ErrConflict
	}
	decision, err := readSyncDecision(ctx, tx, epoch)
	if err != nil {
		return err
	}
	if decision.Stage != "active" || decision.Role != binding.Role {
		return ErrSyncSwitchPending
	}
	return nil
}

func (r *Root) SyncHubMember(ctx context.Context, device string) (syncv1.Member, error) {
	member, err := r.SyncMember(ctx, device)
	if err != nil {
		return member, err
	}
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil || binding == nil || binding.Role != "hub" {
		return syncv1.Member{}, ErrForbidden
	}
	decision, err := readSyncDecision(ctx, r.db["state"], binding.Epoch)
	if err != nil {
		return syncv1.Member{}, err
	}
	for _, record := range decision.Members {
		if record.DeviceID == device && record.State == "retired" {
			return member, syncv1.ErrMemberRetired
		}
	}
	return member, nil
}

func (r *Root) validateHubAdministrator(ctx context.Context, epoch string) error {
	member, err := r.readSyncMember(ctx, r.db["core"], epoch, r.localDeviceID)
	if err != nil || member.Revoked {
		return ErrForbidden
	}
	key, err := base64.RawURLEncoding.Strict().DecodeString(member.PublicKey)
	if err != nil || len(key) != ed25519.PublicKeySize {
		return ErrForbidden
	}
	message := []byte("reeflat-workspace-sync:1:authority\n" + r.spaceID + "\n" + epoch + "\n" + member.Generation)
	signature, err := r.signSyncBytes(ctx, message)
	if err != nil || !ed25519.Verify(key, message, signature) {
		return ErrForbidden
	}
	return nil
}

func (r *Root) ReviewSyncMaintenance(ctx context.Context) (SyncMaintenanceReview, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	var result SyncMaintenanceReview
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil {
		return result, err
	}
	if binding == nil {
		result.Role, result.Protocol, result.Stage = "none", syncv1.CurrentProtocol, "active"
		result.Members, result.Imports = []SyncMaintenanceMember{}, []SyncDifferenceSummary{}
		return result, nil
	}
	result.SyncMaintenance, err = readSyncDecision(ctx, r.db["state"], binding.Epoch)
	if err != nil {
		return result, err
	}
	result.Role = binding.Role
	review, err := r.syncSwitchReview(ctx)
	if err != nil {
		return result, err
	}
	result.Pending, result.Unknown, result.Conflicts, result.Drafts = review.Pending, review.Unknown, review.Conflicts, review.Drafts
	result.CanManage = binding.Role == "hub" && r.validateHubAdministrator(ctx, binding.Epoch) == nil
	return result, nil
}

func (r *Root) mutateSyncDecision(ctx context.Context, role, epoch string, work func(*sql.Tx, *SyncMaintenance, SyncSwitchReview) error) (result error) {
	if contract.IsReadOnly(ctx) || r.recoveryOffline || !contract.IsID(epoch) {
		return ErrForbidden
	}
	var activated bool
	defer func() {
		if result == nil && activated {
			result = r.ensureMobileHome(ctx)
		}
	}()
	if err := r.beginSharedWrite(ctx); err != nil {
		return err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil {
		return err
	}
	if binding == nil || binding.Role != role || binding.Epoch != epoch {
		return ErrForbidden
	}
	review, err := r.syncSwitchReview(ctx)
	if err != nil {
		return err
	}
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := r.guardState(ctx, tx); err != nil {
		return err
	}
	decision, err := readSyncDecision(ctx, tx, epoch)
	if err != nil {
		return err
	}
	if decision.Role != "" && decision.Role != role {
		return ErrIncompatible
	}
	decision.Role = role
	previousStage := decision.Stage
	previous, _ := json.Marshal(decision)
	if err := work(tx, &decision, review); err != nil {
		return err
	}
	next, err := json.Marshal(decision)
	if err != nil || string(previous) == string(next) {
		return err
	}
	if err := writeSyncDecision(ctx, tx, decision); err != nil {
		return err
	}
	activated = role == "hub" && previousStage != "active" && decision.Stage == "active"
	return r.commitSharedState(tx)
}

func syncPositionHash(ctx context.Context, db stateReader, space, epoch string, sequence syncv1.Sequence) (string, error) {
	hash := sha256.New()
	fmt.Fprintf(hash, "reeflat-workspace-sync:1:seal\n%s\n%s\n%d\n", space, epoch, sequence)
	rows, err := db.QueryContext(ctx, "SELECT domain,type,entity_id,revision,deleted,tombstone_stamp,fields,opaque,blobs,conflicts FROM sync_entity_clock ORDER BY domain,type,entity_id")
	if err != nil {
		return "", err
	}
	defer rows.Close()
	for rows.Next() {
		var domain, kind, entity string
		var revision, deleted int64
		var tombstone, fields, opaque, blobs, conflicts []byte
		if err := rows.Scan(&domain, &kind, &entity, &revision, &deleted, &tombstone, &fields, &opaque, &blobs, &conflicts); err != nil {
			return "", err
		}
		fmt.Fprintf(hash, "%s:%s:%s:%d:%d\n", domain, kind, entity, revision, deleted)
		for _, part := range [][]byte{tombstone, fields, opaque, blobs, conflicts} {
			switch string(part) {
			case "null", "[]", "{}":
				part = nil
			}
			fmt.Fprintf(hash, "%d:", len(part))
			hash.Write(part)
		}
	}
	return hex.EncodeToString(hash.Sum(nil)), rows.Err()
}

func (r *Root) sealHubPosition(ctx context.Context, tx *sql.Tx, decision *SyncMaintenance, review SyncSwitchReview, admitting string) error {
	if decision.Stage != "pending" {
		return nil
	}
	if review.Unknown != 0 || review.Pending != 0 || review.Conflicts != 0 {
		return ErrSyncSwitchUnsettled
	}
	if err := r.validateHubAdministrator(ctx, decision.Epoch); err != nil {
		return err
	}
	var latest, floor, count syncv1.Sequence
	if err := tx.QueryRowContext(ctx, "SELECT visible_seq,latest_seq,floor_seq FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, decision.Epoch).Scan(&decision.SealSeq, &latest, &floor); err != nil {
		return err
	}
	if err := tx.QueryRowContext(ctx, "SELECT count(*) FROM hub_sync_log WHERE server_seq>? AND server_seq<=? AND published=1", floor, latest).Scan(&count); err != nil {
		return err
	}
	if latest != decision.SealSeq || latest-floor != count {
		return ErrSyncSwitchUnsettled
	}
	members, err := r.SyncMembers(ctx, decision.Epoch)
	if err != nil {
		return err
	}
	decision.DecisionID, err = contract.NewID()
	if err != nil {
		return err
	}
	decision.SealHash, err = syncPositionHash(ctx, tx, r.spaceID, decision.Epoch, latest)
	if err != nil {
		return err
	}
	for _, member := range members {
		if member.Revoked || member.Current || member.DeviceID == admitting {
			continue
		}
		decision.Members = append(decision.Members, SyncMaintenanceMember{DeviceID: member.DeviceID, Generation: member.Generation, Platform: member.Platform, State: "waiting"})
	}
	decision.Stage = "sealed"
	if len(decision.Members) == 0 {
		decision.Stage = "active"
	}
	return nil
}

func (decision *SyncMaintenance) ready() bool {
	for _, member := range decision.Members {
		if member.State != "confirmed" && member.State != "retired" {
			return false
		}
	}
	return true
}

func (r *Root) ChangeSyncMaintenance(ctx context.Context, epoch, action, decisionID, device string) error {
	return r.mutateSyncDecision(ctx, "hub", epoch, func(tx *sql.Tx, decision *SyncMaintenance, review SyncSwitchReview) error {
		if action == "seal" {
			return r.sealHubPosition(ctx, tx, decision, review, "")
		}
		if decision.Stage != "sealed" || decisionID != decision.DecisionID {
			return ErrConflict
		}
		if err := r.validateHubAdministrator(ctx, epoch); err != nil {
			return err
		}
		switch action {
		case "retire":
			for index, member := range decision.Members {
				if member.DeviceID == device && member.State == "waiting" && device != r.localDeviceID {
					decision.Members[index].State = "retired"
					return nil
				}
			}
			return ErrConflict
		case "activate":
			if !decision.ready() || review.Pending+review.Unknown+review.Conflicts != 0 {
				return ErrSyncSwitchUnsettled
			}
			hash, err := syncPositionHash(ctx, tx, r.spaceID, epoch, decision.SealSeq)
			if err != nil {
				return err
			}
			if hash != decision.SealHash {
				return ErrConflict
			}
			decision.Stage = "active"
			return nil
		}
		return ErrForbidden
	})
}

func (r *Root) SealSyncMember(ctx context.Context, epoch, device, generation string, after syncv1.Sequence, position *syncv1.MaintenancePosition, admitting bool) (syncv1.MaintenanceSeal, error) {
	var seal syncv1.MaintenanceSeal
	err := r.mutateSyncDecision(ctx, "hub", epoch, func(tx *sql.Tx, decision *SyncMaintenance, review SyncSwitchReview) error {
		member, err := r.readSyncMember(ctx, r.db["core"], epoch, device)
		if err != nil || member.Revoked || member.Generation != generation || device == r.localDeviceID {
			return &syncv1.ProtocolError{Status: 403, Code: "device_revoked"}
		}
		var newcomer string
		if admitting {
			newcomer = device
		}
		if err := r.sealHubPosition(ctx, tx, decision, review, newcomer); err != nil {
			return err
		}
		if position != nil && position.DecisionID != "" && position.DecisionID != decision.DecisionID {
			return &syncv1.ProtocolError{Status: 409, Code: "epoch_mismatch"}
		}
		for i, record := range decision.Members {
			if record.DeviceID != device {
				continue
			}
			if record.State == "retired" {
				return &syncv1.ProtocolError{Status: 403, Code: "device_retired", Details: decision.MaintenanceSeal}
			}
			if record.Generation != generation && decision.Stage != "active" {
				return ErrConflict
			}
			if record.State == "waiting" && position != nil && position.Ready && position.DecisionID == decision.DecisionID && position.SealHash == decision.SealHash && position.PositionHash == decision.SealHash && after == decision.SealSeq {
				decision.Members[i].State = "confirmed"
				decision.Members[i].PositionHash = position.PositionHash
				if decision.ready() && review.Unknown+review.Pending+review.Conflicts == 0 {
					hash, err := syncPositionHash(ctx, tx, r.spaceID, epoch, decision.SealSeq)
					if err != nil {
						return err
					}
					if hash != decision.SealHash {
						return ErrConflict
					}
					decision.Stage = "active"
				}
			}
		}
		seal = decision.MaintenanceSeal
		seal.MemberGeneration = generation
		if position != nil && position.RequestID != "" {
			if !contract.IsID(position.RequestID) || !syncv1.ValidDigest(position.RequestHash) {
				return ErrForbidden
			}
			seal.Receipt, err = r.syncReceipt(ctx, tx, device, position.RequestID, position.RequestHash)
			if err != nil {
				return err
			}
		}
		return nil
	})
	return seal, err
}

func (r *Root) SyncMaintenancePosition(ctx context.Context, epoch string, after syncv1.Sequence) (*syncv1.MaintenancePosition, error) {
	if epoch == "" {
		return nil, nil
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil || binding == nil || binding.Role != "client" || binding.Epoch != epoch {
		return nil, err
	}
	decision, err := readSyncDecision(ctx, r.db["state"], epoch)
	if err != nil {
		return nil, err
	}
	if decision.Stage == "retired" {
		return nil, &syncv1.ProtocolError{Status: 403, Code: "device_retired"}
	}
	position := &syncv1.MaintenancePosition{DecisionID: decision.DecisionID, SealHash: decision.SealHash}
	if decision.Stage == "active" {
		position.Ready = true
		return position, nil
	}
	review, err := r.syncSwitchReview(ctx)
	if err != nil {
		return nil, err
	}
	if review.Unknown > 0 {
		err = r.db["state"].QueryRowContext(ctx, "SELECT request_id,body_sha256 FROM sync_outbox WHERE epoch=? AND status='sent' ORDER BY local_order LIMIT 1", epoch).Scan(&position.RequestID, &position.RequestHash)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return nil, err
		}
	}
	position.Ready = review.Pending+review.Unknown+review.Conflicts == 0
	if position.Ready && decision.Stage == "sealed" && after == decision.SealSeq {
		position.PositionHash, err = syncPositionHash(ctx, r.db["state"], r.spaceID, epoch, after)
		if err != nil {
			return nil, err
		}
	}
	return position, nil
}

func (r *Root) AcceptSyncSeal(ctx context.Context, epoch string, seal syncv1.MaintenanceSeal) error {
	if !contract.IsID(seal.MemberGeneration) || !contract.IsID(seal.DecisionID) || !syncv1.ValidDigest(seal.SealHash) || seal.SealSeq < 0 || seal.Stage != "sealed" && seal.Stage != "active" {
		return ErrIncompatible
	}
	seal.Receipt = nil
	return r.mutateSyncDecision(ctx, "client", epoch, func(tx *sql.Tx, decision *SyncMaintenance, review SyncSwitchReview) error {
		if decision.Stage == "retired" || decision.Stage == "active" && seal.Stage != "active" {
			return ErrForbidden
		}
		if decision.DecisionID != "" && (decision.DecisionID != seal.DecisionID || decision.SealHash != seal.SealHash || decision.SealSeq != seal.SealSeq) {
			return ErrConflict
		}
		if decision.MemberGeneration != "" && decision.MemberGeneration != seal.MemberGeneration && review.Pending+review.Unknown+review.Conflicts != 0 {
			return ErrSyncSwitchUnsettled
		}
		if decision.Stage != "active" && seal.Stage == "active" && review.Pending+review.Unknown+review.Conflicts != 0 {
			return ErrSyncSwitchUnsettled
		}
		decision.MaintenanceSeal = seal
		return nil
	})
}

func (r *Root) MarkSyncRetired(ctx context.Context, epoch string, seal syncv1.MaintenanceSeal) error {
	if !contract.IsID(seal.DecisionID) || !syncv1.ValidDigest(seal.SealHash) || seal.SealSeq < 0 || seal.Receipt != nil {
		return ErrIncompatible
	}
	return r.mutateSyncDecision(ctx, "client", epoch, func(tx *sql.Tx, decision *SyncMaintenance, review SyncSwitchReview) error {
		if decision.DecisionID != "" && (decision.DecisionID != seal.DecisionID || decision.SealHash != seal.SealHash || decision.SealSeq != seal.SealSeq) {
			return ErrConflict
		}
		decision.MaintenanceSeal = seal
		decision.Stage = "retired"
		return nil
	})
}
