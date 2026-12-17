package foundation

import "errors"

var (
	ErrRequired     = errors.New("required_on_create")
	ErrSuccessor    = errors.New("successor_required")
	ErrConfirmation = errors.New("confirmation_required")
	ErrBasis        = errors.New("missing_read_basis")
	ErrConflict     = errors.New("revision_conflict")
	ErrSignature    = errors.New("invalid_signature")
	ErrParent       = errors.New("missing_parent")
	ErrDependencies = errors.New("invalid_dependencies")
)

type Purpose string
type Channel string

const (
	Read          Purpose = "read"
	Write         Purpose = "write"
	Describe      Purpose = "describe"
	Local         Channel = "local"
	CrossPlugin   Channel = "cross-plugin"
	SearchIndex   Channel = "search-index"
	SearchSnippet Channel = "search-snippet"
	AILocal       Channel = "ai-local"
	AIOutbound    Channel = "ai-outbound"
	AgentWrite    Channel = "agent-write"
	AIEditSchema  Channel = "ai-schema"
	ExternalAPI   Channel = "external-api"
)

type Scope struct {
	Subject, Dataset, Field string
	Purpose                 Purpose
	Channel                 Channel
}
type Grants map[Scope]bool

func (request Scope) Allowed(declared, granted Grants) bool {
	if !validID(request.Subject) || !validID(request.Dataset) || !validID(request.Field) || !declared[request] || !granted[request] {
		return false
	}
	switch request.Channel {
	case Local, ExternalAPI:
		return request.Purpose == Read || request.Purpose == Write
	case CrossPlugin, SearchIndex, SearchSnippet, AILocal, AIOutbound:
		return request.Purpose == Read
	case AgentWrite:
		return request.Purpose == Write
	case AIEditSchema:
		return request.Purpose == Describe
	}
	return false
}
