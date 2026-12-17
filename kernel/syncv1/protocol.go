package syncv1

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"regexp"
	"strconv"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const (
	CurrentPrefix      = "/api/sync"
	CurrentProtocol    = 1
	MaxBatchBytes      = 1 << 20
	MaxPullBytes       = 4 << 20
	MaxChanges         = 128
	MaxHeldBytes       = 16 << 20
	MaxBlobBytes       = 64 << 20
	MaxWorkspaces      = 128
	MaxWorkspacePanels = 2048
	WorkspaceClearRule = "workspace-clear"
	WorkspaceOrderRule = "workspace-order"
)

var digestPattern = regexp.MustCompile("^[a-f0-9]{64}$")
var fieldPattern = regexp.MustCompile("^[a-zA-Z][a-zA-Z0-9_-]{0,63}$")

func ValidDigest(value string) bool { return digestPattern.MatchString(value) }

type SpaceJoinProbe struct {
	RequiredFeatures RequiredFeatures `json:"requiredFeatures"`
	Protocol         int              `json:"protocol"`
	SpaceID          string           `json:"spaceId"`
	DeviceID         string           `json:"deviceId"`
	Platform         string           `json:"platform,omitempty"`
	Epoch            *string          `json:"epoch,omitempty"`
	Entitlement      string           `json:"entitlement"`
	Nonce            string           `json:"nonce"`
	DevicePublicKey  string           `json:"devicePublicKey"`
	DeviceSignature  string           `json:"deviceSignature"`
}

type SpaceJoinTarget struct {
	RequiredFeatures RequiredFeatures `json:"requiredFeatures"`
	Protocol         int              `json:"protocol"`
	SpaceID          string           `json:"spaceId"`
	Epoch            string           `json:"epoch"`
}

func (probe SpaceJoinProbe) SigningBytes(serverKey string) ([]byte, error) {
	if probe.Protocol != CurrentProtocol || !probe.RequiredFeatures.Sparse() {
		return nil, &ProtocolError{Status: 426, Code: "protocol_version"}
	}
	probe.DeviceSignature = ""
	source, err := json.Marshal(probe)
	if err != nil {
		return nil, err
	}
	var fields map[string]any
	if err := contract.Decode(source, &fields); err != nil {
		return nil, err
	}
	message, err := contract.CanonicalJSON(map[string]any{"serverKey": serverKey, "probe": fields})
	if err != nil {
		return nil, err
	}
	return append([]byte("reeflat-workspace-sync:1:space-join\n"), message...), nil
}

type Sequence int64

func (value Sequence) MarshalJSON() ([]byte, error) {
	if value < 0 {
		return nil, errors.New("invalid_sequence")
	}
	return json.Marshal(strconv.FormatInt(int64(value), 10))
}
func (value *Sequence) UnmarshalJSON(source []byte) error {
	var text string
	if err := json.Unmarshal(source, &text); err != nil {
		return err
	}
	parsed, err := ParseSequence(text)
	if err == nil {
		*value = parsed
	}
	return err
}
func ParseSequence(value string) (Sequence, error) {
	number, err := strconv.ParseInt(value, 10, 64)
	if err != nil || number < 0 || strconv.FormatInt(number, 10) != value {
		return 0, errors.New("invalid_sequence")
	}
	return Sequence(number), nil
}

type TimeStamp struct {
	Millis  Sequence
	Logical uint16
}

func compactClock(source []byte, stamped bool) (Stamp, bool) {
	var result Stamp
	raw := string(source)
	if !strings.HasPrefix(raw, `["`) || !strings.HasSuffix(raw, "]") {
		return result, false
	}
	ms, logical, ok := strings.Cut(raw[2:len(raw)-1], `",`)
	if !ok {
		return result, false
	}
	if stamped {
		var writer string
		logical, writer, ok = strings.Cut(logical, `,"`)
		if !ok || !strings.HasSuffix(writer, `"`) || !contract.IsID(writer[:len(writer)-1]) {
			return result, false
		}
		result.Writer = writer[:len(writer)-1]
	}
	millis, err := ParseSequence(ms)
	if err != nil {
		return result, false
	}
	counter, err := strconv.ParseUint(logical, 10, 16)
	if err != nil || len(logical) > 1 && logical[0] == '0' {
		return result, false
	}
	result.TimeStamp = TimeStamp{millis, uint16(counter)}
	return result, true
}

func (value TimeStamp) clockPrefix() []byte {
	raw := strconv.AppendInt([]byte{'[', '"'}, int64(value.Millis), 10)
	return strconv.AppendUint(append(raw, '"', ','), uint64(value.Logical), 10)
}

