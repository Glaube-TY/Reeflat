package catalog

import (
	"context"
	"encoding/json"
	"slices"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/agent"
	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type agentDomain struct{ host *Host }

func (domain agentDomain) publicOperations(ctx context.Context, key string) []broker.Descriptor {
	operations := domain.host.directory.Bind(nil, func(descriptor broker.Descriptor) bool {
		return descriptor.Provider != "" && descriptor.APIContractKey != "" && (key == "" || descriptor.Provider == key)
	}).Discover(broker.WithTransport(ctx, agent.ExternalTransport(ctx)))
	for index, descriptor := range operations {
		if descriptor.Agent == nil {
			continue
		}
		source := domain.binding(descriptor.Provider, "")
		if source == nil || source.record.Source() != storage.PluginBundled {
			policy := *descriptor.Agent
			policy.Safety = contract.AgentHighImpact
			if policy.UseResult {
				operations[index].Agent = nil
				continue
			}
			operations[index].Agent = &policy
		}
	}
	return operations
}

func (domain agentDomain) binding(key, installation string) *binding {
	domain.host.mu.Lock()
	defer domain.host.mu.Unlock()
	current := domain.host.bindings[key]
	if current == nil || installation != "" && current.record.ID() != installation {
		return nil
	}
	return current
}

func (domain agentDomain) AllowsPluginAPI(installationID, operation string) bool {
	return domain.host.pluginAPIAllowed(installationID, operation)
}

func (domain agentDomain) Operations(ctx context.Context, key, installation string) []broker.Descriptor {
	if key == agent.PlatformKey && installation == "" {
		return domain.host.authorizedAgentPlatformOperations(ctx)
	}
	current := domain.binding(key, installation)
	if current == nil || current.current(ctx) != nil || !domain.AllowsPluginAPI(installation, "") {
		return nil
	}
	operations := slices.DeleteFunc(domain.publicOperations(ctx, key), func(descriptor broker.Descriptor) bool {
		return !domain.AllowsPluginAPI(installation, descriptor.OperationKey)
	})
	if current.current(ctx) != nil {
		return nil
	}
	return operations
}

func (domain agentDomain) Plugins(ctx context.Context) []agent.Plugin {
	providers := map[string][]broker.Descriptor{}
	for _, descriptor := range domain.publicOperations(ctx, "") {
		providers[descriptor.Provider] = append(providers[descriptor.Provider], descriptor)
	}
	plugins := []agent.Plugin{}
	for key, descriptors := range providers {
		current := domain.binding(key, "")
		if current == nil || current.current(ctx) != nil {
			continue
		}
		allowed := domain.AllowsPluginAPI(current.record.ID(), "")
		if allowed {
			descriptors = slices.DeleteFunc(descriptors, func(descriptor broker.Descriptor) bool {
				return !domain.AllowsPluginAPI(current.record.ID(), descriptor.OperationKey)
			})
		}
		operations := agent.CatalogOperations(descriptors)
		if len(operations) == 0 {
			continue
		}
		canWrite := slices.ContainsFunc(operations, func(operation agent.CatalogOperation) bool { return operation.Effect == "write" })
		grant := agent.NoGrant
		if allowed {
			grant = agent.ReadGrant
			if canWrite {
				grant = agent.WriteGrant
			}
		}
		plugins = append(plugins, agent.Plugin{Key: key, InstallationID: current.record.ID(), CanWrite: canWrite, Grant: grant, Name: current.declaration.Name, Description: current.declaration.Description, PackageDigest: current.record.Digest()})
	}
	platform := agent.CatalogOperations(domain.host.authorizedAgentPlatformOperations(ctx))
	if len(platform) != 0 {
		canWrite := slices.ContainsFunc(platform, func(operation agent.CatalogOperation) bool { return operation.Effect == "write" })
		grant := agent.ReadGrant
		if canWrite {
			grant = agent.WriteGrant
		}
		plugins = append(plugins, agent.Plugin{Key: agent.PlatformKey, CanWrite: canWrite, Grant: grant,
			Name:        map[string]string{"zh": "工作台", "en": "Workbench"},
			Description: map[string]string{"zh": "已授权的软件操作", "en": "Authorized workbench operations"},
		})
	}
	slices.SortFunc(plugins, func(left, right agent.Plugin) int { return strings.Compare(left.Key, right.Key) })
	return plugins
}

func (domain agentDomain) Invoke(ctx context.Context, key, installation, operation string, input any) (any, error) {
	if key == agent.PlatformKey && installation == "" {
		return domain.host.invokeAgentPlatform(ctx, operation, input)
	}
	current := domain.binding(key, installation)
	if current == nil || current.current(ctx) != nil || !domain.AllowsPluginAPI(installation, operation) {
		return nil, storage.ErrForbidden
	}
	if expected := agent.ExpectedPackageDigest(ctx); expected != "" && expected != current.record.Digest() {
		return nil, storage.ErrConflict
	}
	definition, ok := current.declaration.Operation(operation)
	if !ok || !domain.host.supports(ctx, current.declaration.Environments, definition.Environments) {
		return nil, storage.ErrForbidden
	}
	target := key + "/" + operation
	ctx = broker.WithCurrent(ctx, func(now context.Context) error {
		if !domain.AllowsPluginAPI(installation, operation) {
			return storage.ErrForbidden
		}
		return current.current(now)
	})
	authorized := domain.host.directory.Bind(nil, func(descriptor broker.Descriptor) bool {
		return descriptor.OperationID == target && descriptor.Provider == key && descriptor.APIContractKey != "" && current.current(ctx) == nil && domain.AllowsPluginAPI(installation, operation)
	})
	raw, err := json.Marshal(input)
	if err != nil {
		return nil, err
	}
	result, err := authorized.Invoke(broker.WithTransport(ctx, agent.ExternalTransport(ctx)), target, raw)
	if err == nil && (current.current(ctx) != nil || !domain.AllowsPluginAPI(installation, operation)) {
		if definition.DomainOperationKey == "write" {
			return nil, storage.ErrUnknown
		}
		return nil, storage.ErrForbidden
	}
	return result, err
}

func agentOperation[Input any, Result any](name, effect, schema string, call func(context.Context, Input) (Result, error)) broker.Definition {
	return broker.Definition{
		Descriptor: broker.Descriptor{OperationID: "platform.agent." + name, DomainOperationKey: effect, InputSchema: json.RawMessage(schema), OutputSchema: json.RawMessage("{}")},
		Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request Input
			if len(input) > 24000 || contract.Decode(input, &request) != nil {
				return nil, invalidAgentInput()
			}
			return call(ctx, request)
		},
	}
}

