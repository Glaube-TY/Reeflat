package syncpeer

import (
	"bytes"
	"crypto/ed25519"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"maps"
	"slices"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

const MaxAuthors = 128
const ProtocolVersion = 2

var (
	ErrProtocol    = errors.New("protocol_version")
	ErrInvalid     = errors.New("invalid_peer_record")
	ErrDenied      = errors.New("peer_access_denied")
	ErrWaiting     = errors.New("peer_waiting_dependency")
	ErrFork        = errors.New("peer_stream_fork")
	ErrClock       = errors.New("peer_clock_skew")
	ErrEntitlement = errors.New("peer_entitlement_refresh_required")
)

type LegacyPolicy uint8

const (
	LegacyDisabled LegacyPolicy = iota + 1
	LegacyEnabled
)

func (policy LegacyPolicy) MarshalJSON() ([]byte, error) {
	return json.Marshal(policy == LegacyEnabled)
}

func (policy *LegacyPolicy) UnmarshalJSON(source []byte) error {
	switch string(source) {
	case "false":
		*policy = LegacyDisabled
	case "true":
		*policy = LegacyEnabled
	default:
		return ErrInvalid
	}
	return nil
}

type Scope struct {
	Protocol     int          `json:"protocol,omitempty"`
	SpaceID      string       `json:"spaceId"`
	ModeEpoch    string       `json:"modeEpoch"`
	LegacyPolicy LegacyPolicy `json:"strictBalances,omitempty"`
}

func (scope Scope) Valid() bool {
	legacy := scope.Protocol == 0 && (scope.LegacyPolicy == LegacyDisabled || scope.LegacyPolicy == LegacyEnabled)
	return (legacy || scope.Protocol == ProtocolVersion && scope.LegacyPolicy == 0) && contract.IsID(scope.SpaceID) && contract.IsID(scope.ModeEpoch) && scope.SpaceID != scope.ModeEpoch
}

func (scope Scope) Current() bool {
	return scope.Protocol == ProtocolVersion && scope.Valid()
}

func (scope Scope) signedBytes(kind string, value any) ([]byte, error) {
	if scope.Protocol == 0 {
		return signedBytes(kind, value)
	}
	if !scope.Current() {
		return nil, ErrProtocol
	}
	return json.Marshal([]any{"reeflat-sync-peer-v2", kind, value})
}

type Mutation struct {
	RequestID string              `json:"requestId"`
	Unit      syncv1.Unit         `json:"unit"`
	Text      map[string]TextEdit `json:"text,omitempty"`
}

type Batch struct {
	Scope
	StreamID      string                     `json:"streamId"`
	Writer        string                     `json:"deviceId"`
	Seq           syncv1.Sequence            `json:"seq"`
	RequestID     string                     `json:"requestId"`
	ObservedHeads map[string]syncv1.Sequence `json:"observedHeads"`
	Units         []Mutation                 `json:"units"`
	Blobs         []syncv1.BlobRef           `json:"blobs"`
}

type SealedBatch struct {
	Batch
	Digest    string `json:"digest"`
	Signature []byte `json:"signature"`
}

func Digest(source []byte) string {
	hash := sha256.Sum256(source)
	return hex.EncodeToString(hash[:])
}

func signedBytes(kind string, value any) ([]byte, error) {
	return json.Marshal([]any{"reeflat-sync-peer-v1", kind, value})
}

func CanonicalValue(raw json.RawMessage) (json.RawMessage, error) {
	var field struct{ Value any }
	if err := contract.Decode(append(append([]byte(`{"value":`), raw...), '}'), &field); err != nil {
		return nil, err
	}
	return contract.CanonicalJSON(field.Value)
}

func (mutation Mutation) Clock(writer string) syncv1.Stamp {
	clock := syncv1.Stamp{Writer: writer}
	if clear := mutation.Unit.WorkspaceClear; clear != nil {
		return clear.Stamp
	}
	for _, change := range mutation.Unit.Changes {
		for _, field := range change.Fields {
			stamp := syncv1.Stamp{TimeStamp: field.Clock, Writer: writer}
			if stamp.After(clock) {
				clock = stamp
			}
		}
		if change.Clock != nil {
			stamp := syncv1.Stamp{TimeStamp: *change.Clock, Writer: writer}
			if stamp.After(clock) {
				clock = stamp
			}
		}
	}
	return clock
}

func BatchReferences(units []Mutation) ([]syncv1.BlobRef, error) {
	byDigest := map[string]syncv1.BlobRef{}
	for _, mutation := range units {
		for _, change := range mutation.Unit.Changes {
			for _, ref := range change.Blobs {
				if previous, exists := byDigest[ref.SHA256]; !ref.Valid() || exists && previous != ref {
					return nil, ErrInvalid
				}
				byDigest[ref.SHA256] = ref
			}
		}
	}
	refs := make([]syncv1.BlobRef, 0, len(byDigest))
	for _, key := range slices.Sorted(maps.Keys(byDigest)) {
		refs = append(refs, byDigest[key])
	}
	return refs, nil
}

func (batch Batch) validate() error {
	if !batch.Scope.Valid() || !contract.IsID(batch.StreamID) || !contract.IsID(batch.Writer) || !contract.IsID(batch.RequestID) ||
		batch.StreamID == batch.Writer || batch.StreamID == batch.SpaceID || batch.Seq < 1 || len(batch.Units) == 0 || len(batch.Units) > syncv1.MaxChanges ||
		len(batch.ObservedHeads) > MaxAuthors || batch.ObservedHeads[batch.StreamID] != batch.Seq-1 {
		return ErrInvalid
	}
	for stream, seq := range batch.ObservedHeads {
		if !contract.IsID(stream) || seq < 1 {
			return ErrInvalid
		}
	}
	requests := map[string]bool{}
	count := 0
	for _, mutation := range batch.Units {
		unit := mutation.Unit
		count += max(1, len(unit.Changes))
		base := syncv1.Batch{Epoch: batch.ModeEpoch, RequestID: mutation.RequestID, Units: []syncv1.Unit{unit}}
		if count > syncv1.MaxChanges || requests[mutation.RequestID] || base.Validate() != nil || unit.FileResolution != nil ||
			unit.WorkspaceClear != nil && unit.WorkspaceClear.Stamp.Writer != batch.Writer || mutation.Clock(batch.Writer).Millis < 1 {
			return ErrInvalid
		}
		requests[mutation.RequestID] = true
		if batch.Current() {
			transaction := unit.Transaction
			if transaction == nil || transaction.SpaceID != batch.SpaceID || transaction.Epoch != batch.ModeEpoch ||
				transaction.WriterID != batch.Writer || transaction.RequestID != mutation.RequestID || len(mutation.Text) != 0 {
				return ErrInvalid
			}
		} else if unit.Transaction != nil {
			return ErrInvalid
		} else if err := validateText(mutation); err != nil {
			return err
		}
	}
	refs, err := BatchReferences(batch.Units)
	if err != nil || !slices.Equal(refs, batch.Blobs) {
		return ErrInvalid
	}
	return nil
}

func Seal(batch Batch, sign func([]byte) ([]byte, error)) ([]byte, error) {
	if !batch.Current() {
		return nil, ErrProtocol
	}
	if err := batch.validate(); err != nil {
		return nil, err
	}
	body, err := batch.Scope.signedBytes("batch", batch)
	if err != nil || len(body) > syncv1.MaxBatchBytes {
		return nil, ErrInvalid
	}
	signature, err := sign(body)
	if err != nil || len(signature) != ed25519.SignatureSize {
		return nil, errors.Join(ErrDenied, err)
	}
	wire, err := json.Marshal(SealedBatch{Batch: batch, Digest: Digest(body), Signature: signature})
	if err != nil || len(wire) > syncv1.MaxBatchBytes {
		return nil, ErrInvalid
	}
	return wire, nil
}

func OpenBatch(wire []byte, scope Scope, author func(string, string) (ed25519.PublicKey, error)) (SealedBatch, error) {
	var sealed SealedBatch
	if len(wire) > syncv1.MaxBatchBytes || contract.Decode(wire, &sealed) != nil || sealed.Scope != scope || sealed.Batch.validate() != nil {
		return SealedBatch{}, ErrInvalid
	}
	canonical, err := json.Marshal(sealed)
	if err != nil || !bytes.Equal(canonical, wire) {
		return SealedBatch{}, ErrInvalid
	}
	key, err := author(sealed.Writer, sealed.StreamID)
	if err != nil {
		return SealedBatch{}, err
	}
	body, err := scope.signedBytes("batch", sealed.Batch)
	if err != nil || len(key) != ed25519.PublicKeySize || Digest(body) != sealed.Digest || !ed25519.Verify(key, body, sealed.Signature) {
		return SealedBatch{}, ErrDenied
	}
	if scope.Current() {
		for _, mutation := range sealed.Units {
			if !bytes.Equal(mutation.Unit.Transaction.PublicKey, key) {
				return SealedBatch{}, ErrDenied
			}
		}
	}
	return sealed, nil
}

func (sealed SealedBatch) CheckClock(now time.Time) error {
	for _, mutation := range sealed.Units {
		if mutation.Clock(sealed.Writer).Millis > syncv1.Sequence(now.Add(30*time.Second).UnixMilli()) {
			return ErrClock
		}
	}
	return nil
}