func (value TimeStamp) MarshalJSON() ([]byte, error) {
	if value.Millis >= 0 {
		return append(value.clockPrefix(), ']'), nil
	}
	return json.Marshal([2]any{value.Millis, value.Logical})
}
func (value *TimeStamp) UnmarshalJSON(source []byte) error {
	if clock, ok := compactClock(source, false); ok {
		*value = clock.TimeStamp
		return nil
	}
	var parts []json.RawMessage
	if json.Unmarshal(source, &parts) != nil || len(parts) != 2 {
		return errors.New("invalid_clock")
	}
	if err := json.Unmarshal(parts[0], &value.Millis); err != nil {
		return err
	}
	return json.Unmarshal(parts[1], &value.Logical)
}

type Stamp struct {
	TimeStamp
	Writer string
}

func (value Stamp) MarshalJSON() ([]byte, error) {
	if value.Millis >= 0 && contract.IsID(value.Writer) {
		raw := append(value.clockPrefix(), ',', '"')
		return append(append(raw, value.Writer...), '"', ']'), nil
	}
	return json.Marshal([3]any{value.Millis, value.Logical, value.Writer})
}
func (value *Stamp) UnmarshalJSON(source []byte) error {
	if clock, ok := compactClock(source, true); ok {
		*value = clock
		return nil
	}
	var parts []json.RawMessage
	if json.Unmarshal(source, &parts) != nil || len(parts) != 3 {
		return errors.New("invalid_clock")
	}
	if err := json.Unmarshal(parts[0], &value.Millis); err != nil {
		return err
	}
	if err := json.Unmarshal(parts[1], &value.Logical); err != nil {
		return err
	}
	if json.Unmarshal(parts[2], &value.Writer) != nil || !contract.IsID(value.Writer) {
		return errors.New("invalid_writer")
	}
	return nil
}
func (a Stamp) After(b Stamp) bool {
	if a.Millis != b.Millis {
		return a.Millis > b.Millis
	}
	if a.Logical != b.Logical {
		return a.Logical > b.Logical
	}
	return a.Writer > b.Writer
}

type BlobRef struct {
	SHA256 string   `json:"sha256"`
	Bytes  Sequence `json:"bytes"`
}

func (ref BlobRef) Valid() bool {
	return ValidDigest(ref.SHA256) && ref.Bytes >= 0 && ref.Bytes <= MaxBlobBytes
}

type BlobList struct {
	Epoch string    `json:"epoch"`
	Blobs []BlobRef `json:"blobs"`
}

type TextRef struct {
	BaseSHA256 *string  `json:"baseSha256"`
	SHA256     string   `json:"sha256"`
	Bytes      Sequence `json:"bytes"`
}

type FieldChange struct {
	Value json.RawMessage `json:"value"`
	Base  *Stamp          `json:"base"`
	Clock TimeStamp       `json:"clock"`
}
type Field struct {
	Value json.RawMessage `json:"value"`
	Clock Stamp           `json:"clock"`
}

type EntityKey struct {
	Domain string `json:"domain"`
	Type   string `json:"type"`
	ID     string `json:"entityId"`
}

func (key EntityKey) Wire() string { return key.Domain + ":" + key.Type }
func (key EntityKey) Valid() bool {
	return contract.PluginKey(key.Domain) && contract.PluginKey(key.Type) && contract.IsID(key.ID)
}

type RecordPatch struct {
	ReadHeads map[string]string `json:"readHeads"`
	Fields    []string          `json:"fields"`
}
type Change struct {
	Patch *RecordPatch `json:"patch,omitempty"`
	EntityKey
	Op           string                 `json:"op"`
	BaseRevision *Sequence              `json:"baseRevision"`
	Fields       map[string]FieldChange `json:"fields"`
	Clock        *TimeStamp             `json:"clock,omitempty"`
	Blobs        []BlobRef              `json:"blobs"`
}
type WorkspacePanelBasis struct {
	PanelID  string   `json:"panelId"`
	Revision Sequence `json:"revision"`
}

type WorkspaceClear struct {
	WorkspaceID       string                `json:"workspaceId"`
	WorkspaceRevision Sequence              `json:"workspaceRevision"`
	Panels            []WorkspacePanelBasis `json:"panels"`
	Stamp             Stamp                 `json:"stamp"`
}

