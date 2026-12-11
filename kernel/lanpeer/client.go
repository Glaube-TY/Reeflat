package lanpeer

import (
	"bytes"
	"context"
	"crypto/tls"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/http"
	"net/url"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

var ErrUnreachable = errors.New("peer_unreachable")

type Client struct {
	http  *http.Client
	base  string
	token string
}

func Connect(ctx context.Context, peer *storage.PeerSync, device string, address syncpeer.LANAddress, presence *syncpeer.LANPresence) (*Client, error) {
	endpoint, err := address.Endpoint()
	if err != nil {
		return nil, err
	}
	now := time.Now()
	challenge, err := peer.Challenge(ctx, device, now)
	if err != nil {
		return nil, err
	}
	transport := &http.Transport{DialContext: (&net.Dialer{Timeout: 2 * time.Second}).DialContext,
		TLSHandshakeTimeout: 3 * time.Second, ResponseHeaderTimeout: 5 * time.Second, DisableCompression: true,
		TLSClientConfig: &tls.Config{MinVersion: tls.VersionTLS13, InsecureSkipVerify: true, VerifyConnection: func(state tls.ConnectionState) error {
			if len(state.PeerCertificates) == 0 {
				return syncpeer.ErrDenied
			}
			cert := state.PeerCertificates[0]
			if time.Now().Before(cert.NotBefore) || time.Now().After(cert.NotAfter) ||
				cert.VerifyHostname(endpoint.Addr().String()) != nil || syncpeer.Digest(cert.RawSubjectPublicKeyInfo) != address.ServerKey {
				return syncpeer.ErrDenied
			}
			return nil
		}},
	}
	client := &Client{http: &http.Client{Transport: transport, Timeout: time.Minute, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }},
		base: "https://" + endpoint.String() + Prefix}
	connected := false
	defer func() {
		if !connected {
			client.Close()
		}
	}()
	self := peer.LocalMember().DeviceID
	var reply proof
	if err := client.control(ctx, "offer", offer{self, challenge.BindLAN(self, "server")}, &reply); err != nil {
		return nil, err
	}
	if _, err := peer.Accept(ctx, device, challenge, reply.Signature, time.Now()); err != nil {
		return nil, err
	}
	if reply.Challenge.Audience != device || reply.Challenge.Role != "client" {
		return nil, syncpeer.ErrDenied
	}
	signature, err := peer.SignChallenge(ctx, reply.Challenge, time.Now())
	if err != nil {
		return nil, err
	}
	var granted grant
	if err := client.control(ctx, "accept", acceptance{self, reply.Challenge.Nonce, signature, presence}, &granted); err != nil {
		return nil, err
	}
	if len(granted.Token) != 26 {
		return nil, syncpeer.ErrDenied
	}
	client.token = granted.Token
	connected = true
	return client, nil
}

func (client *Client) Close() { client.http.CloseIdleConnections() }

func (client *Client) request(ctx context.Context, method, path string, source io.Reader) (io.ReadCloser, error) {
	request, err := http.NewRequestWithContext(ctx, method, client.base+path, source)
	if err != nil {
		return nil, err
	}
	if client.token != "" {
		request.Header.Set("Authorization", "Bearer "+client.token)
	}
	if source != nil {
		request.Header.Set("Content-Type", "application/json")
	}
	response, err := client.http.Do(request)
	if err != nil {
		return nil, errors.Join(ErrUnreachable, ctx.Err())
	}
	if response.StatusCode != http.StatusOK {
		defer response.Body.Close()
		if response.StatusCode == http.StatusNotFound {
			return nil, storage.ErrNotFound
		}
		message, _ := io.ReadAll(io.LimitReader(response.Body, 128))
		if string(bytes.TrimSpace(message)) == syncpeer.ErrEntitlement.Error() {
			return nil, syncpeer.ErrEntitlement
		}
		if response.StatusCode == http.StatusForbidden {
			return nil, syncpeer.ErrDenied
		}
		return nil, ErrUnreachable
	}
	return response.Body, nil
}

func (client *Client) control(ctx context.Context, path string, input, output any) error {
	raw, err := json.Marshal(input)
	if err != nil {
		return err
	}
	body, err := client.request(ctx, http.MethodPost, path, bytes.NewReader(raw))
	if err != nil {
		return err
	}
	defer body.Close()
	raw, err = io.ReadAll(io.LimitReader(body, maxControl+1))
	if err != nil {
		return err
	}
	if len(raw) > maxControl {
		return syncpeer.ErrInvalid
	}
	return syncv1.Decode(raw, output)
}

func (client *Client) Sealed(ctx context.Context, name string) (io.ReadCloser, error) {
	return client.request(ctx, http.MethodGet, "sealed?key="+url.QueryEscape(name), nil)
}
