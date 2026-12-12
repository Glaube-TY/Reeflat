package main

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"net/url"
	"slices"
	"sort"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/agent"
	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/internal/buildinfo"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/modelcontextprotocol/go-sdk/mcp"
)

type webAPI struct {
	handle func(context.Context, []byte) broker.Response
}

func (a webAPI) call(ctx context.Context, operation string, input any) broker.Response {
	id, err := contract.NewID()
	if err != nil {
		return broker.Response{Code: "capability_unavailable"}
	}
	body, err := contract.MarshalJSON(map[string]any{"format": 1, "id": id, "operationId": operation, "input": input})
	if err != nil {
		return broker.Response{Code: "invalid_argument"}
	}
	return a.handle(ctx, body)
}
func publicOperation(op broker.Descriptor, transport string) bool {
	return !strings.HasPrefix(op.OperationID, "platform.agent.") && !strings.HasPrefix(op.OperationID, "platform.local-api.") &&
		!strings.HasPrefix(op.OperationID, "platform.sync.relay.") && op.OperationID != "platform.storage.grant" &&
		op.OperationID != "platform.backup.snapshots" && op.OperationID != "platform.backup.recover" &&
		(op.Provider == "" || op.APIContractKey != "" && slices.Contains(op.Transports, transport))
}
func (a webAPI) operations(ctx context.Context, transport string) ([]broker.Descriptor, error) {
	reply := a.call(broker.WithTransport(ctx, transport), "platform.operations.discover", map[string]any{})
	if !reply.OK {
		return nil, errors.New(reply.Code)
	}
	source, err := contract.MarshalJSON(reply.Result)
	if err != nil {
		return nil, err
	}
	var ops []broker.Descriptor
	if json.Unmarshal(source, &ops) != nil {
		return nil, errors.New("invalid_response")
	}
	return slices.DeleteFunc(ops, func(op broker.Descriptor) bool { return !publicOperation(op, transport) }), nil
}
func (a webAPI) invoke(ctx context.Context, operation string, input any, transport, scope string) broker.Response {
	ctx = broker.WithTransport(ctx, transport)
	ops, err := a.operations(ctx, transport)
	if err != nil {
		return broker.Response{Code: "capability_unavailable"}
	}
	if operation == "platform.operations.discover" && scope == "" {
		return broker.Response{OK: true, Result: ops}
	}
	for _, op := range ops {
		if op.OperationID == operation && (scope == "" || op.Provider == scope) {
			return a.call(ctx, operation, input)
		}
	}
	return broker.Response{Code: "forbidden"}
}
func apiCategory(op broker.Descriptor) string {
	if op.Provider != "" {
		return "plugin/" + op.Provider
	}
	parts := strings.Split(op.OperationID, ".")
	if parts[0] == "platform" && len(parts) > 1 {
		return strings.Join(parts[:2], ".")
	}
	return parts[0]
}
func (a webAPI) catalog(ctx context.Context, transport, scope string) broker.Response {
	ops, err := a.operations(ctx, transport)
	if err != nil {
		return broker.Response{Code: "capability_unavailable"}
	}
	groups := map[string][]broker.Descriptor{}
	plugins := map[string][]broker.Descriptor{}
	for _, op := range ops {
		if op.Provider == "" {
			groups[apiCategory(op)] = append(groups[apiCategory(op)], op)
		} else {
			plugins[op.Provider] = append(plugins[op.Provider], op)
		}
	}
	keys := []string{}
	for key := range groups {
		keys = append(keys, key)
	}
	sort.Strings(keys)
	platformGroups := []any{}
	platformCount := 0
	for _, key := range keys {
		value := map[string]any{"key": key, "operationCount": len(groups[key])}
		platformCount += len(groups[key])
		if scope == "platform" {
			value["operations"] = groups[key]
		}
		platformGroups = append(platformGroups, value)
	}
	if scope == "platform" {
		return broker.Response{OK: true, Result: map[string]any{"key": "platform", "groups": platformGroups}}
	}
	rows := []map[string]any{}
	cursor := ""
	for page := 0; page < 8; page++ {
		input := map[string]any{"kind": "plugin", "limit": 16}
		if cursor != "" {
			input["cursor"] = cursor
		}
		reply := a.call(ctx, "platform.plugins.list", input)
		if !reply.OK {
			return reply
		}
		body, _ := contract.MarshalJSON(reply.Result)
		var result struct {
			Items []map[string]any `json:"items"`
			Next  string           `json:"nextCursor"`
		}
		if json.Unmarshal(body, &result) != nil {
			return broker.Response{Code: "invalid_response"}
		}
		rows = append(rows, result.Items...)
		cursor = result.Next
		if cursor == "" {
			break
		}
		if page == 7 {
			return broker.Response{Code: "body_too_large"}
		}
	}
	items := []any{}
	for _, row := range rows {
		key, _ := row["key"].(string)
		methods := plugins[key]
		if row["installed"] != true || row["enabled"] != true || row["registered"] != true || len(methods) == 0 {
			continue
		}
		apis := map[string][]broker.Descriptor{}
		for _, op := range methods {
			apis[op.APIContractKey] = append(apis[op.APIContractKey], op)
		}
		apiKeys := []string{}
		for key := range apis {
			apiKeys = append(apiKeys, key)
		}
		sort.Strings(apiKeys)
		apiRows := []any{}
		for _, key := range apiKeys {
			value := map[string]any{"apiContractKey": key, "operationCount": len(apis[key])}
			if scope != "" {
				value["operations"] = apis[key]
			}
			apiRows = append(apiRows, value)
		}
		value := map[string]any{"key": key, "name": row["name"], "version": row["version"], "trustedBuiltin": row["trustedBuiltin"], "apis": apiRows, "mcpPath": "/mcp/plugins/" + url.PathEscape(key)}
		if scope == key {
			return broker.Response{OK: true, Result: value}
		}
		items = append(items, value)
	}
	if scope != "" {
		return broker.Response{Code: "not_found"}
	}
	return broker.Response{OK: true, Result: map[string]any{"platform": map[string]any{"operationCount": platformCount, "groups": platformGroups}, "plugins": items}}
}
func openAPI(ops []broker.Descriptor, origin string) any {
	paths := map[string]any{}
	tags := map[string]bool{}
	for _, op := range ops {
		input := any(json.RawMessage(`{}`))
		if len(op.InputSchema) > 0 {
			input = op.InputSchema
		}
		description := op.Description
		if len(op.InputSchema) == 0 {
			description += " 当前处理器尚未声明参数 Schema；空结构不表示无需参数。"
		}
		paths["/api/operations/"+url.PathEscape(op.OperationID)] = map[string]any{"post": map[string]any{"operationId": op.OperationID, "summary": op.OperationID, "description": description, "tags": []string{apiCategory(op)}, "x-reeflat-effect": op.DomainOperationKey, "x-reeflat-watchable": op.Watchable, "requestBody": map[string]any{"required": true, "content": map[string]any{"application/json": map[string]any{"schema": input}}}, "responses": map[string]any{"200": map[string]any{"description": "操作回执。必须检查 ok/code；Unknown 核对原请求，不自动重发。"}}}}
		tags[apiCategory(op)] = true
	}
	keys := []string{}
	for key := range tags {
		keys = append(keys, key)
	}
	sort.Strings(keys)
	tagRows := []any{}
	for _, key := range keys {
		tagRows = append(tagRows, map[string]any{"name": key})
	}
	return map[string]any{"openapi": "3.1.1", "info": map[string]any{"title": "Reeflat API", "version": "1.0.0"}, "servers": []any{map[string]any{"url": origin}}, "paths": paths, "tags": tagRows, "security": []any{map[string]any{"bearerAuth": []any{}}}, "components": map[string]any{"securitySchemes": map[string]any{"bearerAuth": map[string]any{"type": "http", "scheme": "bearer"}}}}
}
func mcpResult(reply broker.Response) (*mcp.CallToolResult, error) {
	body, err := contract.MarshalJSON(reply)
	if err != nil {
		return nil, err
	}
	return &mcp.CallToolResult{Content: []mcp.Content{&mcp.TextContent{Text: string(body)}}, StructuredContent: reply, IsError: !reply.OK}, nil
}
func (a webAPI) mcpServer(ctx context.Context, scope string) *mcp.Server {
	server := mcp.NewServer(&mcp.Implementation{Name: "Reeflat", Version: buildinfo.Version}, &mcp.ServerOptions{Instructions: "先用 reeflat_catalog 查看平台或指定插件的实时目录，再调用公开方法。写入使用原请求、UUIDv7、CAS 与回执。Unknown 必须核对，禁止自动重发；没有界面的系统能力明确拒绝。"})
	if scope != "" {
		ops, err := a.operations(ctx, "mcp")
		if err != nil {
			return nil
		}
		count := 0
		for _, op := range ops {
			if op.Provider != scope {
				continue
			}
			count++
			var schema map[string]any
			_ = json.Unmarshal(op.InputSchema, &schema)
			direct := schema["type"] == "object"
			input := any(op.InputSchema)
			if !direct {
				if len(op.InputSchema) == 0 {
					input = json.RawMessage(`{}`)
				}
				schema = map[string]any{"type": "object", "properties": map[string]any{"input": input}, "required": []string{"input"}, "additionalProperties": false}
			}
			description := op.Description
			if op.Watchable {
				description += " Subscribe via platform.events.subscribe/next through the root reeflat_call tool."
			}
			server.AddTool(&mcp.Tool{Name: op.OperationKey, Description: description, InputSchema: schema}, func(ctx context.Context, request *mcp.CallToolRequest) (*mcp.CallToolResult, error) {
				var input any
				if contract.Decode(request.Params.Arguments, &input) != nil {
					return mcpResult(broker.Response{Code: "invalid_argument"})
				}
				if !direct {
					fields, ok := input.(map[string]any)
					if !ok || len(fields) != 1 || fields["input"] == nil {
						return mcpResult(broker.Response{Code: "invalid_argument"})
					}
					input = fields["input"]
				}
				return mcpResult(a.invoke(ctx, op.OperationID, input, "mcp", scope))
			})
		}
		if count == 0 {
			return nil
		}
		return server
	}
	mcp.AddTool(server, &mcp.Tool{Name: "reeflat_catalog", Description: "发现平台类别和插件；pluginKey=platform 或插件 key 查看实际方法和 Schema。"}, func(ctx context.Context, _ *mcp.CallToolRequest, args struct {
		PluginKey string `json:"pluginKey,omitempty"`
	}) (*mcp.CallToolResult, any, error) {
		result, err := mcpResult(a.catalog(ctx, "mcp", args.PluginKey))
		return result, nil, err
	})
	mcp.AddTool(server, &mcp.Tool{Name: "reeflat_call", Description: "调用已发现的方法；复用相同处理器、权限和原请求回执，不自动重试。watchable=true 的读方法可通过 platform.events.subscribe/next 等待变化，结束时 close；重连读取新快照。"}, func(ctx context.Context, _ *mcp.CallToolRequest, args struct {
		OperationID string `json:"operationId"`
		Input       any    `json:"input"`
	}) (*mcp.CallToolResult, any, error) {
		result, err := mcpResult(a.invoke(ctx, args.OperationID, args.Input, "mcp", ""))
		return result, nil, err
	})
	return server
}

