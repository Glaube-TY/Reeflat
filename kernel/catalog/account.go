package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"runtime"
	"slices"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type accountStatus struct {
	Supported bool   `json:"supported"`
	Portal    string `json:"portal,omitempty"`
	account.Status
}

type accountBrowserFlow struct {
	*account.BrowserLogin
	revision string
}

func (h *Host) accountDefinitions() []broker.Definition {
	definitions := []broker.Definition{}
	for _, operation := range []string{"status", "portal", "login", "register", "methods", "profile.read", "profile.update", "devices.read", "grants.read", "identity.unlink", "installation.release", "workspace-device.revoke", "code.send", "code.verify", "login.limit.status", "login.replace", "login.cancel", "browser.start", "wechat.start", "browser.poll", "refresh", "logout", "revoke", "proof", "proof.status", "proofs", "entitlement.redeem"} {
		mode := "write"
		if accountReadOperation(operation) {
			mode = "read"
		}
		descriptor := broker.Descriptor{OperationID: "platform.account." + operation, DomainOperationKey: mode}
		switch operation {
		case "entitlement.redeem":
			descriptor.InputSchema = json.RawMessage(`{"type":"object","properties":{"context":{"type":"string","format":"uuid"},"accountId":{"type":"string","minLength":1,"maxLength":128},"code":{"type":"string","minLength":1,"maxLength":64}},"required":["context","accountId","code"],"additionalProperties":false}`)
		case "login.limit.status", "login.cancel":
			descriptor.InputSchema = json.RawMessage(`{"type":"object","properties":{"context":{"type":"string","format":"uuid"}},"required":["context"],"additionalProperties":false}`)
		case "login.replace":
			descriptor.InputSchema = json.RawMessage(`{"type":"object","properties":{"context":{"type":"string","format":"uuid"},"deviceId":{"type":"string","minLength":43,"maxLength":43}},"required":["context","deviceId"],"additionalProperties":false}`)
		case "profile.read":
			descriptor.Description = "Read the display name of the current signed-in account."
			descriptor.InputSchema = json.RawMessage(`{"type":"object","properties":{"context":{"type":"string","format":"uuid"}},"required":["context"],"additionalProperties":false}`)
		case "profile.update":
			descriptor.Description = "Update the current account's display name after checking the last observed value."
			descriptor.InputSchema = json.RawMessage(`{"type":"object","properties":{"context":{"type":"string","format":"uuid"},"displayName":{"type":"string","minLength":1,"maxLength":24},"expectedDisplayName":{"type":"string","maxLength":24}},"required":["context","displayName","expectedDisplayName"],"additionalProperties":false}`)
		}
		if operation == "profile.read" || operation == "profile.update" {
			descriptor.OutputSchema = json.RawMessage(`{"type":"object","properties":{"displayName":{"type":"string","maxLength":24}},"required":["displayName"],"additionalProperties":false}`)
		}
		definitions = append(definitions, broker.Definition{
			Descriptor: descriptor,
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				result, err := h.accountCall(ctx, operation, input)
				if redeemed, ok := result.(membershipRedemption); ok && redeemed.Status != nil {
					redeemed.AuthorizationPending = h.refreshRedeemedAuthorization(ctx, redeemed.Status.Account.ID) != nil
					return redeemed, err
				}
				if status, ok := result.(accountStatus); operation == "refresh" && ok && status.Account != nil && status.Account.Membership != nil &&
					slices.Contains(status.Entitlements, account.SelfHostedMultiDevice) {
					return struct {
						accountStatus
						AuthorizationPending bool `json:"authorizationPending"`
					}{status, h.refreshRedeemedAuthorization(ctx, status.Account.ID) != nil}, err
				}
				return result, err
			},
		})
	}
	return definitions
}
func accountReadOperation(operation string) bool {
	return operation == "status" || operation == "portal" || operation == "login.limit.status" || operation == "proof.status" || operation == "proofs" || operation == "devices.read" || operation == "grants.read" || operation == "methods" || operation == "profile.read"
}