func invalidAgentInput() error { return agentInputError("invalid_argument") }

type agentInputError string

func (value agentInputError) Error() string { return string(value) }

func agentRead[Result any](name string, call func(context.Context) (Result, error)) broker.Definition {
	return agentOperation(name, "read", agentEmpty, func(ctx context.Context, _ struct{}) (Result, error) { return call(ctx) })
}

const (
	agentEmpty                  = `{"type":"object","additionalProperties":false}`
	agentIDSchema               = `{"type":"object","properties":{"id":{"type":"string"}},"required":["id"],"additionalProperties":false}`
	agentRevisionSchema         = `{"type":"object","properties":{"id":{"type":"string"},"revision":{"type":"integer"}},"required":["id","revision"],"additionalProperties":false}`
	agentSelectionSchema        = `{"type":"object","properties":{"providerId":{"type":"string"},"modelId":{"type":"string"},"reasoningEffort":{"type":"string"}},"required":["providerId","modelId"],"additionalProperties":false}`
	agentModelTestSchema        = `{"type":"object","properties":{"id":{"type":"string"},"modelId":{"type":"string"},"reasoningEffort":{"type":"string"}},"required":["id"],"additionalProperties":false}`
	agentSettingsSchema         = `{"type":"object","properties":{"context":{"type":"string"},"state":{"type":"integer"},"enabled":{"type":"boolean"},"modelId":{"type":"string"},"selection":` + agentSelectionSchema + `},"required":["context","state"],"additionalProperties":false}`
	agentModelSchema            = `{"type":"object","properties":{"id":{"type":"string"},"revision":{"type":"integer"},"name":{"type":"string"},"baseUrl":{"type":"string"},"proxyUrl":{"type":"string"},"proxyMode":{"type":"string","enum":["inherit","auto","direct","manual"]},"modelId":{"type":"string"},"timeoutSeconds":{"type":"integer"},"temperature":{"type":"number"},"apiKey":{"type":"string"},"choice":{"type":"object","properties":{"id":{"type":"string"},"name":{"type":"string"},"efforts":{"type":["array","null"],"items":{"type":"string"}},"effortsConfigured":{"type":"boolean"},"contextWindowOverride":{"type":"integer","minimum":0,"maximum":16777216},"selected":{"type":"boolean"}},"required":["id","selected"],"additionalProperties":false}},"required":["name","baseUrl"],"additionalProperties":false}`
	agentMemorySchema           = `{"type":"object","properties":{"id":{"type":"string"},"revision":{"type":"integer"},"text":{"type":"string"},"enabled":{"type":"boolean"},"shared":{"type":"boolean"},"sharedState":{"type":"string"}},"required":["text","enabled"],"additionalProperties":false}`
	agentMemoryRevisionSchema   = `{"type":"object","properties":{"id":{"type":"string"},"revision":{"type":"integer"},"sharedState":{"type":"string"}},"required":["id","revision"],"additionalProperties":false}`
	agentApprovalSchema         = `{"type":"object","properties":{"sessionId":{"type":"string"},"expected":{"enum":["request","assisted","full-access"]},"mode":{"enum":["request","assisted","full-access"]}},"required":["sessionId","expected","mode"],"additionalProperties":false}`
	agentAttachmentSchema       = `{"type":"object","properties":{"id":{"type":"string"},"name":{"type":"string","maxLength":120},"mime":{"enum":["text/plain","text/markdown","image/png","image/jpeg","image/gif"]},"size":{"type":"integer","minimum":1,"maximum":131072}},"required":["id","name","mime","size"],"additionalProperties":false}`
	agentAttachmentsSchema      = `{"type":"array","maxItems":3,"items":` + agentAttachmentSchema + `}`
	agentReferencesSchema       = `{"type":"array","items":{"type":"object","properties":{"pluginKey":{"type":"string"},"entityId":{"type":"string"},"title":{"type":"string"}},"required":["pluginKey","entityId","title"],"additionalProperties":false}}`
	agentContextReadSchema      = `{"type":"object","properties":{"id":{"type":"string"},"selection":` + agentSelectionSchema + `,"text":{"type":"string","maxLength":10000},"references":` + agentReferencesSchema + `,"attachments":` + agentAttachmentsSchema + `},"required":["selection"],"additionalProperties":false}`
	agentContextCompactSchema   = `{"type":"object","properties":{"id":{"type":"string"},"selection":` + agentSelectionSchema + `,"requestId":{"type":"string"},"expectedRevision":{"type":"integer","minimum":0}},"required":["id","selection","requestId","expectedRevision"],"additionalProperties":false}`
	agentAttachmentChunkSchema  = `{"type":"object","properties":{"sessionId":{"type":"string"},"revision":{"type":"integer","minimum":0},"attachment":` + agentAttachmentSchema + `,"offset":{"type":"integer","minimum":0},"contentBase64":{"type":"string","minLength":4,"maxLength":10924,"writeOnly":true}},"required":["sessionId","revision","attachment","offset","contentBase64"],"additionalProperties":false}`
	agentRunSchema              = `{"type":"object","properties":{"sessionId":{"type":"string"},"input":{"type":"string"},"regenerate":{"type":"object","properties":{"messageId":{"type":"string"},"position":{"type":"integer","minimum":0,"description":"Zero-based message position in the conversation."}},"required":["messageId","position"],"additionalProperties":false},"resumeRunId":{"type":"string","format":"uuid"},"modelId":{"type":"string"},"selection":` + agentSelectionSchema + `,"profile":{"enum":["assistant","light"]},"expectedApproval":{"enum":["request","assisted","full-access"]},"offsetMinutes":{"type":"integer"},"requestId":{"type":"string"},"draftSessionId":{"type":"string"},"draftRevision":{"type":"integer"},"attachments":` + agentAttachmentsSchema + `,"context":` + agentReferencesSchema + `},"required":["sessionId"],"oneOf":[{"required":["input"]},{"required":["regenerate"]},{"required":["resumeRunId"]}],"additionalProperties":false}`
	agentEventSchema            = `{"type":"object","properties":{"runId":{"type":"string"},"afterSeq":{"type":"integer"}},"required":["runId","afterSeq"],"additionalProperties":false}`
	agentCancelSchema           = `{"type":"object","properties":{"runId":{"type":"string"}},"required":["runId"],"additionalProperties":false}`
	agentConfirmationSchema     = `{"type":"object","properties":{"confirmationId":{"type":"string"}},"required":["confirmationId"],"additionalProperties":false}`
	agentConfirmationListSchema = `{"type":"object","properties":{"sessionId":{"type":"string"}},"additionalProperties":false}`
	agentDecisionSchema         = `{"type":"object","properties":{"confirmationId":{"type":"string"},"decision":{"enum":["approve","reject"]},"selectedActionIds":{"type":"array","items":{"type":"string"}}},"required":["confirmationId","decision"],"additionalProperties":false}`
)

