package account

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"mime"
	"net/http"
	"net/url"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"sync/atomic"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type APIError struct {
	Code       string
	Status     int
	Unknown    bool
	RetryAfter int
}

func (e *APIError) Error() string { return e.Code }
func (e *APIError) Unwrap() error {
	if e.Unknown {
		return ErrUnknown
	}
	if e.Status == http.StatusUnauthorized {
		return ErrAuthentication
	}
	if e.Code == "entitlement_required" {
		return ErrEntitlement
	}
	return ErrUnavailable
}

type Client struct {
	base               *url.URL
	reeflat            bool
	http               *http.Client
	life               context.Context
	cancel             context.CancelFunc
	closed             atomic.Bool
	entitlementFloor   atomic.Int32
	installation       atomic.Pointer[string]
	workspaceDirectory atomic.Pointer[string]
}

var segmentPattern = regexp.MustCompile(`^[A-Za-z0-9._-]{1,128}$`)
var errorPattern = regexp.MustCompile(`^[a-z][a-z0-9_]{0,63}$`)

const reeflatAPIPath = "/api/reeflat"
const redemptionPath = "/api/redemption/redeem"

func NewServiceClient() (*Client, error) {
	return NewClient("https://api.reeflat.cn"+reeflatAPIPath, nil)
}

