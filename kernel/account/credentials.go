package account

import (
	"context"
	"net/http"
	"regexp"
	"strings"
)

type LinkedMethods struct {
	Email  string `json:"email"`
	Phone  string `json:"phone"`
	WeChat bool   `json:"wechat"`
}

type Methods struct {
	Identities []Identity             `json:"identities"`
	Actions    map[string]bool        `json:"actions"`
	Summary    *DisplayAccountSummary `json:"summary,omitempty"`
	Email      bool                   `json:"email"`
	Phone      bool                   `json:"phone"`
	WeChat     bool                   `json:"wechat"`
	Linked     *LinkedMethods         `json:"linked"`
}

type DisplayProfile struct {
	DisplayName string `json:"displayName"`
}

type DisplayNameEdit struct {
	DisplayName         string `json:"displayName"`
	ExpectedDisplayName string `json:"expectedDisplayName"`
}

func (c *Client) Profile(ctx context.Context, session *Session, edit *DisplayNameEdit) (DisplayProfile, error) {
	if !c.loginMethods() {
		return DisplayProfile{}, ErrUnavailable
	}
	if session == nil {
		return DisplayProfile{}, ErrAuthentication
	}
	method := http.MethodGet
	var input any
	if edit != nil {
		method, input = http.MethodPost, edit
	}
	source, err := c.send(ctx, method, "/api/profile", session.access, input)
	if err != nil {
		return DisplayProfile{}, err
	}
	var reply struct {
		DisplayName *string `json:"displayName"`
	}
	decode := exactObject
	if edit == nil {
		decode = displayObject
	}
	if decode(source, []string{"displayName"}, &reply) != nil || reply.DisplayName == nil ||
		len([]rune(*reply.DisplayName)) > 24 || strings.TrimSpace(*reply.DisplayName) != *reply.DisplayName {
		return DisplayProfile{}, responseFailure(method, ErrProtocol)
	}
	return DisplayProfile{DisplayName: *reply.DisplayName}, nil
}

var verificationCode = regexp.MustCompile(`^[0-9]{6}$`)

func (c *Client) Methods(ctx context.Context, session *Session) (Methods, error) {
	var methods Methods
	if !c.loginMethods() {
		return methods, ErrUnavailable
	}
	access := ""
	if session != nil {
		access = session.access
	}
	source, err := c.send(ctx, http.MethodGet, "/api/login/methods", access, nil)
	if err != nil {
		return methods, err
	}
	return decodeDisplayMethods(source, session)
}

func (c *Client) codeAccess(session *Session, action, recipient string) (string, error) {
	if !c.loginMethods() || !validAccountText(strings.TrimSpace(recipient), 254) {
		return "", ErrProtocol
	}
	switch action {
	case "register", "recover", "email-login", "phone":
		if session == nil {
			return "", nil
		}
	case "link-email", "link-phone":
		if session != nil {
			return session.access, nil
		}
	}
	return "", ErrConflict
}

func (c *Client) SendCode(ctx context.Context, session *Session, action, recipient string) (int, error) {
	access, err := c.codeAccess(session, action, recipient)
	if err != nil {
		return 0, err
	}
	source, err := c.send(ctx, http.MethodPost, "/api/login/code", access, map[string]string{"action": action, "recipient": recipient})
	if err != nil {
		return 0, err
	}
	var result struct{ RetryAfter int }
	if exactObject(source, []string{"retryAfter"}, &result) != nil || result.RetryAfter < 1 || result.RetryAfter > 300 {
		return 0, responseFailure(http.MethodPost, ErrProtocol)
	}
	return result.RetryAfter, nil
}

func (c *Client) VerifyCode(ctx context.Context, session *Session, action, recipient, code, password string) (*Session, error) {
	access, err := c.codeAccess(session, action, recipient)
	if err != nil {
		return nil, err
	}
	if !verificationCode.MatchString(code) || len(password) > 512 {
		return nil, ErrProtocol
	}
	source, err := c.send(ctx, http.MethodPost, "/api/login/verify", access, map[string]string{
		"action": action, "recipient": recipient, "code": code, "password": password,
	})
	if err != nil {
		return nil, err
	}
	if strings.HasPrefix(action, "link-") {
		var bound struct {
			Bound bool `json:"bound"`
		}
		if exactObject(source, []string{"bound"}, &bound) != nil || !bound.Bound {
			return nil, responseFailure(http.MethodPost, ErrProtocol)
		}
		return session, nil
	}
	result, err := DecodeSession(source)
	if err != nil {
		return nil, responseFailure(http.MethodPost, err)
	}
	if session != nil && result.AccountID() != session.AccountID() {
		return nil, ErrConflict
	}
	return result, nil
}
