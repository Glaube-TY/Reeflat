package main

import (
	"context"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/hex"
	"encoding/json"
	"io"
	"net"
	"net/http"
	"runtime/debug"
	"strings"
	"sync"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type desktopHTTP struct {
	mu     sync.Mutex
	server *http.Server
	cancel context.CancelFunc
}

func (service *desktopHTTP) close() {
	service.mu.Lock()
	defer service.mu.Unlock()
	service.stop()
}

func (service *desktopHTTP) stop() {
	if service.server != nil {
		service.cancel()
		deadline, cancel := context.WithTimeout(context.Background(), 3*time.Second)
		if service.server.Shutdown(deadline) != nil {
			_ = service.server.Close()
		}
		cancel()
		service.server = nil
	}
}

func (service *desktopHTTP) wrap(handle func(context.Context, []byte) broker.Response, root *storage.Root) func(context.Context, []byte) broker.Response {
	return func(ctx context.Context, source []byte) broker.Response {
		var request struct {
			ID          string `json:"id"`
			OperationID string `json:"operationId"`
			Input       struct {
				Guard string `json:"guard"`
			} `json:"input"`
		}
		if json.Unmarshal(source, &request) != nil {
			return handle(ctx, source)
		}
		switch request.OperationID {
		case "native.desktop.background":
			debug.FreeOSMemory()
			return broker.Response{ID: request.ID, OK: true}
		case "native.desktop-http.close", "native.desktop-http.open":
		default:
			return handle(ctx, source)
		}
		reply := broker.Response{ID: request.ID, Code: "forbidden"}
		service.mu.Lock()
		defer service.mu.Unlock()
		if request.OperationID == "native.desktop-http.close" {
			service.stop()
			return broker.Response{ID: request.ID, OK: true}
		}
		guard, err := hex.DecodeString(request.Input.Guard)
		if err != nil || len(guard) != 32 {
			return reply
		}
		settings, err := root.ReadLocalAPI(ctx, root.DeviceID())
		if err != nil || !settings.Enabled || settings.Token == "" {
			return reply
		}
		listener, err := net.Listen("tcp4", "127.0.0.1:0")
		if err != nil {
			reply.Code = "port_unavailable"
			return reply
		}
		service.stop()
		base, cancel := context.WithCancel(context.Background())
		service.cancel = cancel
		service.server = &http.Server{
			BaseContext:       func(net.Listener) context.Context { return base },
			Handler:           desktopHTTPHandler(handle, settings.Token, request.Input.Guard),
			ReadHeaderTimeout: 5 * time.Second,
			ReadTimeout:       30 * time.Second,
			IdleTimeout:       5 * time.Second,
			MaxHeaderBytes:    16 * 1024,
		}
		go service.server.Serve(listener)
		return broker.Response{ID: request.ID, OK: true, Result: listener.Addr().(*net.TCPAddr).Port}
	}
}

func desktopHTTPHandler(handle func(context.Context, []byte) broker.Response, token, guard string) http.Handler {
	privateAPI := webAPI{handle}
	var deliveriesMu sync.Mutex
	deliveries := map[string][]broker.SystemReceipt{}
	observe := func(ctx context.Context, receipts []broker.SystemReceipt) broker.Response {
		groups := map[string][]string{}
		for _, receipt := range receipts {
			groups[receipt.InstallationID] = append(groups[receipt.InstallationID], receipt.RequestID)
		}
		for installation, requests := range groups {
			reply := privateAPI.call(ctx, "platform.system.actions.observe", map[string]any{"installationId": installation, "requestIds": requests})
			if !reply.OK {
				return reply
			}
		}
		return broker.Response{OK: true}
	}
	bounded := func(ctx context.Context, wire []byte) broker.Response {
		reply := handle(ctx, wire)
		encoded, err := contract.MarshalJSON(reply)
		if err != nil || len(encoded) > 2*1024*1024 {
			return broker.Response{ID: reply.ID, Code: "result_too_large"}
		}
		receipts := reply.SystemReceipts
		reply.SystemReceipts = nil
		if len(receipts) == 0 || reply.Code == "unknown" || reply.Code == "plugin_outcome_unknown" {
			return reply
		}
		if broker.Transport(ctx) == "mcp" && reply.OK {
			if settled := observe(broker.WithTransport(ctx, ""), receipts); !settled.OK {
				return broker.Response{ID: reply.ID, Code: "plugin_outcome_unknown"}
			}
			return reply
		}
		deliveriesMu.Lock()
		defer deliveriesMu.Unlock()
		if len(deliveries) >= 128 {
			return broker.Response{ID: reply.ID, Code: "plugin_outcome_unknown"}
		}
		deliveries[reply.ID] = receipts
		reply.SystemDelivery = reply.ID
		return reply
	}
	api := webAPI{bounded}
	mux := http.NewServeMux()
	authorize := func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if subtle.ConstantTimeCompare([]byte(r.Header.Get("Authorization")), []byte("Bearer "+token)) != 1 {
				http.Error(w, "unauthorized", http.StatusUnauthorized)
				return
			}
			next.ServeHTTP(w, r)
		})
	}
	streaming := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ctx := platform.WithFrontend(r.Context(), "service")
		if r.Method == http.MethodGet {
			operations, err := api.operations(ctx, "http")
			if err != nil {
				http.Error(w, "unavailable", 503)
				return
			}
			w.Header().Set("Content-Type", "application/json")
			_ = json.NewEncoder(w).Encode(broker.Response{OK: true, Result: operations})
			return
		}
		var request struct {
			Format      int    `json:"format"`
			ID          string `json:"id"`
			OperationID string `json:"operationId"`
			Input       any    `json:"input"`
		}
		body, err := io.ReadAll(r.Body)
		if err != nil || contract.DecodePackageControl(body, &request) != nil || request.Format != 1 || len(request.ID) == 0 || len(request.ID) > 64 || len(request.OperationID) > 128 {
			http.Error(w, "invalid_argument", http.StatusBadRequest)
			return
		}
		reply := api.invoke(ctx, request.OperationID, request.Input, "http", "")
		reply.ID = request.ID
		w.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(w).Encode(reply)
	})
	mux.Handle("GET /api/operations", authorize(streaming))
	mux.Handle("POST /api/broker", authorize(streaming))
	mux.Handle("POST /api/observed", authorize(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var request struct {
			Delivery string `json:"delivery"`
		}
		body, err := io.ReadAll(http.MaxBytesReader(w, r.Body, 512))
		if err != nil || contract.Decode(body, &request) != nil || len(request.Delivery) != 36 {
			http.Error(w, "invalid_argument", http.StatusBadRequest)
			return
		}
		deliveriesMu.Lock()
		receipts := deliveries[request.Delivery]
		deliveriesMu.Unlock()
		reply := broker.Response{Code: "not_found"}
		if len(receipts) != 0 {
			reply = observe(r.Context(), receipts)
			if reply.OK {
				deliveriesMu.Lock()
				delete(deliveries, request.Delivery)
				deliveriesMu.Unlock()
			}
		}
		reply.ID = request.Delivery
		w.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(w).Encode(reply)
	})))
	agents := externalAgentHandler(api, true)
	mux.Handle("/api", agents)
	mux.Handle("/api/agent", agents)
	mux.Handle("/mcp/agent", agents)
	registerWebAPI(mux, httpServerOptions{Handle: bounded, Desktop: true}, authorize, agents)
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if nonce, found := strings.CutPrefix(r.URL.Path, "/_desktop/verify/"); found && r.Method == http.MethodGet && len(nonce) == 32 {
			if _, err := hex.DecodeString(nonce); err == nil {
				proof := sha256.Sum256([]byte(guard + ":" + nonce))
				w.Header().Set("X-Reeflat-Desktop-Proof", hex.EncodeToString(proof[:]))
				w.WriteHeader(http.StatusNoContent)
				return
			}
		}
		if subtle.ConstantTimeCompare([]byte(r.Header.Get("X-Reeflat-Desktop-Guard")), []byte(guard)) != 1 || !requestOriginAllowed(r) {
			http.Error(w, "forbidden", http.StatusForbidden)
			return
		}
		r.Header.Del("X-Reeflat-View")
		if r.Method == http.MethodPost && strings.Split(r.Header.Get("Content-Type"), ";")[0] != "application/json" {
			http.Error(w, "invalid_content_type", http.StatusUnsupportedMediaType)
			return
		}
		w.Header().Set("Cache-Control", "no-store")
		w.Header().Set("X-Content-Type-Options", "nosniff")
		r.Body = http.MaxBytesReader(w, r.Body, 6*1024*1024)
		mux.ServeHTTP(w, r)
	})
}