func (h *Host) accountCall(ctx context.Context, operation string, input json.RawMessage) (any, error) {
	var request struct {
		Context             string `json:"context"`
		RequestID           string `json:"requestId,omitempty"`
		Email               string `json:"email,omitempty"`
		Password            string `json:"password,omitempty"`
		Action              string `json:"action,omitempty"`
		Language            string `json:"language,omitempty"`
		Code                string `json:"code,omitempty"`
		AccountID           string `json:"accountId,omitempty"`
		Recipient           string `json:"recipient,omitempty"`
		DisplayName         string `json:"displayName,omitempty"`
		ExpectedDisplayName string `json:"expectedDisplayName,omitempty"`
		IdentityID          string `json:"identityId,omitempty"`
		InstallationID      string `json:"installationId,omitempty"`
		DeviceID            string `json:"deviceId,omitempty"`
	}
	var fields map[string]json.RawMessage
	proofRequest := operation == "proof" || operation == "proof.status"
	keys := []string{"context"}
	switch operation {
	case "entitlement.redeem":
		transport, frontend := broker.Transport(ctx), platform.Frontend(ctx)
		if transport != "" && (transport != "http" || h.backend != "docker" ||
			frontend != "browser-desktop" && frontend != "browser-mobile") {
			return nil, storage.ErrForbidden
		}
		keys = append(keys, "accountId", "code")
	case "login", "register":
		keys = append(keys, "email", "password")
	case "portal", "browser.start", "wechat.start":
		keys = append(keys, "action", "language")
	case "browser.poll":
		keys = append(keys, "code")
	case "proof", "proof.status":
		keys = append(keys, "requestId")
	case "login.replace", "workspace-device.revoke":
		keys = append(keys, "deviceId")
	case "identity.unlink":
		keys = append(keys, "identityId")
	case "installation.release":
		keys = append(keys, "installationId")
	case "profile.update":
		keys = append(keys, "displayName", "expectedDisplayName")
	case "code.send":
		keys = append(keys, "action", "recipient")
	case "code.verify":
		keys = append(keys, "action", "recipient", "code", "password")
	}
	if len(input) > 8192 || contract.Decode(input, &fields) != nil || contract.Decode(input, &request) != nil || len(fields) != len(keys) {
		return nil, errors.New("invalid_argument")
	}
	for _, key := range keys {
		if _, ok := fields[key]; !ok {
			return nil, errors.New("invalid_argument")
		}
	}
	if proofRequest {
		if _, ok := fields["requestId"]; !ok || !contract.IsID(request.RequestID) {
			return nil, errors.New("invalid_argument")
		}
	}
	if err := h.current(ctx); err != nil {
		return nil, err
	}
	if h.backend == "docker" && (operation == "identity.unlink" || operation == "installation.release" || operation == "workspace-device.revoke") {
		return nil, storage.ErrForbidden
	}
	if !accountReadOperation(operation) {
		if err := h.write(ctx); err != nil {
			return nil, err
		}
	}
	if request.Context != h.catalogContext {
		return nil, storage.ErrConflict
	}
	h.accountMu.Lock()
	defer h.accountMu.Unlock()
	if err := h.current(ctx); err != nil {
		return nil, err
	}
	if h.account == nil || h.secrets == nil {
		if operation == "status" {
			return accountStatus{Status: (*account.Session)(nil).Status()}, nil
		}
		if operation == "login.limit.status" {
			return nil, nil
		}
		return nil, platform.ErrUnavailable
	}
	if operation == "portal" {
		uri := h.account.PortalURL(request.Action, request.Language)
		if uri == "" {
			return nil, errors.New("invalid_argument")
		}
		return map[string]string{"state": "client-required", "uri": uri}, nil
	}
	portal := h.account.PortalURL("register", "zh")
	if operation == "proof.status" {
		return h.root.AccountProofOutcome(ctx, h.secrets, h.account.Origin(), request.RequestID)
	}
	if operation == "proofs" {
		return h.root.AccountProofs(ctx, h.secrets, h.account.Origin())
	}
	if operation == "login.limit.status" {
		if h.accountLimit == nil {
			return nil, nil
		}
		status := h.accountLimit.challenge.Status()
		status.PendingDeviceID = h.accountLimit.deviceID
		return status, nil
	}
	stored, err := h.root.ReadAccountSession(ctx, h.secrets, h.account.Origin())
	if err != nil {
		h.setSyncAccount(nil)
		return nil, err
	}
	if operation == "status" {
		if h.accountLimit != nil {
			return accountStatus{true, portal, (*account.Session)(nil).Status()}, nil
		}
		h.accountSyncChanged(stored.Session)
		return accountStatus{true, portal, stored.Session.Status()}, nil
	}
	if operation == "login.cancel" {
		if pending := h.accountLimit; pending != nil {
			if pending.requestID != "" || pending.revision != stored.Revision && (!pending.unclaimed || stored.Session != nil) {
				return nil, storage.ErrConflict
			}
			if pending.unclaimed && stored.Session != nil {
				if err := h.updateAccountSession(ctx, &stored, nil); err != nil {
					return nil, err
				}
			}
			h.accountLimit = nil
			h.accountSyncChanged(stored.Session)
		}
		return accountStatus{true, portal, stored.Session.Status()}, nil
	}
	if operation == "login.replace" {
		if err := h.replaceAccountLogin(ctx, &stored, request.DeviceID); err != nil {
			return nil, err
		}
		return accountStatus{true, portal, stored.Session.Status()}, nil
	}
	if h.accountLimit != nil {
		return nil, h.accountLimit.challenge
	}
	save := func(session *account.Session) (any, error) {
		if err := h.updateAccountSession(ctx, &stored, session); err != nil {
			return nil, err
		}
		h.accountSyncChanged(stored.Session)
		return accountStatus{true, portal, stored.Session.Status()}, nil
	}
	refreshSession := func() (*account.Session, error) {
		next, err := h.account.Refresh(ctx, stored.Session)
		if errors.Is(err, account.ErrAuthentication) {
			if _, saveErr := save(nil); saveErr != nil {
				return nil, saveErr
			}
			return nil, account.ErrAuthentication
		}
		if err != nil {
			return nil, err
		}
		if err := h.updateAccountSession(ctx, &stored, next); err != nil {
			return nil, err
		}
		claimed, failure := h.account.ClaimLogin(ctx, next)
		if _, err := h.claimExistingAccount(ctx, &stored, claimed, failure); err != nil {
			return nil, err
		}
		h.accountSyncChanged(stored.Session)
		return stored.Session, nil
	}
	withRefresh := func(call func(*account.Session) (any, error)) (any, error) {
		result, err := call(stored.Session)
		if !errors.Is(err, account.ErrAuthentication) || stored.Session == nil {
			return result, err
		}
		next, err := refreshSession()
		if err != nil {
			return nil, err
		}
		return call(next)
	}
	switch operation {
	case "entitlement.redeem":
		if stored.Session == nil {
			return nil, account.ErrAuthentication
		}
		if request.AccountID != stored.Session.AccountID() {
			return nil, storage.ErrConflict
		}
		if stored.Session.AccessExpired(time.Now()) && stored.Session.Status().RedemptionAvailable {
			if _, err := refreshSession(); err != nil {
				return nil, err
			}
		}
		return h.redeemMembership(ctx, &stored, request.Code, portal)
	case "profile.read", "profile.update":
		if operation == "profile.update" && (len(request.DisplayName) > 96 || len(request.ExpectedDisplayName) > 96 ||
			string(fields["displayName"]) == "null" || string(fields["expectedDisplayName"]) == "null") {
			return nil, errors.New("invalid_argument")
		}
		var edit *account.DisplayNameEdit
		if operation == "profile.update" {
			edit = &account.DisplayNameEdit{DisplayName: request.DisplayName, ExpectedDisplayName: request.ExpectedDisplayName}
		}
		if edit == nil {
			return h.account.Profile(ctx, stored.Session, nil)
		}
		return withRefresh(func(session *account.Session) (any, error) { return h.account.Profile(ctx, session, edit) })
	case "devices.read":
		return h.account.Devices(ctx, stored.Session, h.root.SpaceID())
	case "grants.read":
		return h.account.GrantHistory(ctx, stored.Session)
	case "identity.unlink", "installation.release", "workspace-device.revoke":
		return withRefresh(func(session *account.Session) (any, error) {
			switch operation {
			case "identity.unlink":
				return nil, h.account.UnlinkIdentity(ctx, session, request.IdentityID)
			case "installation.release":
				return nil, h.account.ReleaseInstallation(ctx, session, request.InstallationID)
			default:
				return nil, h.account.RevokeWorkspaceDevice(ctx, session, h.root.SpaceID(), request.DeviceID)
			}
		})
	case "methods":
		return h.account.Methods(ctx, stored.Session)
	case "code.send":
		return withRefresh(func(session *account.Session) (any, error) {
			seconds, err := h.account.SendCode(ctx, session, request.Action, request.Recipient)
			return map[string]int{"retryAfter": seconds}, err
		})
	case "code.verify":
		return withRefresh(func(session *account.Session) (any, error) {
			next, err := h.account.VerifyCode(ctx, session, request.Action, request.Recipient, request.Code, request.Password)
			if err != nil {
				h.retainAccountLimit(err, stored.Revision, false)
				return nil, err
			}
			return save(next)
		})
	case "browser.start", "wechat.start":
		if (request.Action == "manage") != (stored.Session != nil) {
			return nil, storage.ErrConflict
		}
		return withRefresh(func(session *account.Session) (any, error) {
			flow, err := h.account.BrowserStart(ctx, session, request.Action, request.Language, operation == "wechat.start")
			if err != nil {
				return nil, err
			}
			h.accountBrowser = &accountBrowserFlow{flow, stored.Revision}
			state := "client-required"
			if operation == "wechat.start" {
				state = "scan-required"
			}
			return map[string]any{"state": state, "uri": flow.URI, "code": flow.Code, "expiresAt": flow.ExpiresAt}, nil
		})
	case "browser.poll":
		flow := h.accountBrowser
		if flow == nil || request.Code != flow.Code || stored.Revision != flow.revision {
			return nil, storage.ErrConflict
		}
		session, err := h.account.BrowserPoll(ctx, flow.BrowserLogin, stored.Session)
		if err != nil {
			h.retainAccountLimit(err, stored.Revision, false)
			if h.accountLimit != nil {
				h.accountBrowser = nil
			}
			return nil, err
		}
		if session == nil {
			return map[string]bool{"pending": true}, nil
		}
		h.accountBrowser = nil
		if stored.Session != nil && session.AccountID() != stored.Session.AccountID() {
			return nil, storage.ErrConflict
		}
		return save(session)
	case "login", "register":
		var session *account.Session
		if operation == "login" {
			session, err = h.account.Login(ctx, request.Email, request.Password)
		} else {
			session, err = h.account.Register(ctx, request.Email, request.Password)
		}
		if err != nil {
			h.retainAccountLimit(err, stored.Revision, false)
			return nil, err
		}
		return save(session)
	case "refresh":
		if stored.Session != nil {
			claimed, failure := h.account.ClaimLogin(ctx, stored.Session)
			if _, err := h.claimExistingAccount(ctx, &stored, claimed, failure); err != nil {
				return nil, err
			}
		}
		session, err := h.account.Account(ctx, stored.Session)
		if errors.Is(err, account.ErrAuthentication) && stored.Session != nil {
			session, err = refreshSession()
			if err != nil {
				return nil, err
			}
			session, err = h.account.Account(ctx, session)
		}
		if err != nil {
			return nil, err
		}
		return save(session)
	case "logout", "revoke":
		previous := stored.Session
		result, err := save(nil)
		if err != nil {
			return nil, err
		}
		if previous == nil {
			return result, nil
		}
		if operation == "logout" {
			err = h.account.Logout(ctx, previous)
		} else {
			err = h.account.RevokeAll(ctx, previous)
		}
		if errors.Is(err, account.ErrAuthentication) {
			return result, nil
		}
		return result, err
	case "proof":
		if stored.Session == nil {
			return nil, account.ErrAuthentication
		}
		if !syncAccountEntitled(stored.Session) {
			return nil, account.ErrEntitlement
		}
		binding, err := h.root.ReadSyncBinding(ctx)
		if err != nil {
			return nil, err
		}
		if binding != nil && binding.AccountID != stored.Session.AccountID() {
			return nil, storage.ErrConflict
		}
		identity, err := h.root.SyncDeviceIdentity(ctx, h.secrets, h.catalogContext, false)
		if err != nil {
			return nil, err
		}
		if identity == nil {
			return nil, platform.ErrUnavailable
		}
		name, err := os.Hostname()
		if err != nil || name == "" {
			return nil, platform.ErrUnavailable
		}
		retained, fresh, err := h.root.BeginAccountProof(ctx, h.secrets, h.account.Origin(), request.RequestID, stored.Revision)
		if err != nil {
			return nil, err
		}
		if !fresh {
			return accountProofResponse(retained)
		}
		if err := h.current(ctx); err != nil {
			return nil, errors.Join(storage.ErrUnknown, err)
		}
		proof, current, proofErr := h.account.AuthorizeDevice(ctx, stored.Session, account.Device{DeviceID: identity.DeviceID, DataSpaceID: identity.DataSpaceID, DisplayName: name, Platform: runtime.GOOS}, time.Now().UTC())
		if current != nil {
			if _, err := save(current); err != nil {
				return nil, err
			}
		}
		if errors.Is(proofErr, account.ErrUnknown) {
			return retained, proofErr
		}
		if err := h.current(ctx); err != nil {
			return retained, errors.Join(storage.ErrUnknown, err)
		}
		failure := ""
		if proofErr != nil {
			failure = broker.ErrorCode(proofErr)
		}
		completed, err := h.root.CompleteAccountProof(ctx, h.secrets, h.account.Origin(), request.RequestID, stored.Revision, proof, failure)
		if err != nil {
			return retained, errors.Join(storage.ErrUnknown, err)
		}
		return completed, proofErr
	default:
		return nil, errors.New("invalid_argument")
	}
}

func accountProofResponse(outcome *storage.AccountProofOutcome) (any, error) {
	if outcome.Outcome == "confirmed" {
		return outcome, nil
	}
	if outcome.Outcome == "unknown" {
		return outcome, storage.ErrUnknown
	}
	code := *outcome.Error
	for _, err := range []error{account.ErrAuthentication, account.ErrEntitlement, account.ErrConflict, account.ErrUnavailable, account.ErrProtocol} {
		if code == err.Error() {
			return outcome, err
		}
	}
	if code == "internal_error" {
		return outcome, errors.New("account_result_unavailable")
	}
	return outcome, &account.APIError{Code: code, Status: 400}
}
