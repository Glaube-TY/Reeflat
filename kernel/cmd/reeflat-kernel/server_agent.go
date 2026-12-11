package main

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"mime"
	"net/http"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/agent"
	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/internal/buildinfo"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/modelcontextprotocol/go-sdk/auth"
	"github.com/modelcontextprotocol/go-sdk/mcp"
)

const statelessAgentMCPVersion = "2026-07-28"

func externalAgentHandler(api webAPI, desktop ...bool) http.Handler {
	call := func(ctx context.Context, token, transport string, request agent.ExternalRequest, approval *agent.ClientApprovalInput) broker.Response {
		ctx = broker.WithTransport(platform.WithFrontend(ctx, "service"), transport)
		return api.call(ctx, "platform.agent.external.call", map[string]any{"token": token, "call": request, "approval": approval})
	}
	httpAgent := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mediaType, _, err := mime.ParseMediaType(r.Header.Get("Content-Type"))
		if err != nil || mediaType != "application/json" {
			http.Error(w, "invalid_content_type", http.StatusUnsupportedMediaType)
			return
		}
		source, err := io.ReadAll(http.MaxBytesReader(w, r.Body, 65536))
		var request agent.ExternalRequest
		if err != nil || contract.Decode(source, &request) != nil {
			http.Error(w, "invalid_argument", http.StatusBadRequest)
			return
		}
		reply := call(r.Context(), strings.TrimPrefix(r.Header.Get("Authorization"), "Bearer "), "http", request, nil)
		w.Header().Set("Content-Type", "application/json")
		if reply.Code == "forbidden" {
			w.WriteHeader(http.StatusForbidden)
		}
		_ = json.NewEncoder(w).Encode(reply)
	})
	dialogs := make(chan struct{}, 4)
	serverForRequest := func(r *http.Request) *mcp.Server {
		token := strings.TrimPrefix(r.Header.Get("Authorization"), "Bearer ")
		server := mcp.NewServer(&mcp.Implementation{Name: "Reeflat Agent", Version: buildinfo.Version}, nil)
		mcp.AddTool(server, &mcp.Tool{Name: "reeflat_agent", Description: "Discover authorized operations, invoke with the session approval mode, or check the original write. Use a UUIDv7 requestId for writes, status and check. Writes requiring approval need a trusted MCP client with form support. If the prompt is interrupted, retry the same requestId."}, func(ctx context.Context, toolCall *mcp.CallToolRequest, request agent.ExternalRequest) (*mcp.CallToolResult, any, error) {
			invoke := func(approval *agent.ClientApprovalInput) broker.Response {
				return call(ctx, token, "mcp", request, approval)
			}
			result, err := externalAgentApproval(ctx, toolCall, request.Action, invoke, dialogs)
			return result, nil, err
		})
		return server
	}
	stateless := mcp.NewStreamableHTTPHandler(serverForRequest, &mcp.StreamableHTTPOptions{Stateless: true, JSONResponse: true})
	interactive := mcp.NewStreamableHTTPHandler(serverForRequest, &mcp.StreamableHTTPOptions{SessionTimeout: 5 * time.Minute})
	authenticate := auth.RequireBearerToken(func(ctx context.Context, token string, _ *http.Request) (*auth.TokenInfo, error) {
		reply := call(ctx, token, "mcp", agent.ExternalRequest{Action: "session"}, nil)
		session, ok := reply.Result.(agent.SessionSummary)
		if !reply.OK || !ok {
			return nil, auth.ErrInvalidToken
		}
		return &auth.TokenInfo{UserID: session.ID, Expiration: time.Unix(session.ExpiresAt, 0)}, nil
	}, nil)
	mcpAgent := authenticate(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		r.Body = http.MaxBytesReader(w, r.Body, 65536)
		if r.Header.Get("MCP-Protocol-Version") < statelessAgentMCPVersion {
			needsSession, valid := legacyMCPSession(w, r)
			if !valid {
				return
			}
			if needsSession {
				interactive.ServeHTTP(w, r)
				return
			}
		}
		stateless.ServeHTTP(w, r)
	}))
	mux := http.NewServeMux()
	mux.Handle("POST /api", httpAgent)
	mux.Handle("POST /api/agent", httpAgent)
	mux.Handle("POST /mcp", mcpAgent)
	mux.Handle("POST /mcp/agent", mcpAgent)
	mux.Handle("DELETE /mcp", mcpAgent)
	mux.Handle("DELETE /mcp/agent", mcpAgent)
	if len(desktop) != 0 && desktop[0] {
		mux.Handle("GET /mcp", mcpAgent)
		mux.Handle("GET /mcp/agent", mcpAgent)
	}
	active := make(chan struct{}, 8)
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if !requestOriginAllowed(r) {
			http.Error(w, "forbidden", http.StatusForbidden)
			return
		}
		credential := r.Header.Get("Authorization")
		if !strings.HasPrefix(credential, "Bearer "+agent.ExternalTokenPrefix) || len(credential) != len("Bearer "+agent.ExternalTokenPrefix)+101 {
			http.Error(w, "unauthorized", http.StatusUnauthorized)
			return
		}
		select {
		case active <- struct{}{}:
			defer func() { <-active }()
		default:
			http.Error(w, "busy", http.StatusTooManyRequests)
			return
		}
		w.Header().Set("Cache-Control", "no-store")
		w.Header().Set("X-Content-Type-Options", "nosniff")
		response := http.NewResponseController(w)
		_ = response.SetReadDeadline(time.Now().Add(30 * time.Second))
		defer response.SetReadDeadline(time.Time{})
		mux.ServeHTTP(w, r)
	})
}

