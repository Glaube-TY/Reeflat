package broker

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"slices"
	"strings"
	"sync"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type Descriptor struct {
	Watchable          bool                           `json:"watchable,omitempty"`
	Available          func(context.Context) bool     `json:"-"`
	Environments       *contract.EnvironmentSupport   `json:"environments,omitempty"`
	OperationID        string                         `json:"operationId"`
	DomainOperationKey string                         `json:"domainOperationKey"`
	Provider           string                         `json:"provider,omitempty"`
	OperationKey       string                         `json:"operationKey,omitempty"`
	APIContractKey     string                         `json:"apiContractKey,omitempty"`
	InputSchema        json.RawMessage                `json:"inputSchema,omitempty"`
	OutputSchema       json.RawMessage                `json:"outputSchema,omitempty"`
	Transports         []string                       `json:"transports,omitempty"`
	Description        string                         `json:"description,omitempty"`
	Agent              *contract.AgentOperationPolicy `json:"agent,omitempty"`
}
type Broker struct {
	directory *Directory
	session   *storage.Session
	permit    func(Descriptor) bool
}

// New retains only the M1 fixture file binding; ordinary Hosts share one Directory.
func New(session *storage.Session) *Broker {
	return NewDirectory().Bind(session, func(d Descriptor) bool { return strings.HasPrefix(d.OperationID, "files.") })
}

type Request struct {
	Transport   string          `json:"transport,omitempty"`
	Format      int             "json:\"format\""
	ID          string          "json:\"id\""
	OperationID string          "json:\"operationId\""
	Input       json.RawMessage "json:\"input\""
}

type SearchCalls struct {
	mu     sync.Mutex
	active map[string]context.CancelFunc
}

func (calls *SearchCalls) Begin(ctx context.Context, packet []byte) (context.Context, func(), string) {
	var request Request
	if len(packet) > 2*1024*1024 || !bytes.Contains(packet, []byte("platform.search.query")) ||
		contract.Decode(packet, &request) != nil || request.OperationID != "platform.search.query" || request.Format != 1 {
		return ctx, func() {}, ""
	}
	calls.mu.Lock()
	defer calls.mu.Unlock()
	if ctx == nil || !contract.IsID(request.ID) || len(calls.active) >= 32 || calls.active[request.ID] != nil {
		return nil, nil, request.ID
	}
	if calls.active == nil {
		calls.active = make(map[string]context.CancelFunc)
	}
	next, cancel := context.WithCancel(ctx)
	calls.active[request.ID] = cancel
	return next, func() {
		calls.mu.Lock()
		delete(calls.active, request.ID)
		calls.mu.Unlock()
		cancel()
	}, request.ID
}

func (calls *SearchCalls) Cancel(id string) bool {
	calls.mu.Lock()
	cancel := calls.active[id]
	calls.mu.Unlock()
	if cancel == nil {
		return false
	}
	cancel()
	return true
}

type Response struct {
	ID             string          "json:\"id\""
	OK             bool            "json:\"ok\""
	Result         any             "json:\"result,omitempty\""
	Code           string          "json:\"code,omitempty\""
	SavedAt        string          `json:"savedAt,omitempty"`
	SpaceID        string          `json:"spaceId,omitempty"`
	SystemReceipts []SystemReceipt `json:"systemReceipts,omitempty"`
	SystemDelivery string          `json:"systemDelivery,omitempty"`
}

// Handle is shared by stdio, mobile and later network adapters; identity stays bound.
func (b *Broker) Handle(ctx context.Context, source []byte) (response Response) {
	ctx = systemDeliveryContext(ctx)
	defer func() { response.SystemReceipts = systemReceipts(ctx) }()
	var request Request
	decode := contract.Decode
	if len(source) > 2*1024*1024 {
		if len(source) > 6*1024*1024 {
			return Response{Code: "body_too_large"}
		}
		var header struct {
			ID          string
			OperationID string
		}
		if json.Unmarshal(source, &header) != nil || len(header.ID) > 64 || len(header.OperationID) > 128 {
			return Response{Code: "invalid_argument"}
		}
		if header.OperationID != "platform.plugins.install" && header.OperationID != "platform.plugins.inspect" {
			return Response{ID: header.ID, Code: "body_too_large"}
		}
		decode = contract.DecodePackageControl
	}
	if err := decode(source, &request); err != nil || request.Format != 1 ||
		!validCorrelation(request.ID) || !contract.OperationID(request.OperationID) || request.Transport != "" && request.Transport != "http" && request.Transport != "mcp" {
		return Response{ID: request.ID, Code: "invalid_argument"}
	}
	if transport := Transport(ctx); transport == "" {
		ctx = WithTransport(ctx, request.Transport)
	} else if request.Transport != "" && request.Transport != transport {
		return Response{ID: request.ID, Code: "invalid_argument"}
	}
	ctx = context.WithValue(ctx, requestFrameKey{}, request.ID)
	if request.OperationID == "platform.operations.discover" {
		var empty struct{}
		if contract.Decode(request.Input, &empty) != nil {
			return Response{ID: request.ID, Code: "invalid_argument"}
		}
		return Response{ID: request.ID, OK: true, Result: b.Discover(ctx)}
	}
	result, err := b.Invoke(ctx, request.OperationID, request.Input)
	if request.OperationID == "platform.search.query" && ctx.Err() == context.Canceled {
		return Response{ID: request.ID, Code: "cancelled"}
	}
	response = Response{ID: request.ID, OK: err == nil, Result: result}
	if err != nil {
		response.Code = ErrorCode(err)
	}
	return response
}

