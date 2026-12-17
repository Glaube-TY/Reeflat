package foundation

import (
	"encoding/hex"
	"encoding/json"
	"errors"
	"regexp"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

var (
	ErrInvalid     = errors.New("invalid_fact")
	ErrReuse       = errors.New("identity_reused")
	ErrDenied      = errors.New("access_denied")
	ErrUnsupported = errors.New("unsupported_required_feature")
	ErrMalformed   = errors.New("malformed_required_features")
	ErrDuplicate   = errors.New("duplicate_required_feature")
	ErrTooLarge    = errors.New("object_too_large")
)

func validID(id string) bool { return contract.IsID(id) && strings.ToLower(id) == id }

type IdentityKind string

const (
	Dataset    IdentityKind = "dataset"
	Collection IdentityKind = "collection"
	Field      IdentityKind = "field"
	Option     IdentityKind = "option"
	Element    IdentityKind = "element"
	Record     IdentityKind = "record"
	Attachment IdentityKind = "attachment"
	Version    IdentityKind = "version"
	Object     IdentityKind = "object"
)

type Identity struct {
	Kind                          IdentityKind
	ID, Source, Parent, CreatedBy string
}
type Registry map[string]Identity

type SourceBinding struct {
	SourceID, InstallationID string
}

func (b SourceBinding) Register(registry Registry, next Identity) error {
	if !validID(b.SourceID) || b.SourceID != next.Source || b.InstallationID != "" && (!validID(b.InstallationID) || b.InstallationID == b.SourceID || b.InstallationID == next.ID) {
		return ErrDenied
	}
	return registry.Register(next)
}

type Description struct {
	Identity
	Title    string
	Position int
	Retired  bool
}

func (r Registry) Register(next Identity) error {
	if r == nil || !validID(next.ID) || !validID(next.CreatedBy) || !validID(next.Source) || next.Source == next.ID || next.ID == next.CreatedBy {
		return ErrInvalid
	}
	if existing, ok := r[next.ID]; ok {
		if existing != next {
			return ErrReuse
		}
		return nil
	}
	parent := r[next.Parent]
	switch next.Kind {
	case Dataset:
		if next.Parent != "" {
			return ErrInvalid
		}
	case Collection:
		if parent.Kind != Dataset {
			return ErrInvalid
		}
	case Field, Record:
		if parent.Kind != Collection {
			return ErrInvalid
		}
	case Option, Element:
		if parent.Kind != Field {
			return ErrInvalid
		}
	case Attachment, Object:
		if parent.Kind != Dataset {
			return ErrInvalid
		}
	case Version:
		if parent.Kind != Attachment {
			return ErrInvalid
		}
	default:
		return ErrInvalid
	}
	r[next.ID] = next
	return nil
}

const MaxObjectBytes = 64 << 20

type Manifest struct {
	AttachmentID string `json:"attachmentId"`
	VersionID    string `json:"versionId"`
	ObjectID     string `json:"objectId"`
	SHA256       string `json:"sha256"`
	Layout       string `json:"layout"`
	Bytes        int64  `json:"bytes"`
}

func (m Manifest) Validate() error {
	if m.Bytes > MaxObjectBytes {
		return ErrTooLarge
	}
	if m.Layout != "whole" || m.Bytes < 0 || len(m.SHA256) != 64 || strings.ToLower(m.SHA256) != m.SHA256 {
		return ErrInvalid
	}
	if _, err := hex.DecodeString(m.SHA256); err != nil {
		return ErrInvalid
	}
	if !validID(m.AttachmentID) || !validID(m.VersionID) || !validID(m.ObjectID) || m.AttachmentID == m.VersionID || m.AttachmentID == m.ObjectID || m.VersionID == m.ObjectID {
		return ErrInvalid
	}
	return nil
}

type Entry string

const (
	Open    Entry = "open"
	Backup  Entry = "backup"
	Restore Entry = "restore"
	Sync    Entry = "sync"
)

var featurePattern = regexp.MustCompile("^[a-z][a-z0-9-]{0,62}@[1-9][0-9]{0,8}$")

func (entry Entry) CheckFeatures(raw json.RawMessage, supported map[string]bool) error {
	switch entry {
	case Open, Backup, Restore, Sync:
	default:
		return ErrDenied
	}
	if raw == nil {
		return nil
	}
	var names []string
	if json.Unmarshal(raw, &names) != nil || names == nil {
		return ErrMalformed
	}
	seen := map[string]bool{}
	for _, name := range names {
		if !featurePattern.MatchString(name) {
			return ErrMalformed
		}
		if seen[name] {
			return ErrDuplicate
		}
		seen[name] = true
	}
	for _, name := range names {
		if !supported[name] {
			return ErrUnsupported
		}
	}
	return nil
}