func (clear WorkspaceClear) Valid() bool {
	if !contract.IsID(clear.WorkspaceID) || clear.WorkspaceRevision < 1 || len(clear.Panels) < 1 || len(clear.Panels) > MaxWorkspacePanels ||
		clear.Stamp.Millis < 1 || !contract.IsID(clear.Stamp.Writer) {
		return false
	}
	previous := ""
	for _, panel := range clear.Panels {
		if !contract.IsID(panel.PanelID) || panel.Revision < 1 || panel.PanelID <= previous {
			return false
		}
		previous = panel.PanelID
	}
	return true
}

const FileResolutionRule = "file-resolution"

type FileResolution struct {
	ConflictFingerprint string   `json:"conflictFingerprint"`
	FileID              string   `json:"fileId"`
	TransactionID       string   `json:"transactionId"`
	Blob                *BlobRef `json:"blob,omitempty"`
}

func (choice FileResolution) Valid() bool {
	return contract.IsID(choice.FileID) && contract.IsID(choice.TransactionID) &&
		strings.HasPrefix(choice.ConflictFingerprint, "sha256:") && ValidDigest(strings.TrimPrefix(choice.ConflictFingerprint, "sha256:")) &&
		(choice.Blob == nil || choice.Blob.Valid() && choice.Blob.Bytes <= MaxMarkdownBytes)
}

type Dependency struct {
	Key     string   `json:"key"`
	Write   bool     `json:"write"`
	Head    string   `json:"head,omitempty"`
	Readers []string `json:"readers,omitempty"`
}

type Transaction struct {
	MemberGeneration string       `json:"memberGeneration,omitempty"`
	ID               string       `json:"id"`
	SpaceID          string       `json:"spaceId"`
	Epoch            string       `json:"epoch"`
	WriterID         string       `json:"writerId"`
	RequestID        string       `json:"requestId"`
	Dependencies     []Dependency `json:"dependencies"`
	PublicKey        []byte       `json:"publicKey"`
	Signature        []byte       `json:"signature"`
}

type Unit struct {
	Transaction    *Transaction    `json:"transaction,omitempty"`
	Kind           string          `json:"kind"`
	Rule           string          `json:"rule,omitempty"`
	Changes        []Change        `json:"changes"`
	WorkspaceClear *WorkspaceClear `json:"workspaceClear,omitempty"`
	FileResolution *FileResolution `json:"fileResolution,omitempty"`
}

func (unit Unit) TransactionDigest() (string, error) {
	if unit.Transaction == nil {
		return "", errors.New("missing transaction")
	}
	envelope := *unit.Transaction
	envelope.ID = ""
	envelope.Signature = nil
	unit.Transaction = &envelope
	body, err := json.Marshal(unit)
	if err != nil {
		return "", err
	}
	sum := sha256.Sum256(append([]byte("reeflat-workspace-tx:1\x00"), body...))
	return hex.EncodeToString(sum[:]), nil
}

type Batch struct {
	Epoch     string `json:"epoch"`
	RequestID string `json:"requestId"`
	Units     []Unit `json:"units"`
}

func (batch Batch) Validate() error {
	if !contract.IsID(batch.Epoch) || !contract.IsID(batch.RequestID) || len(batch.Units) < 1 {
		return errors.New("invalid_request")
	}
	count := 0
	keys := make(map[EntityKey]bool)
	for _, unit := range batch.Units {
		if unit.Rule == FileResolutionRule || unit.FileResolution != nil {
			if len(batch.Units) != 1 || unit.Kind != "transaction" || unit.Rule != FileResolutionRule ||
				len(unit.Changes) != 0 || unit.WorkspaceClear != nil || unit.FileResolution == nil || !unit.FileResolution.Valid() {
				return errors.New("invalid_request")
			}
			return nil
		}
		if unit.Rule == WorkspaceClearRule || unit.WorkspaceClear != nil {
			if len(batch.Units) != 1 || unit.Kind != "transaction" || unit.Rule != WorkspaceClearRule ||
				len(unit.Changes) != 0 || unit.WorkspaceClear == nil || !unit.WorkspaceClear.Valid() {
				return errors.New("invalid_request")
			}
			return nil
		}
		count += len(unit.Changes)
		if count > MaxChanges {
			return errors.New("batch_too_large")
		}
		if unit.Kind == "entity" && (len(unit.Changes) != 1 || unit.Rule != "") || unit.Kind == "transaction" && (len(unit.Changes) == 0 || !contract.PluginKey(unit.Rule)) ||
			unit.Kind != "entity" && unit.Kind != "transaction" {
			return errors.New("invalid_request")
		}
		positions := map[int]bool{}
		for _, change := range unit.Changes {
			if unit.Rule == WorkspaceOrderRule {
				var position int
				field, exists := change.Fields["sortOrder"]
				if unit.Kind != "transaction" || change.Wire() != "platform:workspace" || change.Op != "upsert" ||
					change.BaseRevision == nil || *change.BaseRevision < 1 || !exists || json.Unmarshal(field.Value, &position) != nil ||
					string(field.Value) == "null" || position < 0 || position >= len(unit.Changes) || positions[position] {
					return errors.New("invalid_request")
				}
				positions[position] = true
				for name := range change.Fields {
					if name != "sortOrder" && name != "updatedAt" {
						return errors.New("invalid_request")
					}
				}
			}
			if !change.Valid() || keys[change.EntityKey] || len(change.Blobs) > MaxChanges ||
				change.Op != "upsert" && change.Op != "delete" && change.Op != "restore" ||
				change.Op == "delete" && (change.Clock == nil || len(change.Fields) != 0) ||
				change.Clock != nil && change.Op != "delete" {
				return errors.New("invalid_request")
			}
			keys[change.EntityKey] = true
			for name, field := range change.Fields {
				if !fieldPattern.MatchString(name) || len(field.Value) == 0 || !json.Valid(field.Value) {
					return errors.New("invalid_request")
				}
			}
			for _, blob := range change.Blobs {
				if !blob.Valid() {
					return errors.New("invalid_blob_digest")
				}
			}
		}
	}
	return nil
}

