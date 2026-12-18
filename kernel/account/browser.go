package account

import (
	"context"
	"net/http"
	"net/url"
	"regexp"
	"time"
)

var browserSecret = regexp.MustCompile(`^[a-f0-9]{64}$`)
var browserDisplayCode = regexp.MustCompile(`^[A-F0-9]{8}$`)
var wechatAppID = regexp.MustCompile(`^wx[a-fA-F0-9]{16}$`)

type BrowserLogin struct {
	URI       string
	Code      string
	ExpiresAt time.Time
	secret    string
	manage    bool
}

func (c *Client) BrowserStart(ctx context.Context, session *Session, mode, language string, embedded bool) (*BrowserLogin, error) {
	if !c.loginMethods() || mode != "signin" && mode != "manage" || language != "zh" && language != "en" {
		return nil, ErrUnavailable
	}
	access := ""
	if mode == "manage" {
		if session == nil {
			return nil, ErrAuthentication
		}
		access = session.access
	}
	path := "/api/browser/start"
	if embedded {
		path = "/api/browser/wechat/start"
	}
	source, err := c.send(ctx, http.MethodPost, path, access, map[string]string{"mode": mode, "language": language})
	if err != nil {
		return nil, err
	}
	var reply struct {
		Secret    string `json:"deviceCode"`
		Code      string `json:"code"`
		URI       string `json:"uri"`
		ExpiresAt string `json:"expiresAt"`
	}
	if exactObject(source, []string{"deviceCode", "code", "uri", "expiresAt"}, &reply) != nil || !browserSecret.MatchString(reply.Secret) || !browserDisplayCode.MatchString(reply.Code) {
		return nil, ErrProtocol
	}
	uri, err := url.Parse(reply.URI)
	if err != nil {
		return nil, ErrProtocol
	}
	if !c.validBrowserURI(uri, reply.Secret, embedded) {
		return nil, ErrProtocol
	}
	expiry, err := parseAccountTime(reply.ExpiresAt)
	if err != nil || !expiry.After(time.Now()) || expiry.After(time.Now().Add(6*time.Minute)) {
		return nil, ErrProtocol
	}
	return &BrowserLogin{URI: reply.URI, Code: reply.Code, ExpiresAt: expiry, secret: reply.Secret, manage: mode == "manage"}, nil
}

func (c *Client) validBrowserURI(uri *url.URL, secret string, embedded bool) bool {
	query, err := url.ParseQuery(uri.RawQuery)
	if err != nil {
		return false
	}
	if !embedded {
		launch := query.Get("launch")
		return len(query) == 1 && len(query["launch"]) == 1 && browserSecret.MatchString(launch) && launch != secret && c.base.ResolveReference(&url.URL{Path: reeflatAPIPath + "/browser", RawQuery: query.Encode()}).String() == uri.String()
	}
	callbackPath := reeflatAPIPath + "/browser/wechat/frame-callback"
	state := query.Get("state")
	if uri.Scheme != "https" || uri.Host != "open.weixin.qq.com" || uri.User != nil || uri.Opaque != "" || uri.RawPath != "" || uri.Path != "/connect/qrconnect" || uri.Fragment != "wechat_redirect" {
		return false
	}
	callback := c.base.ResolveReference(&url.URL{Path: callbackPath}).String()
	expected := url.Values{"appid": {query.Get("appid")}, "redirect_uri": {callback}, "response_type": {"code"}, "scope": {"snsapi_login"}, "state": {state}, "login_type": {"jssdk"}, "self_redirect": {"true"}}
	return wechatAppID.MatchString(query.Get("appid")) && browserSecret.MatchString(state) && state != secret && query.Encode() == expected.Encode()
}

func (c *Client) BrowserPoll(ctx context.Context, login *BrowserLogin, session *Session) (*Session, error) {
	if !c.loginMethods() || login == nil || !login.ExpiresAt.After(time.Now()) {
		return nil, &APIError{Code: "account_login_expired", Status: http.StatusGone}
	}
	access := ""
	if login.manage {
		if session == nil {
			return nil, ErrAuthentication
		}
		access = session.access
	}
	source, err := c.send(ctx, http.MethodPost, "/api/browser/poll", access, map[string]string{"deviceCode": login.secret})
	if err != nil {
		return nil, err
	}
	var waiting struct {
		Pending bool `json:"pending"`
	}
	if exactObject(source, []string{"pending"}, &waiting) == nil && waiting.Pending {
		return nil, nil
	}
	if login.manage {
		var bound struct {
			Bound bool `json:"bound"`
		}
		if exactObject(source, []string{"bound"}, &bound) != nil || !bound.Bound {
			return nil, responseFailure(http.MethodPost, ErrProtocol)
		}
		return session, nil
	}
	return DecodeSession(source)
}
