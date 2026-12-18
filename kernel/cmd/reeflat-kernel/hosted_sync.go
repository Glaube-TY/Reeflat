package main

import (
	"context"
	"crypto/sha256"
	"crypto/x509"
	"encoding/hex"
	"encoding/pem"
	"errors"
	"net"
	"net/http"
	"net/url"
	"os"
	"strings"
	"sync"
	"sync/atomic"

	"github.com/Glaube-TY/Reeflat/kernel/catalog"
	"github.com/Glaube-TY/Reeflat/kernel/mobile"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
)

func webAccessOptions(address, webDirectory string) (httpServerOptions, error) {
	token, err := os.ReadFile(os.Getenv("REEFLAT_HTTP_TOKEN_FILE"))
	if err != nil || len(token) < 32 || len(token) > 256 || strings.ContainsAny(string(token), " \t\r\n") {
		return httpServerOptions{}, errors.New("a protected REEFLAT_HTTP_TOKEN_FILE is required for the Web Broker")
	}
	password, err := readWebPassword(os.Getenv("REEFLAT_ACCESS_PASSWORD_FILE"))
	if err != nil {
		return httpServerOptions{}, err
	}
	return httpServerOptions{Addr: address, WebDir: webDirectory, Password: password, SessionToken: string(token)}, nil
}

func serveHostedDocker(directory, installationDirectory, address, webDirectory, certificate, alias string, secrets platform.SecretProtector, listen func(*http.Server) error, safeMode bool) error {
	options, err := webAccessOptions(address, webDirectory)
	if err != nil {
		return err
	}
	var selectedHost atomic.Pointer[catalog.Host]
	options.SyncHandler = http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		if host := selectedHost.Load(); host != nil {
			host.ServeSync(writer, request)
			return
		}
		http.NotFound(writer, request)
	})
	options.PeerHandler = http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		if host := selectedHost.Load(); host != nil {
			host.ServePeerSync(writer, request)
			return
		}
		http.NotFound(writer, request)
	})
	advertise := func(host *catalog.Host) {
		selectedHost.Store(host)
		location, pin := dockerHubEndpoint(certificate, address, alias)
		host.SetHostedPeerAddress(location, pin)
		host.EnableSyncAuthority(location, pin)
	}
	runtime, err := mobile.OpenHosted(directory, installationDirectory, "Reeflat Docker", secrets, advertise, safeMode)
	if err != nil {
		return err
	}
	defer runtime.Close()
	options.Handle = runtime.Handle
	options.CloseViews = func(id string) {
		if host := selectedHost.Load(); host != nil {
			host.CloseViewClient(id)
		}
	}
	options.CancelSync = runtime.StopServing
	server := newHTTPServer(options)
	var ready sync.Once
	server.BaseContext = func(net.Listener) context.Context {
		ready.Do(runtime.ServiceReady)
		return context.Background()
	}
	return listen(server)
}

func dockerHubEndpoint(certificatePath string, listeners ...string) (string, string) {
	source, err := os.ReadFile(certificatePath)
	if err != nil {
		return "", ""
	}
	leaf, _ := pem.Decode(source)
	if leaf == nil || leaf.Type != "CERTIFICATE" {
		return "", ""
	}
	certificate, err := x509.ParseCertificate(leaf.Bytes)
	if err != nil {
		return "", ""
	}
	addresses := []string{}
	if address := os.Getenv("REEFLAT_HUB_PUBLIC_ADDRESS"); address != "" {
		addresses = append(addresses, address)
	}
	for _, listener := range listeners {
		addresses = append(addresses, "https://"+listener)
	}
	for _, address := range addresses {
		endpoint, err := url.Parse(address)
		if err == nil && endpoint.Scheme == "https" && certificate.VerifyHostname(endpoint.Hostname()) == nil {
			digest := sha256.Sum256(certificate.RawSubjectPublicKeyInfo)
			return address, hex.EncodeToString(digest[:])
		}
	}
	return "", ""
}