type EntityVersion struct {
	EntityKey
	Revision Sequence         `json:"revision"`
	Clocks   map[string]Stamp `json:"clocks"`
}
type Result struct {
	State       string          `json:"state"`
	Entities    []EntityVersion `json:"entities"`
	ConflictIDs []string        `json:"conflictIds"`
	Code        string          `json:"code,omitempty"`
}
type Receipt struct {
	RequestID  string          `json:"requestId"`
	ServerSeq  *Sequence       `json:"serverSeq"`
	Results    []Result        `json:"results"`
	Resolution *FileResolution `json:"resolution,omitempty"`
}
type Conflict struct {
	ID           string                 `json:"id"`
	Kind         string                 `json:"kind"`
	BaseRevision *Sequence              `json:"baseRevision"`
	Mine         map[string]Field       `json:"current"`
	Theirs       map[string]FieldChange `json:"incoming"`
	Blobs        []BlobRef              `json:"blobs"`
}
type Entity struct {
	EntityKey
	Revision  Sequence         `json:"revision"`
	Deleted   bool             `json:"deleted"`
	Tombstone *Stamp           `json:"tombstone,omitempty"`
	Fields    map[string]Field `json:"fields"`
	Opaque    map[string]Field `json:"opaque,omitempty"`
	Blobs     []BlobRef        `json:"blobs"`
	Conflicts []Conflict       `json:"conflicts,omitempty"`
}

func (entity Entity) References() []BlobRef {
	refs := append([]BlobRef{}, entity.Blobs...)
	for _, conflict := range entity.Conflicts {
		refs = append(refs, conflict.Blobs...)
	}
	return refs
}

type CommittedChange struct {
	Entity
	Op string `json:"op"`
}
type CommittedUnit struct {
	Original       *Unit             `json:"original,omitempty"`
	Kind           string            `json:"kind"`
	Rule           string            `json:"rule,omitempty"`
	Changes        []CommittedChange `json:"changes,omitempty"`
	WorkspaceClear *WorkspaceClear   `json:"workspaceClear,omitempty"`
}
type Entry struct {
	Seq       Sequence        `json:"seq"`
	WriterID  string          `json:"writerId"`
	RequestID string          `json:"requestId"`
	Units     []CommittedUnit `json:"units,omitempty"`
}
type Watermark struct {
	Epoch     string   `json:"epoch"`
	LatestSeq Sequence `json:"latestSeq"`
	FloorSeq  Sequence `json:"floorSeq"`
}
type Page struct {
	Watermark
	NextAfterSeq Sequence          `json:"nextAfterSeq"`
	HasMore      bool              `json:"hasMore"`
	Entries      []json.RawMessage `json:"entries,omitempty"`
}
type BaselinePage struct {
	Epoch         string   `json:"epoch"`
	CheckpointSeq Sequence `json:"checkpointSeq"`
	Entities      []Entity `json:"entities,omitempty"`
	NextPageToken *string  `json:"nextPageToken"`
}
type ProtocolError struct {
	Status    int     `json:"-"`
	Code      string  `json:"error"`
	RequestID *string `json:"requestId"`
	Retryable bool    `json:"retryable"`
	Details   any     `json:"details,omitempty"`
}

func (e *ProtocolError) Error() string { return e.Code }

func Decode(source []byte, value any) error {
	return contract.Decode(source, value)
}
