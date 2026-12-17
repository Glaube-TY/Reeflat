package syncv1

import (
	"bytes"
	"crypto/ed25519"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	f "github.com/Glaube-TY/Reeflat/kernel/foundation"
	"slices"
	"strings"
)

const SparseFeature = contract.SparseRecordsFeature

type RequiredFeatures string

const CurrentFeatures RequiredFeatures = SparseFeature

func (features RequiredFeatures) Sparse() bool { return features == CurrentFeatures }

func (features RequiredFeatures) MarshalJSON() ([]byte, error) {
	if !features.Sparse() {
		return nil, f.ErrUnsupported
	}
	return json.Marshal([]string{SparseFeature})
}
func (features *RequiredFeatures) UnmarshalJSON(raw []byte) error {
	if err := f.Sync.CheckFeatures(raw, map[string]bool{SparseFeature: true}); err != nil {
		return err
	}
	var names []string
	if err := json.Unmarshal(raw, &names); err != nil || !slices.Equal(names, []string{SparseFeature}) {
		return f.ErrUnsupported
	}
	*features = CurrentFeatures
	return nil
}

type SparseHello struct {
	Space, Epoch, Authorization string
	Features                    []string
}

func (h SparseHello) Accept(peer SparseHello) error {
	for _, id := range []string{h.Space, h.Epoch, h.Authorization} {
		if !contract.IsID(id) {
			return f.ErrInvalid
		}
	}
	if h.Space != peer.Space || h.Epoch != peer.Epoch || h.Authorization != peer.Authorization {
		return f.ErrDenied
	}
	for _, hello := range []SparseHello{h, peer} {
		if !slices.Equal(hello.Features, []string{SparseFeature}) {
			return f.ErrUnsupported
		}
	}
	return nil
}

type SparseDescriptor struct {
	f.Description
	Definition        *f.Definition
	Timeline, Unique  bool
	Target, Successor string
}
type SparseOperation struct {
	Action, Collection, Entity string
	Descriptor                 *SparseDescriptor
	Writes                     map[string]f.Value
	Reads                      []string
	Strict                     bool
	Manifest                   *f.Manifest
	Predecessor                string `json:"predecessor,omitempty"`
	Name                       string `json:"name,omitempty"`
	MIME                       string `json:"mime,omitempty"`
}
type SparseTransaction struct {
	Space, Epoch, Authorization, Author, Request, Dataset string
	Parents                                               []string
	Operations                                            []SparseOperation
	Dependencies                                          [][]string
}
type SparseEnvelope struct {
	Transaction SparseTransaction
	Signature   []byte
}

func SparseHash(value any) (string, error) {
	body, err := json.Marshal(value)
	if err != nil {
		return "", err
	}
	sum := sha256.Sum256(body)
	return hex.EncodeToString(sum[:]), nil
}
func (t SparseTransaction) signingBytes() ([]byte, error) {
	for _, id := range []string{t.Space, t.Epoch, t.Authorization, t.Author, t.Request, t.Dataset} {
		if !contract.IsID(id) || strings.ToLower(id) != id {
			return nil, f.ErrInvalid
		}
	}
	if len(t.Operations) == 0 || len(t.Operations) > 256 || len(t.Dependencies) != len(t.Operations) || !slices.IsSorted(t.Parents) || len(t.Parents) > 256 {
		return nil, f.ErrInvalid
	}
	for i, id := range t.Parents {
		if len(id) != 64 || i > 0 && id == t.Parents[i-1] {
			return nil, f.ErrInvalid
		}
		if _, err := hex.DecodeString(id); err != nil {
			return nil, f.ErrInvalid
		}
	}
	body, err := json.Marshal(t)
	if err != nil || len(body) > 4<<20 {
		return nil, f.ErrInvalid
	}
	return append([]byte("reeflat/sparse-records@1/transaction\n"), body...), nil
}
func (t SparseTransaction) Sign(key ed25519.PrivateKey) (SparseEnvelope, error) {
	body, err := t.signingBytes()
	if err != nil {
		return SparseEnvelope{}, err
	}
	if len(key) != ed25519.PrivateKeySize {
		return SparseEnvelope{}, f.ErrSignature
	}
	return SparseEnvelope{t, ed25519.Sign(key, body)}, nil
}
func (e SparseEnvelope) Verify(h SparseHello, key ed25519.PublicKey) (string, error) {
	t := e.Transaction
	if t.Space != h.Space || t.Epoch != h.Epoch || t.Authorization != h.Authorization {
		return "", f.ErrDenied
	}
	body, err := t.signingBytes()
	if err != nil {
		return "", err
	}
	if len(key) != ed25519.PublicKeySize || !ed25519.Verify(key, body, e.Signature) {
		return "", f.ErrSignature
	}
	sum := sha256.Sum256(body)
	return hex.EncodeToString(sum[:]), nil
}
func DecodeSparse(body []byte) (SparseEnvelope, error) {
	var envelope SparseEnvelope
	if len(body) > 5<<20 || json.Unmarshal(body, &envelope) != nil {
		return envelope, f.ErrInvalid
	}
	canonical, err := json.Marshal(envelope)
	if err != nil || !bytes.Equal(body, canonical) {
		return SparseEnvelope{}, f.ErrInvalid
	}
	return envelope, nil
}