func validCorrelation(id string) bool {
	if len(id) < 1 || len(id) > 64 {
		return false
	}
	for _, c := range id {
		if !(c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' || c == '-' || c == '_') {
			return false
		}
	}
	return true
}

// ErrorCode is shared by transports and the SDK; wrapped native details never escape.
func ErrorCode(err error) string {
	if err == nil {
		return ""
	}
	if errors.Is(err, storage.ErrUnknown) || errors.Is(err, account.ErrUnknown) {
		return "unknown"
	}
	var deviceLimit *account.DeviceLimitError
	if errors.As(err, &deviceLimit) {
		return account.DeviceLimitReached
	}
	var accountError *account.APIError
	if errors.As(err, &accountError) && slices.Contains([]string{"invalid_credentials", "invalid_email", "invalid_password", "account_exists", "rate_limited", "entitlement_required", "device_not_found", "data_space_mismatch",
		"account_busy", "account_code_invalid", "account_not_registered", "account_unavailable", "account_identity_conflict", "account_login_expired", "account_email_unavailable", "account_sms_unavailable", "account_wechat_unavailable", account.DeviceReplacementExpired, "device_upgrade_required",
		"invalid_argument", "membership_permanent", "membership_expiry_out_of_range", "redemption_code_unavailable", "redemption_rate_limited", "redemption_disabled", "account_service_unavailable"}, accountError.Code) {
		return accountError.Code
	}
	for _, candidate := range []error{account.ErrAuthentication, account.ErrEntitlement, account.ErrConflict, account.ErrUnavailable, account.ErrProtocol} {
		if errors.Is(err, candidate) {
			return candidate.Error()
		}
	}
	for _, candidate := range []error{storage.ErrUnknown, storage.ErrForbidden, storage.ErrNotFound, storage.ErrConflict, storage.ErrExternal, storage.ErrUnsafePath, storage.ErrSystemActionPending, storage.ErrBackupUpgradeRequired} {
		if errors.Is(err, candidate) {
			return candidate.Error()
		}
	}
	for cause := err; cause != nil; cause = errors.Unwrap(cause) {
		switch code := cause.Error(); code {
		case "invalid_relay_configuration", "relay_object_store_unavailable", "relay_key_unlock_failed", "relay_object_integrity", "relay_prefix_occupied", "peer_root_not_empty", "peer_unreachable",
			"peer_entitlement_refresh_required", "peer_access_denied", "peer_stream_fork", "peer_waiting_dependency", "sync_switch_pending", "sync_switch_unsettled":
			return code
		case "cancelled", "invalid_argument", "capability_unavailable", "not_found", "conflict", "forbidden", "body_too_large", "plugin_outcome_unknown", "execution_failed", "execution_limit", "plugin_storage_quota_exceeded", "agent_model_unavailable", "plugin_busy", "plugin_index_not_ready", "plugin_ui_unavailable", "protected_input_quota_exceeded", "grant_limit", "system_action_pending",
			"port_unavailable", "hub_device_unavailable", "hub_unreachable", "hub_error", "hub_invalid_response", "hub_protocol_required", "identity_mismatch", "agent_approval_unavailable", "agent_context_limit", "agent_reference_unavailable", "agent_note_reference_target_mismatch",
			"agent_approval_pending", "agent_loop_detected", "tool_timeout", "model_first_response_timeout", "model_stream_idle", "model_request_timeout", "model_stream_interrupted", "model_invalid_response", "model_output_incomplete", "model_rate_limited", "model_provider_failed", "model_authorization_failed", "model_connection_failed":
			return code
		}
	}
	for _, candidate := range []error{contract.ErrPackageEnvelope, contract.ErrUnsupportedDeclaration, contract.ErrOperationSchema, contract.ErrPluginDeclaration} {
		if errors.Is(err, candidate) {
			return candidate.Error()
		}
	}
	if errors.Is(err, context.Canceled) {
		return "cancelled"
	}
	return "internal_error"
}
