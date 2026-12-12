package syncpeer

import (
	"bytes"
	"crypto/ed25519"
	"encoding/json"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type Checkpoint struct {
	Scope
	Writer    string                     `json:"deviceId"`
	StreamID  string                     `json:"streamId"`
	Heads     map[string]syncv1.Sequence `json:"heads"`
	Pages     []string                   `json:"pages"`
	Signature []byte                     `json:"signature"`
}

func (checkpoint Checkpoint) signingBytes() ([]byte, error) {
	checkpoint.Signature = nil
	return checkpoint.Scope.signedBytes("checkpoint", checkpoint)
}

func (checkpoint Checkpoint) valid() bool {
	if !checkpoint.Scope.Valid() || !contract.IsID(checkpoint.Writer) || !contract.IsID(checkpoint.StreamID) ||
		len(checkpoint.Heads) > MaxAuthors || len(checkpoint.Pages) == 0 || len(checkpoint.Pages) > 16384 {
		return false
	}
	for stream, seq := range checkpoint.Heads {
		if !contract.IsID(stream) || seq < 1 {
			return false
		}
	}
	return !slices.ContainsFunc(checkpoint.Pages, func(hash string) bool { return !syncv1.ValidDigest(hash) })
}

func SealCheckpoint(checkpoint Checkpoint, records []json.RawMessage, pageSize int, sign func([]byte) ([]byte, error)) (Checkpoint, [][]byte, error) {
	if !checkpoint.Current() {
		return Checkpoint{}, nil, ErrProtocol
	}
	if pageSize < 1 || pageSize > 128 {
		return Checkpoint{}, nil, ErrInvalid
	}
	var pages [][]byte
	page := make([]json.RawMessage, 0, pageSize)
	size := 2
	flush := func() error {
		raw, err := json.Marshal(page)
		if err != nil {
			return err
		}
		pages = append(pages, raw)
		page, size = page[:0], 2
		return nil
	}
	for _, record := range records {
		if len(record) >= syncv1.MaxPullBytes-3 {
			return Checkpoint{}, nil, ErrInvalid
		}
		if len(page) == pageSize || size+len(record)+1 > syncv1.MaxPullBytes {
			if err := flush(); err != nil {
				return Checkpoint{}, nil, err
			}
		}
		page = append(page, record)
		size += len(record) + 1
	}
	if len(page) != 0 || len(pages) == 0 {
		if err := flush(); err != nil {
			return Checkpoint{}, nil, err
		}
	}
	checkpoint.Pages = make([]string, len(pages))
	for index, raw := range pages {
		checkpoint.Pages[index] = Digest(raw)
	}
	if !checkpoint.valid() {
		return Checkpoint{}, nil, ErrInvalid
	}
	body, err := checkpoint.signingBytes()
	if err != nil {
		return Checkpoint{}, nil, err
	}
	checkpoint.Signature, err = sign(body)
	return checkpoint, pages, err
}

func (checkpoint Checkpoint) Verify(scope Scope, public ed25519.PublicKey) error {
	if checkpoint.Scope != scope || !checkpoint.valid() || len(public) != ed25519.PublicKeySize {
		return ErrInvalid
	}
	body, err := checkpoint.signingBytes()
	if err != nil || !ed25519.Verify(public, body, checkpoint.Signature) {
		return ErrDenied
	}
	return nil
}

func VerifyCheckpoint(checkpoint Checkpoint, pages [][]byte, scope Scope, public ed25519.PublicKey) ([]json.RawMessage, error) {
	if len(pages) != len(checkpoint.Pages) {
		return nil, ErrInvalid
	}
	if err := checkpoint.Verify(scope, public); err != nil {
		return nil, err
	}
	var records []json.RawMessage
	for index, page := range pages {
		var values []json.RawMessage
		if len(page) > syncv1.MaxPullBytes || Digest(page) != checkpoint.Pages[index] || json.Unmarshal(page, &values) != nil || values == nil || len(values) > 128 {
			return nil, ErrInvalid
		}
		canonical, err := json.Marshal(values)
		if err != nil || !bytes.Equal(canonical, page) {
			return nil, ErrInvalid
		}
		records = append(records, values...)
	}
	return records, nil
}
