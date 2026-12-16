package contract

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"unicode"
	"unicode/utf16"
	"unicode/utf8"
)

var ErrSharedContract = errors.New("invalid_shared_contract")
var wireTypePattern = regexp.MustCompile("^[a-z0-9.:-]{1,128}$")
var fingerprintPattern = regexp.MustCompile("^sha256:[0-9a-f]{64}$")

// Mutation freezes protocol JSON. Canonical entity ownership/UUID checks belong to its registered row adapter.
type Mutation struct {
	entityType, entityID, operation string
	payload, canonical              []byte
}

func NewMutation(entityType, entityID, operation string, payload map[string]any) (Mutation, error) {
	if payload == nil {
		return Mutation{}, ErrSharedContract
	}
	return freezeMutation(entityType, entityID, operation, payload)
}

func NewOrderedMutation(entityType, entityID, operation string, payload OrderedObject) (Mutation, error) {
	if payload == nil {
		return Mutation{}, ErrSharedContract
	}
	return freezeMutation(entityType, entityID, operation, payload)
}

func freezeMutation(entityType, entityID, operation string, payload any) (Mutation, error) {
	trimmed := strings.TrimFunc(entityID, func(r rune) bool { return unicode.IsSpace(r) || r == '\uFEFF' })
	if !wireTypePattern.MatchString(entityType) || !utf8.ValidString(entityID) ||
		entityID == "" || entityID != trimmed || len(utf16.Encode([]rune(entityID))) > 512 ||
		(operation != "upsert" && operation != "delete") {
		return Mutation{}, ErrSharedContract
	}
	var canonical bytes.Buffer
	canonical.WriteString("{\"entityId\":")
	if err := appendString(&canonical, entityID); err != nil {
		return Mutation{}, errors.Join(ErrSharedContract, err)
	}
	// Type and operation already passed ASCII grammar checks.
	canonical.WriteString(",\"entityTypeKey\":\"" + entityType + "\",\"operation\":\"" + operation + "\",\"payload\":")
	payloadStart := canonical.Len()
	if err := appendCanonical(&canonical, payload, 1); err != nil {
		return Mutation{}, errors.Join(ErrSharedContract, err)
	}
	payloadEnd := canonical.Len()
	canonical.WriteByte('}')
	encoded := canonical.Bytes()
	return Mutation{entityType, entityID, operation, encoded[payloadStart:payloadEnd], encoded}, nil
}

func (m Mutation) EntityType() string { return m.entityType }
func (m Mutation) EntityID() string   { return m.entityID }
func (m Mutation) Operation() string  { return m.operation }

// Payload returns a copy; later caller edits cannot change a frozen hash or request.
func (m Mutation) Payload() map[string]any {
	if len(m.payload) == 0 {
		return nil
	}
	var value map[string]any
	decoder := json.NewDecoder(bytes.NewReader(m.payload))
	decoder.UseNumber()
	_ = decoder.Decode(&value) // The private bytes were already produced by CanonicalJSON.
	return value
}

func (m Mutation) MarshalJSON() ([]byte, error) {
	if len(m.canonical) == 0 {
		return nil, ErrSharedContract
	}
	return bytes.Clone(m.canonical), nil
}

func (m *Mutation) UnmarshalJSON(source []byte) error {
	var raw map[string]any
	if err := Decode(source, &raw); err != nil {
		return errors.Join(ErrSharedContract, err)
	}
	if len(raw) != 4 {
		return ErrSharedContract
	}
	entityType, typeOK := raw["entityTypeKey"].(string)
	entityID, idOK := raw["entityId"].(string)
	operation, opOK := raw["operation"].(string)
	payload, payloadOK := raw["payload"].(map[string]any)
	if !typeOK || !idOK || !opOK || !payloadOK {
		return ErrSharedContract
	}
	value, err := NewMutation(entityType, entityID, operation, payload)
	if err != nil {
		return err
	}
	*m = value
	return nil
}

func MutationFingerprint(m Mutation) (string, error) {
	if len(m.canonical) == 0 {
		return "", ErrSharedContract
	}
	return sharedHash(m.canonical), nil
}

func StateFingerprint(schemaVersion int, entries []Mutation) (string, error) {
	if schemaVersion < 1 || !uniqueMutations(entries) {
		return "", ErrSharedContract
	}
	sorted := append([]Mutation(nil), entries...)
	sort.Slice(sorted, func(i, j int) bool { return MutationLess(sorted[i], sorted[j]) })
	// Hash the canonical envelope in order without assembling a second full snapshot.
	hash := sha256.New()
	hash.Write([]byte("{\"entries\":["))
	for i, entry := range sorted {
		if i > 0 {
			hash.Write([]byte{','})
		}
		hash.Write(entry.canonical)
	}
	hash.Write([]byte("],\"schemaVersion\":" + strconv.Itoa(schemaVersion) + "}"))
	return "sha256:" + hex.EncodeToString(hash.Sum(nil)), nil
}

// CommitFingerprint preserves mutation order; a snapshot fingerprint sorts entity identities.
func CommitFingerprint(entries []Mutation) (string, error) {
	if len(entries) == 0 || !uniqueMutations(entries) {
		return "", ErrSharedContract
	}
	value := append([]byte("{\"kind\":\"mutations\",\"mutations\":"), mutationArray(entries)...)
	return sharedHash(append(value, '}')), nil
}

func GenesisFingerprint(stateFingerprint string) (string, error) {
	if !fingerprintPattern.MatchString(stateFingerprint) {
		return "", ErrSharedContract
	}
	value := []byte("{\"genesisStateFingerprint\":\"" + stateFingerprint + "\",\"kind\":\"genesis\"}")
	return sharedHash(value), nil
}

func uniqueMutations(entries []Mutation) bool {
	seen := make(map[[2]string]bool, len(entries))
	for _, entry := range entries {
		key := [2]string{entry.entityType, entry.entityID}
		if len(entry.canonical) == 0 || seen[key] {
			return false
		}
		seen[key] = true
	}
	return true
}

func mutationArray(entries []Mutation) []byte {
	var out bytes.Buffer
	out.WriteByte('[')
	for i, entry := range entries {
		if i > 0 {
			out.WriteByte(',')
		}
		out.Write(entry.canonical)
	}
	out.WriteByte(']')
	return out.Bytes()
}

func sharedHash(value []byte) string {
	digest := sha256.Sum256(value)
	return "sha256:" + hex.EncodeToString(digest[:])
}

// MutationLess is protocol identity ordering, independent of business order or UUID time.
func MutationLess(a, b Mutation) bool {
	if a.entityType != b.entityType {
		return a.entityType < b.entityType
	}
	return slicesLess(utf16.Encode([]rune(a.entityID)), utf16.Encode([]rune(b.entityID)))
}