type agentID struct {
	ID string `json:"id"`
}
type agentRunID struct {
	RunID string `json:"runId"`
}
type agentEventRequest struct {
	RunID    string `json:"runId"`
	AfterSeq int64  `json:"afterSeq"`
}
type agentConfirmationID struct {
	ConfirmationID string `json:"confirmationId"`
}
type agentSessionID struct {
	SessionID string `json:"sessionId"`
}

func (h *Host) agentDefinitions() []broker.Definition {
	service := h.agent
	return []broker.Definition{
		agentRead("settings.read", service.ReadSettings),
		agentOperation("settings.write", "write", agentSettingsSchema, service.WriteSettings),
		agentRead("models.list", service.Models),
		agentOperation("models.save", "write", agentModelSchema, service.SaveModel),
		agentOperation("models.delete", "write", agentRevisionSchema, service.DeleteModel),
		agentOperation("models.refresh", "read", agentRevisionSchema, service.RefreshModels),
		agentOperation("models.test", "write", agentModelTestSchema, service.TestModel),
		agentRead("memory.list", service.Memories),
		agentOperation("memory.save", "write", agentMemorySchema, service.SaveMemory),
		agentOperation("memory.delete", "write", agentMemoryRevisionSchema, service.DeleteMemory),
		agentRead("sessions.list", service.Sessions),
		agentOperation("sessions.create", "write", agentEmpty, func(ctx context.Context, _ struct{}) (agent.Session, error) { return service.NewSession(ctx) }),
		agentOperation("sessions.read", "read", `{"type":"object","properties":{"id":{"type":"string"},"before":{"type":"integer","minimum":0}},"required":["id"],"additionalProperties":false}`, service.Conversation),
		agentOperation("sessions.reply-version", "read", `{"type":"object","properties":{"sessionId":{"type":"string"},"messageId":{"type":"string"},"version":{"type":"integer","minimum":1}},"required":["sessionId","messageId","version"],"additionalProperties":false}`, service.ReplyVersion),
		agentOperation("sessions.search", "read", `{"type":"object","properties":{"query":{"type":"string"}},"required":["query"],"additionalProperties":false}`, service.SearchConversations),
		agentOperation("references.search", "read", `{"type":"object","properties":{"pluginKey":{"enum":["notes","tasks","journal","capsules"]},"query":{"type":"string","maxLength":160},"cursor":{"type":"string","maxLength":4096},"indexCursor":{"type":"string","maxLength":4096}},"required":["pluginKey","query"],"additionalProperties":false}`, service.SearchReferences),
		agentOperation("sessions.change", "write", `{"type":"object","properties":{"id":{"type":"string"},"revision":{"type":"integer","minimum":0},"title":{"type":"string"},"pinned":{"type":"boolean"},"archived":{"type":"boolean"},"groupId":{"type":"string","description":"Conversation group UUID, or an empty string to remove the group."}},"required":["id","revision"],"additionalProperties":false}`, service.ChangeConversation),
		agentRead("groups.list", service.Groups),
		agentOperation("groups.create", "write", `{"type":"object","properties":{"id":{"type":"string","format":"uuid","description":"Keep this UUIDv7 for safe retries."},"name":{"type":"string","minLength":1,"maxLength":60},"session":`+agentRevisionSchema+`},"required":["name"],"additionalProperties":false}`, service.CreateGroup),
		agentOperation("groups.update", "write", `{"type":"object","properties":{"id":{"type":"string","format":"uuid"},"revision":{"type":"integer","minimum":0},"name":{"type":"string","minLength":1,"maxLength":60}},"required":["id","revision","name"],"additionalProperties":false}`, service.UpdateGroup),
		agentOperation("groups.delete", "write", agentRevisionSchema, service.DeleteGroup),
		agentOperation("sessions.fork", "write", `{"type":"object","properties":{"id":{"type":"string"},"messageId":{"type":"string"},"branchId":{"type":"string"}},"required":["id","messageId","branchId"],"additionalProperties":false}`, service.ForkConversation),
		agentOperation("draft.read", "read", agentIDSchema, func(ctx context.Context, request agentID) (agent.ConversationDraft, error) {
			return service.ReadDraft(ctx, request.ID)
		}),
		agentOperation("draft.save", "write", `{"type":"object","properties":{"sessionId":{"type":"string"},"revision":{"type":"integer"},"text":{"type":"string"},"selection":`+agentSelectionSchema+`,"attachments":`+agentAttachmentsSchema+`,"references":{"type":"array","items":{"type":"object","properties":{"pluginKey":{"type":"string"},"entityId":{"type":"string"},"title":{"type":"string"}},"required":["pluginKey","entityId","title"],"additionalProperties":false}}},"required":["sessionId","revision","text","references"],"additionalProperties":false}`, service.SaveDraft),
		agentOperation("draft.attach", "write", agentAttachmentChunkSchema, service.AttachDraft),
		agentOperation("sessions.approval", "write", agentApprovalSchema, service.ChangeApproval),
		agentOperation("sessions.delete", "write", agentIDSchema, func(ctx context.Context, id agentID) (bool, error) { return service.DeleteSession(ctx, id.ID) }),
		agentOperation("external.issue", "write", `{"type":"object","properties":{"title":{"type":"string"},"mode":{"enum":["request","assisted","full-access"]}},"required":["title","mode"],"additionalProperties":false}`, service.IssueExternal),
		agentOperation("external.revoke", "write", agentIDSchema, func(ctx context.Context, request agentID) (bool, error) {
			return service.RevokeExternal(ctx, request.ID)
		}),
		{Descriptor: broker.Descriptor{OperationID: "platform.agent.external.call", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				Token    string                     `json:"token"`
				Call     agent.ExternalRequest      `json:"call"`
				Approval *agent.ClientApprovalInput `json:"approval,omitempty"`
			}
			if len(input) > 65536 || contract.Decode(input, &request) != nil {
				return nil, invalidAgentInput()
			}
			return service.External(ctx, request.Token, broker.Transport(ctx), request.Call, request.Approval)
		}},
		agentOperation("run.start", "write", agentRunSchema, service.Start),
		agentOperation("run.events", "read", agentEventSchema, func(ctx context.Context, request agentEventRequest) (agent.RunEvents, error) {
			return service.Events(ctx, request.RunID, request.AfterSeq)
		}),
		agentOperation("run.cancel", "write", agentCancelSchema, func(_ context.Context, id agentRunID) (bool, error) { return service.Cancel(id.RunID) }),
		agentOperation("context.read", "read", agentContextReadSchema, service.ReadContext),
		agentOperation("context.compact", "write", agentContextCompactSchema, service.CompactContext),
		agentOperation("confirmations.list", "read", agentConfirmationListSchema, func(ctx context.Context, id agentSessionID) ([]agent.Confirmation, error) {
			plans, err := service.Confirmations(ctx, id.SessionID)
			for index := range plans {
				plans[index] = plans[index].Public()
			}
			return plans, err
		}),
		agentOperation("confirmations.decide", "write", agentDecisionSchema, func(ctx context.Context, input agent.ConfirmationDecision) (agent.Confirmation, error) {
			plan, err := service.Decide(ctx, input)
			return plan.Public(), err
		}),
		agentOperation("confirmations.check", "write", agentConfirmationSchema, func(ctx context.Context, id agentConfirmationID) (agent.Confirmation, error) {
			plan, err := service.Check(ctx, id.ConfirmationID)
			return plan.Public(), err
		}),
	}
}

func agentOperationID(operation string) bool { return strings.HasPrefix(operation, "platform.agent.") }