func legacyMCPSession(w http.ResponseWriter, r *http.Request) (bool, bool) {
	if r.Header.Get("Mcp-Session-Id") != "" {
		return true, true
	}
	if r.Method != http.MethodPost || r.Header.Get("MCP-Protocol-Version") >= statelessAgentMCPVersion {
		return false, true
	}
	source, err := io.ReadAll(r.Body)
	_ = r.Body.Close()
	if err != nil {
		var oversized *http.MaxBytesError
		if errors.As(err, &oversized) {
			http.Error(w, "body_too_large", http.StatusRequestEntityTooLarge)
		} else {
			http.Error(w, "invalid_argument", http.StatusBadRequest)
		}
		return false, false
	}
	r.Body = io.NopCloser(bytes.NewReader(source))
	var request struct {
		Method string `json:"method"`
	}
	return json.Unmarshal(source, &request) == nil && request.Method == "initialize", true
}

func externalAgentApproval(ctx context.Context, toolCall *mcp.CallToolRequest, action string, invoke func(*agent.ClientApprovalInput) broker.Response, dialogs chan struct{}) (*mcp.CallToolResult, error) {
	capabilities := toolCall.ClientCapabilities()
	supportsForm := action == "invoke" && capabilities != nil && capabilities.Elicitation != nil &&
		(capabilities.Elicitation.Form != nil || capabilities.Elicitation.URL == nil)
	if toolCall.Params.RequestState != "" || len(toolCall.Params.InputResponses) != 0 {
		answer, ok := toolCall.Params.InputResponses["approval"].(*mcp.ElicitResult)
		decision := clientApprovalDecision(answer)
		if !supportsForm || !ok || len(toolCall.Params.InputResponses) != 1 || decision == "" || toolCall.Params.RequestState == "" {
			return mcpResult(broker.Response{Code: "invalid_argument"})
		}
		return mcpResult(invoke(&agent.ClientApprovalInput{RequestState: toolCall.Params.RequestState, Decision: decision}))
	}
	if !supportsForm {
		return mcpResult(invoke(nil))
	}
	reply := invoke(&agent.ClientApprovalInput{})
	pending, ok := reply.Result.(agent.ExternalApprovalReply)
	if !reply.OK || !ok {
		return mcpResult(reply)
	}
	prompt := &mcp.ElicitParams{
		Mode: "form", Message: pending.ApprovalPrompt.Message,
		RequestedSchema: json.RawMessage(`{"type":"object","properties":{"confirm":{"type":"boolean","title":"Approve"}},"required":["confirm"]}`),
	}
	if toolCall.ProtocolVersion() >= statelessAgentMCPVersion {
		return &mcp.CallToolResult{InputRequests: mcp.InputRequestMap{"approval": prompt}, RequestState: pending.ApprovalPrompt.RequestState}, nil
	}
	reply.Result = pending.Confirmation
	select {
	case dialogs <- struct{}{}:
		defer func() { <-dialogs }()
	default:
		return mcpResult(reply)
	}
	waiting, cancel := context.WithTimeout(ctx, 2*time.Minute)
	defer cancel()
	answer, err := toolCall.Session.Elicit(waiting, prompt)
	if decision := clientApprovalDecision(answer); err == nil && decision != "" {
		return mcpResult(invoke(&agent.ClientApprovalInput{RequestState: pending.ApprovalPrompt.RequestState, Decision: decision}))
	}
	return mcpResult(reply)
}

func clientApprovalDecision(answer *mcp.ElicitResult) string {
	if answer != nil {
		switch answer.Action {
		case "accept":
			if answer.Content["confirm"] == true {
				return "approve"
			}
			return "reject"
		case "decline", "cancel":
			return "reject"
		}
	}
	return ""
}
