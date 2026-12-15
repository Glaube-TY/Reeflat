package main

import (
	"bytes"
	"context"
	"crypto/hmac"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/lanpeer"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type httpServerOptions struct {
	Addr         string
	WebDir       string
	Handle       func(context.Context, []byte) broker.Response
	SyncHandler  http.Handler
	PeerHandler  http.Handler
	CancelSync   func()
	CancelEvents func()
	CloseViews   func(string)
	SessionToken string
	Password     *webPassword
	Desktop      bool
}

func requestOriginAllowed(r *http.Request) bool {
	scheme := "http"
	if r.TLS != nil {
		scheme = "https"
	}
	origins := r.Header.Values("Origin")
	return len(origins) == 0 || len(origins) == 1 && origins[0] == scheme+"://"+r.Host
}

func browserFrontend(r *http.Request) string {
	if r.Header.Get("Sec-CH-UA-Mobile") == "?1" || strings.Contains(strings.ToLower(r.UserAgent()), "mobile") {
		return "browser-mobile"
	}
	return "browser-desktop"
}

func newHTTPServer(opts httpServerOptions) *http.Server {
	mux := http.NewServeMux()
	clients := &webViewClients{active: make(map[string]*webViewClient), release: opts.CloseViews}

	// Health check endpoint for Docker / container orchestration
	mux.HandleFunc("/health", func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(http.StatusOK)
		_, _ = w.Write([]byte(`{"status":"healthy"}`))
	})

	// Mount Hub routes if Hub server is provided
	mountSync := func(prefix string, endpoint func(*http.Request) (string, bool), handler http.Handler) {
		mux.HandleFunc(prefix, func(w http.ResponseWriter, r *http.Request) {
			if _, ok := endpoint(r); !ok || handler == nil {
				http.NotFound(w, r)
				return
			}
			handler.ServeHTTP(w, r)
		})
	}
	mountSync(syncv1.CurrentPrefix+"/", syncv1.Endpoint, opts.SyncHandler)
	mountSync(lanpeer.Prefix, lanpeer.Endpoint, opts.PeerHandler)

	a := newHTTPAdmission()
	authorize := func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if !requestOriginAllowed(r) {
				http.Error(w, "forbidden", http.StatusForbidden)
				return
			}
			valid := func(auth string) bool {
				return opts.SessionToken != "" && hmac.Equal([]byte(auth), []byte("Bearer "+opts.SessionToken))
			}
			render := r.URL.Path == "/api/views/render"
			if !render && (len(r.Header.Values("Authorization")) != 1 || !valid(r.Header.Get("Authorization"))) {
				http.Error(w, "unauthorized", http.StatusUnauthorized)
				return
			}
			if !render {
				r.Body = http.MaxBytesReader(w, r.Body, 6*1024*1024)
			}
			pool := a.pool(w, r)
			if pool == nil || !a.acquire(w, r, pool) {
				return
			}
			defer func() { <-pool }()
			if r.Context().Err() != nil {
				return
			}
			if render {
				if !readRenderForm(w, r) {
					return
				}
				if !valid("Bearer " + r.PostForm.Get("accessToken")) {
					http.Error(w, "unauthorized", http.StatusUnauthorized)
					return
				}
			}
			if pool == a.events || pool == a.agents {
				body, err := readHTTPBody(w, io.LimitReader(r.Body, 16385))
				if err != nil || len(body) > 16384 {
					http.Error(w, "invalid_argument", http.StatusBadRequest)
					return
				}
				r.Body = io.NopCloser(bytes.NewReader(body))
			}
			w.Header().Set("X-Content-Type-Options", "nosniff")
			w.Header().Set("Cache-Control", "no-store")
			next.ServeHTTP(w, r)
		})
	}
	// Broker API endpoint for browser / Web client
	if opts.Handle != nil {
		mux.Handle("/api/auth/login", webLogin(opts))
		if opts.CloseViews != nil {
			mux.Handle("/api/views/client", authorize(clients))
		}
		mux.Handle("/api/broker", authorize(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if r.Method != http.MethodPost {
				http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
				return
			}

			body, err := readHTTPBody(w, r.Body)
			if err != nil {
				http.Error(w, "bad request", http.StatusBadRequest)
				return
			}

			ctx := broker.WithTransport(platform.WithFrontend(r.Context(), browserFrontend(r)), "http")

			ctx, finish, ok := clients.bind(ctx, r)
			if !ok {
				http.Error(w, "view_unavailable", http.StatusGone)
				return
			}
			if finish != nil {
				defer finish()
			}
			resp := opts.Handle(ctx, body)
			sendHTTPJSON(w, r, resp)
		})))
		mux.Handle("POST /api/views/render", authorize(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			body := r.PostForm.Get("document")
			if len(body) > 24*1024*1024 || !utf8.ValidString(body) {
				http.Error(w, "invalid_argument", http.StatusBadRequest)
				return
			}
			w.Header().Set("Content-Type", "text/html; charset=utf-8")
			w.Header().Set("Referrer-Policy", "no-referrer")
			w.Header().Set("Content-Security-Policy", "sandbox allow-scripts; default-src 'none'; script-src data: 'unsafe-inline'; style-src data: 'unsafe-inline'; img-src data:; font-src data:; connect-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'self'; object-src 'none'; frame-src 'none'; worker-src 'none'")
			controller := http.NewResponseController(w)
			_ = controller.SetWriteDeadline(time.Now().Add(30 * time.Second))
			defer controller.SetWriteDeadline(time.Time{})
			if _, err := io.WriteString(w, body); err != nil || controller.Flush() != nil {
				panic(http.ErrAbortHandler)
			}
		})))
		agents := externalAgentHandler(webAPI{opts.Handle})
		if opts.SessionToken == "" {
			agents = http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				http.Error(w, "unauthorized", http.StatusUnauthorized)
			})
		}
		mux.Handle("/api", agents)
		mux.Handle("/api/agent", agents)
		mux.Handle("/mcp/agent", agents)
		registerWebAPI(mux, opts, authorize, agents)
	}

	// Web UI static files with Single Page Application (SPA) fallback
	if opts.WebDir != "" {
		mux.HandleFunc("GET /api/docs", func(w http.ResponseWriter, r *http.Request) {
			http.Redirect(w, r, "/api/docs/", http.StatusTemporaryRedirect)
		})
		mux.HandleFunc("GET /api/docs/", func(w http.ResponseWriter, r *http.Request) {
			name := strings.TrimPrefix(r.URL.Path, "/api/docs/")
			if name == "" {
				name = "index.html"
			}
			if name != "index.html" && name != "bootstrap.js" && name != "swagger-ui.css" && name != "swagger-ui-bundle.js" && name != "THIRD_PARTY_NOTICES.txt" {
				http.NotFound(w, r)
				return
			}
			w.Header().Set("Cache-Control", "no-store")
			w.Header().Set("X-Content-Type-Options", "nosniff")
			w.Header().Set("Referrer-Policy", "no-referrer")
			w.Header().Set("Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; frame-ancestors 'none'; form-action 'self'")
			http.ServeFile(w, r, filepath.Join(opts.WebDir, "api/docs", name))
		})
		fs := http.Dir(opts.WebDir)
		fileServer := http.FileServer(fs)

		mux.HandleFunc("/", func(w http.ResponseWriter, r *http.Request) {
			// Don't intercept API routes
			if strings.HasPrefix(r.URL.Path, "/api/") || r.URL.Path == "/health" {
				http.NotFound(w, r)
				return
			}

			cleanPath := filepath.Clean(r.URL.Path)
			filePath := filepath.Join(opts.WebDir, cleanPath)

			info, err := os.Stat(filePath)
			if err == nil && !info.IsDir() {
				fileServer.ServeHTTP(w, r)
				return
			}

			// SPA fallback: serve index.html for client-side routing
			indexPath := filepath.Join(opts.WebDir, "index.html")
			if _, err := os.Stat(indexPath); err == nil {
				http.ServeFile(w, r, indexPath)
				return
			}

			fileServer.ServeHTTP(w, r)
		})
	}

	server := &http.Server{
		Addr:              opts.Addr,
		Handler:           mux,
		ReadHeaderTimeout: 5 * time.Second,
		IdleTimeout:       60 * time.Second,
	}
	server.RegisterOnShutdown(clients.close)
	if opts.CancelEvents != nil {
		server.RegisterOnShutdown(opts.CancelEvents)
	}
	if opts.CancelSync != nil {
		server.RegisterOnShutdown(opts.CancelSync)
	}
	return server
}