func NewClient(service string, provided *http.Client) (*Client, error) {
	origin, reeflat := strings.CutSuffix(service, reeflatAPIPath)
	normalized, err := NormalizeOrigin(origin)
	if err != nil || reeflat && strings.HasSuffix(origin, "/") {
		return nil, ErrProtocol
	}
	base, _ := url.Parse(normalized)
	original := http.DefaultTransport
	if provided != nil && provided.Transport != nil {
		original = provided.Transport
	}
	transport, ok := original.(*http.Transport)
	if !ok || transport.TLSClientConfig != nil && transport.TLSClientConfig.InsecureSkipVerify {
		return nil, ErrUnavailable
	}
	cloned := transport.Clone()
	if reeflat {
		cloned.Proxy = nil
	}
	cloned.MaxResponseHeaderBytes = 65536
	client := &http.Client{Transport: cloned, Timeout: 20 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	if provided != nil && provided.Timeout > 0 && provided.Timeout < client.Timeout {
		client.Timeout = provided.Timeout
	}
	life, cancel := context.WithCancel(context.Background())
	return &Client{base: base, reeflat: reeflat, http: client, life: life, cancel: cancel}, nil
}
func NormalizeOrigin(origin string) (string, error) {
	base, err := url.Parse(origin)
	if err != nil || base.Scheme != "https" || base.Hostname() == "" || base.User != nil || base.Opaque != "" || base.ForceQuery || base.RawQuery != "" || base.Fragment != "" || base.Path != "" && base.Path != "/" || base.RawPath != "" {
		return "", ErrProtocol
	}
	base.Host = strings.ToLower(base.Host)
	base.Path = "/"
	return base.String(), nil
}
func (c *Client) Origin() string         { return c.base.String() }
func (c *Client) ManagedAdmission() bool { return c.reeflat }
func (c *Client) loginMethods() bool     { return c.reeflat }
func (c *Client) PortalURL(action, language string) string {
	if !c.loginMethods() || action != "register" && action != "forgot" || language != "zh" && language != "en" {
		return ""
	}
	query := url.Values{"action": {action}, "lang": {language}}
	return c.base.ResolveReference(&url.URL{Path: reeflatAPIPath + "/portal", RawQuery: query.Encode()}).String()
}
func (c *Client) Close() {
	if !c.closed.Swap(true) {
		c.cancel()
		c.http.CloseIdleConnections()
	}
}

func (c *Client) send(ctx context.Context, method, path, access string, input any) ([]byte, error) {
	if c.closed.Load() {
		return nil, ErrUnavailable
	}
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	stop := context.AfterFunc(c.life, cancel)
	defer stop()
	var body []byte
	if input != nil {
		var err error
		body, err = json.Marshal(input)
		if err != nil || len(body) > 32768 {
			return nil, ErrProtocol
		}
	}
	path, query, _ := strings.Cut(path, "?")
	if c.reeflat {
		path = reeflatAPIPath + strings.TrimPrefix(path, "/api")
	}
	target := c.base.ResolveReference(&url.URL{Path: path, RawQuery: query})
	request, err := http.NewRequestWithContext(ctx, method, target.String(), bytes.NewReader(body))
	if err != nil {
		return nil, ErrProtocol
	}
	request.Header.Set("Accept", "application/json")
	switch path {
	case reeflatAPIPath + "/login/methods":
		request.Header.Set("X-Reeflat-Account-Contract", "capabilities-v2")
	case reeflatAPIPath + "/account", reeflatAPIPath + "/login", reeflatAPIPath + "/register",
		reeflatAPIPath + "/login/verify", reeflatAPIPath + "/login/claim", reeflatAPIPath + "/login/replace",
		reeflatAPIPath + "/token/refresh", reeflatAPIPath + "/browser/poll", reeflatAPIPath + "/redemption/redeem":
		request.Header.Set("X-Reeflat-Account-Contract", "membership-v1")
	}
	switch path {
	case reeflatAPIPath + "/login/methods", reeflatAPIPath + "/login", reeflatAPIPath + "/register", reeflatAPIPath + "/login/verify", reeflatAPIPath + "/browser/poll",
		reeflatAPIPath + "/login/replace", reeflatAPIPath + "/login/claim", reeflatAPIPath + "/hub/devices", reeflatAPIPath + "/hub/presence",
		reeflatAPIPath + "/sync/offers", reeflatAPIPath + "/sync/offers/ack", reeflatAPIPath + "/sync/offers/session",
		reeflatAPIPath + "/hub/selection", reeflatAPIPath + "/hub/selection/source", reeflatAPIPath + "/hub/selection/stage",
		reeflatAPIPath + "/hub/selection/activate", reeflatAPIPath + "/hub/selection/publish",
		reeflatAPIPath + "/hub/transfer", reeflatAPIPath + "/hub/transfer/verify":
		if header := c.installation.Load(); header != nil {
			request.Header.Set("X-Reeflat-Installation", *header)
		}
	}
	if access != "" {
		if !validBearer(access) {
			return nil, ErrProtocol
		}
		request.Header.Set("Authorization", "Bearer "+access)
	}
	if input != nil {
		request.Header.Set("Content-Type", "application/json; charset=utf-8")
	}
	response, err := c.http.Do(request)
	if err != nil {
		if method != http.MethodGet {
			return nil, &APIError{Code: "unknown", Unknown: true}
		}
		return nil, &APIError{Code: "account_network_error"}
	}
	defer response.Body.Close()
	if path == reeflatAPIPath+"/login/claim" && (response.StatusCode == http.StatusNotFound || response.StatusCode == http.StatusMethodNotAllowed) {
		return nil, &APIError{Code: "request_failed", Status: response.StatusCode}
	}
	source, readErr := io.ReadAll(io.LimitReader(response.Body, 1024*1024+1))
	if readErr != nil || len(source) > 1024*1024 {
		return nil, responseFailure(method, ErrProtocol)
	}
	media, _, mediaErr := mime.ParseMediaType(response.Header.Get("Content-Type"))
	if mediaErr != nil || media != "application/json" {
		return nil, responseFailure(method, ErrProtocol)
	}
	if response.StatusCode < 200 || response.StatusCode >= 300 {
		if response.StatusCode == http.StatusConflict {
			challenge, err := decodeDeviceLimit(source)
			if err != nil {
				return nil, responseFailure(method, err)
			}
			if challenge != nil {
				return nil, challenge
			}
		}
		var failure struct {
			Error string `json:"error"`
		}
		code := "request_failed"
		if exactObject(source, []string{"error"}, &failure) == nil && errorPattern.MatchString(failure.Error) {
			code = failure.Error
		}
		accountErr := &APIError{Code: code, Status: response.StatusCode}
		redemption := path == reeflatAPIPath+"/redemption/redeem"
		if redemption && response.StatusCode == http.StatusTooManyRequests && code == "redemption_rate_limited" {
			if seconds, err := strconv.Atoi(response.Header.Get("Retry-After")); err == nil && seconds > 0 && seconds <= 86400 {
				accountErr.RetryAfter = seconds
			}
		}
		knownRedemptionFailure := redemption && response.StatusCode == http.StatusServiceUnavailable &&
			(code == "redemption_disabled" || code == "account_service_unavailable")
		if method != http.MethodGet && !knownRedemptionFailure && (response.StatusCode >= 500 || response.StatusCode == http.StatusRequestTimeout || response.StatusCode >= 300 && response.StatusCode < 400) {
			return nil, &APIError{Code: "unknown", Status: response.StatusCode, Unknown: true}
		}
		return nil, accountErr
	}
	var object map[string]json.RawMessage
	if contract.Decode(source, &object) != nil || object == nil {
		return nil, responseFailure(method, ErrProtocol)
	}
	return source, nil
}
func responseFailure(method string, err error) error {
	if method == http.MethodGet {
		return err
	}
	return errors.Join(ErrUnknown, err)
}
func (c *Client) authenticate(ctx context.Context, path, email, password string) (*Session, error) {
	email = strings.TrimSpace(email)
	if !validAccountText(email, 320) || !validAccountText(password, 1024) {
		return nil, ErrProtocol
	}
	source, err := c.send(ctx, http.MethodPost, path, "", map[string]any{"email": email, "password": password})
	if err != nil {
		return nil, err
	}
	session, err := DecodeSession(source)
	if err != nil {
		return nil, responseFailure(http.MethodPost, err)
	}
	return session, nil
}
func (c *Client) Register(ctx context.Context, email, password string) (*Session, error) {
	return c.authenticate(ctx, "/api/register", email, password)
}
func (c *Client) Login(ctx context.Context, email, password string) (*Session, error) {
	return c.authenticate(ctx, "/api/login", email, password)
}
func (c *Client) Account(ctx context.Context, session *Session) (*Session, error) {
	if session == nil {
		return nil, ErrAuthentication
	}
	source, err := c.send(ctx, http.MethodGet, "/api/account", session.access, nil)
	if err != nil {
		return nil, err
	}
	var status accountWire
	if decodeDisplayStatus(source, &status) != nil {
		return nil, ErrProtocol
	}
	if status.Account.ID != session.profile.ID {
		return nil, ErrConflict
	}
	return status.withCredentials(*session), nil
}
func (c *Client) Refresh(ctx context.Context, session *Session) (*Session, error) {
	if session == nil {
		return nil, ErrAuthentication
	}
	source, err := c.send(ctx, http.MethodPost, "/api/token/refresh", "", map[string]any{"refreshToken": session.refresh})
	if err != nil {
		return nil, err
	}
	next, err := DecodeSession(source)
	if err != nil {
		return nil, responseFailure(http.MethodPost, err)
	}
	if next.profile.ID != session.profile.ID {
		return nil, errors.Join(ErrUnknown, ErrConflict)
	}
	return next, nil
}

// Current restores an expired managed session before a sync authorization changes local state.
func (c *Client) Current(ctx context.Context, session *Session) (*Session, error) {
	current, err := c.Account(ctx, session)
	if c.reeflat && session != nil && errors.Is(err, ErrAuthentication) {
		return c.Refresh(ctx, session)
	}
	return current, err
}
func (c *Client) revoke(ctx context.Context, session *Session, path string) error {
	if session == nil {
		return ErrAuthentication
	}
	source, err := c.send(ctx, http.MethodPost, path, session.access, nil)
	if err != nil {
		return err
	}
	var result struct {
		Revoked bool `json:"revoked"`
	}
	if exactObject(source, []string{"revoked"}, &result) != nil || !result.Revoked {
		return responseFailure(http.MethodPost, ErrProtocol)
	}
	return nil
}
func (c *Client) Logout(ctx context.Context, session *Session) error {
	return c.signOut(ctx, session, "/api/logout")
}
func (c *Client) RevokeAll(ctx context.Context, session *Session) error {
	return c.signOut(ctx, session, "/api/revoke")
}
func (c *Client) signOut(ctx context.Context, session *Session, path string) error {
	if c.reeflat && session != nil && !session.accessExpires.After(time.Now()) {
		next, err := c.Refresh(ctx, session)
		if err != nil {
			return err
		}
		session = next
	}
	return c.revoke(ctx, session, path)
}

type Device struct {
	DeviceID    string `json:"deviceId"`
	DisplayName string `json:"displayName"`
	Platform    string `json:"platform"`
	DataSpaceID string `json:"dataSpaceId"`
}

func validDevice(device Device) bool {
	return segmentPattern.MatchString(device.DeviceID) && segmentPattern.MatchString(device.DataSpaceID) && validAccountText(strings.TrimSpace(device.DisplayName), 128) && segmentPattern.MatchString(device.Platform)
}
func (c *Client) BindDevice(ctx context.Context, session *Session, device Device) error {
	if session == nil {
		return ErrAuthentication
	}
	if !validDevice(device) {
		return ErrProtocol
	}
	source, err := c.send(ctx, http.MethodPost, "/api/devices", session.access, device)
	if err != nil {
		return err
	}
	var result struct {
		Bound bool `json:"bound"`
	}
	if exactObject(source, []string{"bound"}, &result) != nil || !result.Bound {
		return responseFailure(http.MethodPost, ErrProtocol)
	}
	return nil
}
func (c *Client) RevokeDevice(ctx context.Context, session *Session, deviceID string) error {
	if !segmentPattern.MatchString(deviceID) {
		return ErrProtocol
	}
	return c.revoke(ctx, session, "/api/devices/"+deviceID+"/revoke")
}
func (c *Client) EntitlementKey(ctx context.Context) (EntitlementKey, error) {
	source, err := c.send(ctx, http.MethodGet, "/api/entitlement-key", "", nil)
	if err != nil {
		return EntitlementKey{}, err
	}
	return DecodeEntitlementKey(source)
}

type Proof struct {
	token  string
	key    EntitlementKey
	claims EntitlementClaims
}

func (*Proof) String() string              { return "AccountProof(<redacted>)" }
func (*Proof) GoString() string            { return "AccountProof(<redacted>)" }
func (p *Proof) Claims() EntitlementClaims { return p.claims }

// TrustedKey is public issuer metadata from verified HTTPS or protected storage, not a trust assertion.
func (p *Proof) TrustedKey() EntitlementKey { return p.key }

// EncodeCredential is for trusted protected storage or authenticated enrollment, never plugin output.
func (p *Proof) EncodeCredential() ([]byte, error) {
	return json.Marshal(struct {
		Token string         `json:"token"`
		Key   EntitlementKey `json:"key"`
	}{p.token, p.key})
}
func (p *Proof) MarshalJSON() ([]byte, error) { return json.Marshal(p.claims) }

// RestoreProof accepts only a credential recovered from trusted protected storage.
func RestoreProof(source []byte, accountID, deviceID, spaceID string, now time.Time) (*Proof, error) {
	var wire struct {
		Token string         `json:"token"`
		Key   EntitlementKey `json:"key"`
	}
	if len(source) > 32768 || exactObject(source, []string{"token", "key"}, &wire) != nil {
		return nil, ErrProtocol
	}
	var fields map[string]json.RawMessage
	if contract.Decode(source, &fields) != nil {
		return nil, ErrProtocol
	}
	key, err := DecodeEntitlementKey(fields["key"])
	if err != nil {
		return nil, err
	}
	claims, err := VerifyEntitlement(wire.Token, key, accountID, deviceID, spaceID, now)
	if err != nil {
		return nil, err
	}
	return &Proof{wire.Token, key, claims}, nil
}

// AuthorizeDevice obtains fresh account status and a proof from the same trusted HTTPS origin.
func (c *Client) AuthorizeDevice(ctx context.Context, session *Session, device Device, now time.Time) (*Proof, *Session, error) {
	return c.authorizeDevice(ctx, session, device, now, true)
}

func (c *Client) AuthorizeBoundDevice(ctx context.Context, session *Session, device Device, now time.Time) (*Proof, *Session, error) {
	return c.authorizeDevice(ctx, session, device, now, false)
}

func (c *Client) authorizeDevice(ctx context.Context, session *Session, device Device, now time.Time, bind bool) (*Proof, *Session, error) {
	if !validDevice(device) {
		return nil, nil, ErrProtocol
	}
	current, err := c.Current(ctx, session)
	if err != nil {
		return nil, nil, err
	}
	if !slices.Contains(current.entitlements, SelfHostedMultiDevice) {
		return nil, current, ErrEntitlement
	}
	if bind {
		if err := c.BindDevice(ctx, current, device); err != nil {
			return nil, current, err
		}
	}
	proof, err := c.RefreshBoundProof(ctx, current, device, now)
	return proof, current, err
}

func (c *Client) RefreshBoundProof(ctx context.Context, current *Session, device Device, now time.Time) (*Proof, error) {
	if current == nil {
		return nil, ErrAuthentication
	}
	if !validDevice(device) {
		return nil, ErrProtocol
	}
	if !slices.Contains(current.entitlements, SelfHostedMultiDevice) {
		return nil, ErrEntitlement
	}
	keyDocument, err := c.send(ctx, http.MethodGet, "/api/entitlement-key", "", nil)
	if err != nil {
		return nil, err
	}
	source, err := c.send(ctx, http.MethodPost, "/api/entitlements", current.access, map[string]any{"deviceId": device.DeviceID, "dataSpaceId": device.DataSpaceID})
	if err != nil {
		return nil, err
	}
	var reply struct {
		Token      string `json:"token"`
		Capability string `json:"capability"`
		IssuedAt   string `json:"issuedAt"`
	}
	if exactObject(source, []string{"token", "capability", "issuedAt"}, &reply) != nil {
		return nil, responseFailure(http.MethodPost, ErrProtocol)
	}
	var keyState map[string]json.RawMessage
	if contract.Decode(keyDocument, &keyState) != nil {
		return nil, ErrProtocol
	}
	floor := 1
	if raw, ok := keyState["minGeneration"]; ok {
		if json.Unmarshal(raw, &floor) != nil || floor < 1 || floor > 2147483647 {
			return nil, ErrProtocol
		}
	}
	// Never move a live issuer connection back to an older trusted key-set floor.
	if int32(floor) < c.entitlementFloor.Load() {
		return nil, ErrProtocol
	}
	key, err := selectEntitlementKey(keyDocument, reply.Token, floor)
	if err != nil {
		return nil, err
	}
	claims, err := VerifyEntitlement(reply.Token, key, current.profile.ID, device.DeviceID, device.DataSpaceID, now)
	stamp, stampErr := parseAccountTime(reply.IssuedAt)
	if err != nil || stampErr != nil || reply.Capability != SelfHostedMultiDevice || stamp.Unix() != claims.IssuedAt {
		return nil, responseFailure(http.MethodPost, ErrProtocol)
	}
	for {
		previous := c.entitlementFloor.Load()
		if int32(floor) < previous {
			return nil, ErrProtocol
		}
		if int32(floor) == previous || c.entitlementFloor.CompareAndSwap(previous, int32(floor)) {
			break
		}
	}
	return &Proof{reply.Token, key, claims}, nil
}
