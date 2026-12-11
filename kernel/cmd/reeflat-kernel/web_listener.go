package main

import (
	"context"
	"errors"
	"fmt"
	"net"
	"net/http"
	"time"
)

func serveWeb(ctx context.Context, server *http.Server, alias, redirect, cert, key string) error {
	if (cert == "") != (key == "") {
		return fmt.Errorf("both HTTPS certificate and key are required")
	}
	addresses := []string{server.Addr}
	if alias != "" {
		if alias == server.Addr {
			return fmt.Errorf("HTTP alias must use a different listening address")
		}
		addresses = append(addresses, alias)
	}
	var portal *http.Server
	if redirect != "" {
		host, _, err := net.SplitHostPort(server.Addr)
		if err != nil || cert == "" || host == "" || net.ParseIP(host).IsUnspecified() {
			return fmt.Errorf("HTTPS redirect requires a concrete HTTPS listening address")
		}
		portal = &http.Server{Addr: redirect, ReadHeaderTimeout: 5 * time.Second, ReadTimeout: 10 * time.Second, WriteTimeout: 10 * time.Second, MaxHeaderBytes: 8192, Handler: httpsRedirect("https://" + server.Addr + "/")}
		addresses = append(addresses, redirect)
	}
	listeners := []net.Listener{}
	defer func() {
		for _, listener := range listeners {
			_ = listener.Close()
		}
	}()
	for _, address := range addresses {
		listener, err := net.Listen("tcp", address)
		if err != nil {
			return err
		}
		listeners = append(listeners, listener)
	}
	results := make(chan error, len(listeners))
	for index, listener := range listeners {
		go func() {
			if portal != nil && index == len(listeners)-1 {
				results <- portal.Serve(listener)
			} else if cert != "" {
				results <- server.ServeTLS(listener, cert, key)
			} else {
				results <- server.Serve(listener)
			}
		}()
	}
	var err error
	select {
	case <-ctx.Done():
	case err = <-results:
	}
	shutdown, cancel := context.WithTimeout(context.Background(), 8*time.Second)
	defer cancel()
	if server.Shutdown(shutdown) != nil {
		_ = server.Close()
	}
	if portal != nil && portal.Shutdown(shutdown) != nil {
		_ = portal.Close()
	}
	if errors.Is(err, http.ErrServerClosed) {
		return nil
	}
	return err
}

func httpsRedirect(target string) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Cache-Control", "no-store")
		if r.Method != http.MethodGet && r.Method != http.MethodHead {
			w.Header().Set("Allow", "GET, HEAD")
			http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
			return
		}
		http.Redirect(w, r, target, http.StatusTemporaryRedirect)
	})
}
