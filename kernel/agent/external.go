package agent

import (
	"bytes"
	"context"
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/hex"
	"errors"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

const ExternalTokenPrefix = "rf_agent_"

var externalApprovalUnavailable = errors.New("agent_approval_unavailable")

type ExternalIssue struct {
	Title string       `json:"title"`
	Mode  ApprovalMode `json:"mode"`
}

type ExternalCredential struct {
	Session SessionSummary `json:"session"`
	Token   string         `json:"token"`
}

type ExternalRequest struct {
	Action    string         `json:"action"`
	PluginKey string         `json:"pluginKey,omitempty"`
	Operation string         `json:"operation,omitempty"`
	Input     map[string]any `json:"input,omitzero"`
	RequestID string         `json:"requestId,omitempty"`
	Offset    int            `json:"offset,omitempty"`
}

type ClientApprovalInput struct {
	RequestState string `json:"requestState,omitempty"`
	Decision     string `json:"decision,omitempty"`
}

type ClientApprovalPrompt struct {
	Message      string `json:"message"`
	RequestState string `json:"requestState"`
}

type ExternalApprovalReply struct {
	Confirmation
	ApprovalPrompt ClientApprovalPrompt `json:"approvalPrompt"`
}

type externalTransportKey struct{}

func withExternalTransport(ctx context.Context, transport string) context.Context {
	if transport == "" {
		return ctx
	}
	return context.WithValue(ctx, externalTransportKey{}, transport)
}

func ExternalTransport(ctx context.Context) string {
	transport, _ := ctx.Value(externalTransportKey{}).(string)
	return transport
}

func (s *Service) credentialScope() string {
	scope := sha256.Sum256([]byte(s.store.CredentialScope()))
	return hex.EncodeToString(scope[:]) + ":"
}

func (s *Service) IssueExternal(ctx context.Context, request ExternalIssue) (ExternalCredential, error) {
	if strings.TrimSpace(request.Title) != request.Title || request.Title == "" || len(request.Title) > 120 ||
		strings.ContainsAny(request.Title, "\x00\r\n") || approvalRank(request.Mode) == 0 {
		return ExternalCredential{}, invalid
	}
	secret := make([]byte, 32)
	if _, err := rand.Read(secret); err != nil {
		return ExternalCredential{}, err
	}
	defer clear(secret)
	digest := sha256.Sum256(secret)
	s.mutex.Lock()
	defer s.mutex.Unlock()
	session, err := s.newSession(ctx, SessionSummary{
		Title: request.Title, ApprovalMode: request.Mode, External: true, ExpiresAt: time.Now().Add(24 * time.Hour).Unix(),
	}, s.credentialScope()+hex.EncodeToString(digest[:]))
	if err != nil {
		return ExternalCredential{}, err
	}
	return ExternalCredential{Session: session.SessionSummary, Token: ExternalTokenPrefix + session.ID + "." + hex.EncodeToString(secret)}, nil
}

func (s *Service) RevokeExternal(ctx context.Context, id string) (bool, error) {
	s.mutex.Lock()
	defer s.mutex.Unlock()
	session, err := s.Session(ctx, id)
	if err != nil {
		return false, err
	}
	if !session.External {
		return false, storage.ErrForbidden
	}
	session.CredentialDigest, session.ExpiresAt = "", 0
	return true, saveRecord(ctx, s, "session:"+id, session)
}

func (s *Service) currentExternalSession(ctx context.Context, id string) (Session, error) {
	session, err := s.Session(ctx, id)
	if err != nil || !session.External || len(session.CredentialDigest) != 129 ||
		!strings.HasPrefix(session.CredentialDigest, s.credentialScope()) || time.Now().Unix() >= session.ExpiresAt {
		return Session{}, storage.ErrForbidden
	}
	return session, nil
}

func (s *Service) externalExecution(ctx context.Context, id, transport string) context.Context {
	return broker.WithCurrent(withExternalTransport(ctx, transport), func(now context.Context) error {
		_, err := s.currentExternalSession(now, id)
		return err
	})
}

func (s *Service) authenticateExternal(ctx context.Context, token string) (Session, error) {
	raw, exists := strings.CutPrefix(token, ExternalTokenPrefix)
	id, encoded, separated := strings.Cut(raw, ".")
	if !exists || !separated || !contract.IsID(id) || len(encoded) != 64 {
		return Session{}, storage.ErrForbidden
	}
	secret, err := hex.DecodeString(encoded)
	if err != nil {
		return Session{}, storage.ErrForbidden
	}
	defer clear(secret)
	session, err := s.currentExternalSession(ctx, id)
	digest := sha256.Sum256(secret)
	if err != nil || subtle.ConstantTimeCompare([]byte(session.CredentialDigest[65:]), []byte(hex.EncodeToString(digest[:]))) != 1 {
		return Session{}, storage.ErrForbidden
	}
	return session, nil
}

func (s *Service) External(ctx context.Context, token, transport string, request ExternalRequest, approval *ClientApprovalInput) (any, error) {
	if transport != "http" && transport != "mcp" {
		return nil, storage.ErrForbidden
	}
	session, err := s.authenticateExternal(ctx, token)
	if err != nil {
		return nil, err
	}
	if approval != nil && (transport != "mcp" || request.Action != "invoke") {
		return nil, invalid
	}
	responding := approval != nil && (approval.RequestState != "" || approval.Decision != "")
	if responding && (approval.RequestState == "" || len(approval.RequestState) > 128 ||
		approval.Decision != "approve" && approval.Decision != "reject") {
		return nil, storage.ErrForbidden
	}
	ctx = s.externalExecution(ctx, session.ID, transport)
	if request.Action == "session" {
		return session.SessionSummary, nil
	}
	if request.Action == "status" || request.Action == "check" {
		plan, err := s.confirmation(ctx, request.RequestID)
		if err != nil || plan.SessionID != session.ID || plan.Transport == "" || len(plan.Actions) != 1 {
			return nil, storage.ErrForbidden
		}
		if err := s.checkAction(ctx, plan, plan.Actions[0]); err != nil {
			return nil, err
		}
		if request.Action == "check" {
			plan, err = s.Check(ctx, plan.ID)
		}
		return plan.Public(), err
	}
	if request.Action == "catalog" && request.PluginKey == "" {
		visible := slices.DeleteFunc(s.domain.Plugins(ctx), func(plugin Plugin) bool { return plugin.Grant == NoGrant })
		return externalPage(visible, request.Offset, 16)
	}
	plugins := s.domain.Plugins(ctx)
	index := slices.IndexFunc(plugins, func(plugin Plugin) bool { return plugin.Key == request.PluginKey && plugin.Grant != NoGrant })
	if index < 0 {
		return nil, storage.ErrForbidden
	}
	plugin := plugins[index]
	operations := CatalogOperations(s.domain.Operations(ctx, plugin.Key, plugin.InstallationID))
	if plugin.Grant != WriteGrant {
		operations = slices.DeleteFunc(operations, func(operation CatalogOperation) bool { return operation.Effect == "write" })
	}
	if request.Action == "catalog" {
		return externalPage(operations, request.Offset, 16)
	}
	if request.Action != "invoke" || request.Input == nil {
		return nil, invalid
	}
	position := slices.IndexFunc(operations, func(operation CatalogOperation) bool { return operation.Key == request.Operation })
	if position < 0 {
		return nil, storage.ErrForbidden
	}
	operation := operations[position]
	if !operation.accepts(request.Input) {
		return nil, invalid
	}
	if operation.Effect == "read" || operation.Staging {
		if responding {
			return nil, invalid
		}
		return s.invoke(ctx, plugin.Key, plugin.InstallationID, operation.Key, request.Input, operation.Effect == "write")
	}
	if !contract.IsID(request.RequestID) {
		return nil, invalid
	}
	action, err := catalogAction(plugin, operation, request.Input, token, 60000)
	if err != nil {
		return nil, err
	}
	if responding {
		return s.resolveClientApproval(ctx, session.ID, request.RequestID, action, *approval)
	}
	clientCanApprove := approval != nil
	plan, err := s.submitExternal(ctx, session.ID, transport, request.RequestID, action, clientCanApprove)
	if err == nil && plan.Status == "pending" {
		if !clientCanApprove || plan.Transport != "mcp" {
			return plan.Public(), externalApprovalUnavailable
		}
		expires := strconv.FormatInt(time.Now().Add(3*time.Minute).Unix(), 10)
		return ExternalApprovalReply{Confirmation: plan.Public(), ApprovalPrompt: ClientApprovalPrompt{
			Message: plan.Actions[0].Title + "\n" + plan.Actions[0].Preview, RequestState: s.clientApprovalState(plan, expires),
		}}, nil
	}
	return plan.Public(), err
}

func (s *Service) clientApprovalState(plan Confirmation, expires string) string {
	mac := hmac.New(sha256.New, []byte(s.clientApprovalSecret))
	_, _ = mac.Write([]byte(plan.Fingerprint + "." + expires))
	return expires + "." + hex.EncodeToString(mac.Sum(nil))
}

func (s *Service) resolveClientApproval(ctx context.Context, sessionID, requestID string, action Action, approval ClientApprovalInput) (Confirmation, error) {
	plan, err := s.confirmation(ctx, requestID)
	if err != nil || plan.Transport != "mcp" {
		return Confirmation{}, storage.ErrForbidden
	}
	if err := matchExternalRequest(plan, sessionID, action); err != nil {
		return Confirmation{}, err
	}
	expires, _, _ := strings.Cut(approval.RequestState, ".")
	deadline, err := strconv.ParseInt(expires, 10, 64)
	if err != nil || time.Now().Unix() >= deadline || subtle.ConstantTimeCompare([]byte(approval.RequestState), []byte(s.clientApprovalState(plan, expires))) != 1 {
		return Confirmation{}, storage.ErrForbidden
	}
	decided, err := s.Decide(ctx, ConfirmationDecision{ConfirmationID: plan.ID, Decision: approval.Decision})
	return decided.Public(), err
}

func matchExternalRequest(plan Confirmation, sessionID string, action Action) error {
	if plan.SessionID != sessionID || plan.Transport == "" || len(plan.Actions) != 1 {
		return storage.ErrForbidden
	}
	retained := plan.Actions[0]
	if retained.PluginKey != action.PluginKey || retained.InstallationID != action.InstallationID ||
		retained.PackageDigest != action.PackageDigest || retained.Operation != action.Operation || !bytes.Equal(retained.Arguments, action.Arguments) {
		return storage.ErrConflict
	}
	return nil
}

func (s *Service) submitExternal(ctx context.Context, sessionID, transport, requestID string, action Action, clientCanApprove bool) (Confirmation, error) {
	s.mutex.Lock()
	plan, execute, err := s.prepareExternal(ctx, sessionID, transport, requestID, action, clientCanApprove)
	if execute {
		s.decisions[plan.ID] = make(chan struct{})
		s.workers.Add(1)
	}
	s.mutex.Unlock()
	if !execute {
		return plan, err
	}
	defer s.workers.Done()
	return s.executeDecision(ctx, plan)
}

func (s *Service) prepareExternal(ctx context.Context, sessionID, transport, requestID string, action Action, clientCanApprove bool) (Confirmation, bool, error) {
	if s.closed {
		return Confirmation{}, false, storage.ErrForbidden
	}
	session, err := s.currentExternalSession(ctx, sessionID)
	if err != nil {
		return Confirmation{}, false, err
	}
	previous, err := s.confirmation(ctx, requestID)
	if err == nil {
		if err := matchExternalRequest(previous, sessionID, action); err != nil {
			return Confirmation{}, false, err
		}
		return previous, false, nil
	}
	if !errors.Is(err, storage.ErrNotFound) {
		return Confirmation{}, false, err
	}
	action.ID, action.Status = requestID, "pending"
	plan := Confirmation{Version: confirmationVersion, ID: requestID, SessionID: sessionID, Owner: s.store.Scope(), Transport: transport, Status: "pending", Actions: []Action{action}}
	if err := s.checkAction(ctx, plan, action); err != nil {
		return Confirmation{}, false, err
	}
	plan.Automatic = automaticallyApproves(session.ApprovalMode, plan.Actions)
	if !plan.Automatic && !clientCanApprove {
		return Confirmation{}, false, externalApprovalUnavailable
	}
	plans, err := listRecords[Confirmation](ctx, s, "confirmation:", confirmationLimit)
	if err != nil || len(plans) >= confirmationLimit {
		if err == nil {
			err = busy
		}
		return Confirmation{}, false, err
	}
	plan.Fingerprint, err = planFingerprint(plan)
	if err != nil {
		return Confirmation{}, false, err
	}
	if plan.Automatic {
		plan, err = s.stageDecision(ctx, plan, nil)
		return plan, err == nil, err
	}
	return plan, false, saveRecord(ctx, s, "confirmation:"+plan.ID, plan)
}

func externalPage[T any](items []T, offset, limit int) (any, error) {
	if offset < 0 || offset > len(items) {
		return nil, invalid
	}
	end := min(offset+limit, len(items))
	var next *int
	if end < len(items) {
		next = &end
	}
	return map[string]any{"items": items[offset:end], "nextOffset": next}, nil
}