func registerWebAPI(mux *http.ServeMux, opts httpServerOptions, authorize func(http.Handler) http.Handler, agents http.Handler) {
	a := webAPI{opts.Handle}
	mux.Handle("POST /api/agent/events", authorize(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ctx := broker.WithTransport(platform.WithFrontend(r.Context(), "browser-desktop"), "http")
		broker.ServeAgentStream(w, r.WithContext(ctx), a.call)
	})))
	mux.Handle("POST /api/events", authorize(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		frontend := "service"
		if r.Header.Get("X-Reeflat-View") == "workbench" {
			frontend = browserFrontend(r)
		}
		ctx := broker.WithTransport(platform.WithFrontend(r.Context(), frontend), "http")
		broker.ServeEventStream(w, r.WithContext(ctx), a.call)
	})))
	send := func(w http.ResponseWriter, value any) {
		w.Header().Set("Content-Type", "application/json")
		w.Header().Set("Cache-Control", "no-store")
		_ = json.NewEncoder(w).Encode(value)
	}
	mux.Handle("GET /api/catalog", authorize(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		transport := r.URL.Query().Get("transport")
		if transport == "" {
			transport = "http"
		}
		if transport != "http" && transport != "mcp" {
			http.Error(w, "invalid_argument", 400)
			return
		}
		send(w, a.catalog(platform.WithFrontend(r.Context(), "service"), transport, r.URL.Query().Get("plugin")))
	})))
	mux.Handle("GET /api/openapi.json", authorize(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ops, err := a.operations(platform.WithFrontend(r.Context(), "service"), "http")
		if err != nil {
			http.Error(w, "unavailable", 503)
			return
		}
		scheme := "http"
		if r.TLS != nil {
			scheme = "https"
		}
		send(w, openAPI(ops, scheme+"://"+r.Host))
	})))
	mux.Handle("POST /api/operations/", authorize(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, err := io.ReadAll(http.MaxBytesReader(w, r.Body, 6*1024*1024))
		var input any
		if err != nil || contract.DecodePackageControl(body, &input) != nil {
			http.Error(w, "invalid_argument", 400)
			return
		}
		send(w, a.invoke(platform.WithFrontend(r.Context(), "service"), strings.TrimPrefix(r.URL.Path, "/api/operations/"), input, "http", ""))
	})))
	serverForRequest := func(r *http.Request) *mcp.Server {
		scope := strings.TrimPrefix(r.URL.Path, "/mcp/plugins/")
		if r.URL.Path == "/mcp" {
			scope = ""
		}
		if scope != "" && !contract.PluginKey(scope) {
			return nil
		}
		return a.mcpServer(platform.WithFrontend(r.Context(), "service"), scope)
	}
	mcpHandler := mcp.NewStreamableHTTPHandler(serverForRequest, &mcp.StreamableHTTPOptions{Stateless: true, JSONResponse: true})
	var handler http.Handler = mcpHandler
	if opts.Desktop {
		interactive := mcp.NewStreamableHTTPHandler(serverForRequest, &mcp.StreamableHTTPOptions{SessionTimeout: 5 * time.Minute})
		handler = http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			needsSession, valid := legacyMCPSession(w, r)
			if !valid {
				return
			}
			if needsSession {
				interactive.ServeHTTP(w, r)
				return
			}
			mcpHandler.ServeHTTP(w, r)
		})
	}
	ownerMCP := authorize(handler)
	mux.HandleFunc("/mcp", func(w http.ResponseWriter, r *http.Request) {
		if strings.HasPrefix(r.Header.Get("Authorization"), "Bearer "+agent.ExternalTokenPrefix) {
			agents.ServeHTTP(w, r)
			return
		}
		ownerMCP.ServeHTTP(w, r)
	})
	mux.Handle("/mcp/plugins/", ownerMCP)
}
