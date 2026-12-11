package agent

import (
	"context"
	"encoding/json"
	"errors"
	"slices"
	"strings"

	"github.com/cloudwego/eino/components/tool"
	toolutils "github.com/cloudwego/eino/components/tool/utils"
	"github.com/google/jsonschema-go/jsonschema"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type CatalogOperation struct {
	Key               string          `json:"operation"`
	Effect            string          `json:"effect"`
	Description       string          `json:"description,omitempty"`
	InputSchema       json.RawMessage `json:"inputSchema,omitempty"`
	Safety            string          `json:"safety"`
	Outcome           string          `json:"-"`
	Allocate          []string        `json:"allocate,omitempty"`
	Staging           bool            `json:"staging,omitempty"`
	PreserveRequestID bool            `json:"-"`
	receipt           broker.Descriptor
}

func operationObject(source json.RawMessage) map[string]any {
	var result map[string]any
	if contract.Decode(source, &result) != nil {
		return nil
	}
	return result
}

func operationProperty(schema map[string]any, key string) string {
	fields, _ := schema["properties"].(map[string]any)
	field, _ := fields[key].(map[string]any)
	value, _ := field["type"].(string)
	return value
}

func (operation CatalogOperation) accepts(value map[string]any) bool {
	if validator, err := contract.DecodeOperationSchema(operationObject(operation.InputSchema)); err == nil {
		return validator.Accepts(value)
	}
	var schema jsonschema.Schema
	if json.Unmarshal(operation.InputSchema, &schema) != nil {
		return false
	}
	source, err := json.Marshal(value)
	var instance any
	if err != nil || json.Unmarshal(source, &instance) != nil {
		return false
	}
	resolved, err := schema.Resolve(nil)
	return err == nil && resolved.Validate(instance) == nil
}

func (operation CatalogOperation) inputFailure(stage string, parameters map[string]any) (string, error) {
	result := map[string]any{"error": "invalid_argument", "operation": operation.Key, "stage": stage}
	if parameters != nil && stage == "input" {
		schema := operationObject(operation.InputSchema)
		required, _ := schema["required"].([]any)
		properties, _ := schema["properties"].(map[string]any)
		fields := make([]string, 0)
		for _, field := range required {
			name, _ := field.(string)
			if _, present := parameters[name]; name != "" && !present {
				fields = append(fields, name)
			}
		}
		for name, value := range parameters {
			property, exists := properties[name]
			if !exists && properties != nil {
				result["unexpectedFields"] = true
			} else if schema, err := contract.DecodeOperationSchema(property); err == nil && !schema.Accepts(value) {
				fields = append(fields, name)
			}
		}
		if validator, err := contract.DecodeOperationSchema(schema); err == nil {
			field, constraint := validator.InputViolation(parameters)
			if constraint != "" {
				result["constraint"] = constraint
				if field != "" && !slices.Contains(fields, field) {
					fields = append(fields, field)
				}
			}
		}
		if len(fields) != 0 {
			slices.Sort(fields)
			result["fields"] = fields
		}
	}
	return marshalTool(result)
}

const PlatformKey = "reeflat/platform"

func hiddenOperation(name string) bool {
	if strings.HasSuffix(name, ".outcome") {
		return true
	}
	if strings.HasPrefix(name, "allocate-") || strings.HasPrefix(name, "draft-") || strings.Contains(name, "-draft") {
		return true
	}
	switch name {
	case "allocate", "begin", "append", "commit", "state", "part", "input-frame", "forget-write", "draft", "index", "rebuild", "outcome", "pending-writes":
		return true
	}
	for _, suffix := range []string{"-allocate", "-begin", "-append", "-commit", "-state", "-part", "-input-frame", "-forget-write", "-outcome", "-reconcile"} {
		if strings.HasSuffix(name, suffix) {
			return true
		}
	}
	return false
}

func CatalogOperations(descriptors []broker.Descriptor) []CatalogOperation {
	result := []CatalogOperation{}
	byKey := make(map[string]broker.Descriptor, len(descriptors))
	for _, descriptor := range descriptors {
		byKey[descriptor.OperationKey] = descriptor
	}
	for _, descriptor := range descriptors {
		key := descriptor.OperationKey
		schema := operationObject(descriptor.InputSchema)
		useResult := descriptor.Agent != nil && descriptor.Agent.UseResult
		if schema == nil || schema["type"] != "object" && schema["oneOf"] == nil || hiddenOperation(key) && descriptor.Agent == nil || descriptor.DomainOperationKey != "read" && descriptor.DomainOperationKey != "write" {
			continue
		}
		entry := CatalogOperation{Key: key, Effect: descriptor.DomainOperationKey, Safety: "read", Description: clip(descriptor.Description, 420), InputSchema: descriptor.InputSchema}
		if useResult {
			entry.Safety = descriptor.Agent.Safety
			entry.Staging = descriptor.Agent.Staging
			result = append(result, entry)
			continue
		}
		if entry.Effect == "write" {
			if operationProperty(schema, "requestId") != "string" {
				continue
			}
			receiptNames := []string{key + "-outcome", "outcome"}
			entry.Safety = contract.AgentHighImpact
			if descriptor.Agent != nil {
				receiptNames = []string{descriptor.Agent.Outcome}
				entry.Safety, entry.Allocate = descriptor.Agent.Safety, descriptor.Agent.Allocate
				entry.PreserveRequestID = descriptor.Agent.PreserveRequestID
			}
			for _, name := range receiptNames {
				receipt := byKey[name]
				if receipt.OperationKey != key && (receipt.DomainOperationKey == "read" || descriptor.Agent != nil && receipt.DomainOperationKey == "write") &&
					matchesReceipt(schema, operationObject(receipt.InputSchema), descriptor.Agent != nil) {
					entry.Outcome, entry.receipt = name, receipt
					break
				}
			}
			if entry.Outcome == "" {
				continue
			}
			fields, _ := schema["properties"].(map[string]any)
			if !entry.PreserveRequestID {
				delete(fields, "requestId")
			}
			if required, ok := schema["required"].([]any); ok {
				schema["required"] = slices.DeleteFunc(required, func(field any) bool {
					name, _ := field.(string)
					return name == "requestId" && !entry.PreserveRequestID || slices.Contains(entry.Allocate, name)
				})
			}
			entry.InputSchema, _ = json.Marshal(schema)
		}
		result = append(result, entry)
	}
	return result
}

func matchesReceipt(operation, receipt map[string]any, explicit bool) bool {
	if operationProperty(receipt, "requestId") != "string" {
		return false
	}
	required, _ := receipt["required"].([]any)
	operationRequired, _ := operation["required"].([]any)
	for _, field := range required {
		name, _ := field.(string)
		if name == "requestId" {
			continue
		}
		kind := operationProperty(receipt, name)
		if !explicit || kind == "" || kind != operationProperty(operation, name) || !slices.Contains(operationRequired, field) {
			return false
		}
	}
	_, err := contract.DecodeOperationSchema(receipt)
	return err == nil
}

func (operation CatalogOperation) receiptInput(input map[string]any) (map[string]any, error) {
	schema := operationObject(operation.receipt.InputSchema)
	properties, _ := schema["properties"].(map[string]any)
	arguments := map[string]any{"requestId": input["requestId"]}
	for name := range properties {
		if value, exists := input[name]; exists {
			arguments[name] = value
		}
	}
	validator, err := contract.DecodeOperationSchema(schema)
	if err != nil || !validator.Accepts(arguments) {
		return nil, invalid
	}
	return arguments, nil
}

type pluginCatalogPage struct {
	Offset int `json:"offset,omitempty"`
}
type pluginDescribeInput struct {
	PluginKey string `json:"pluginKey"`
	Operation string `json:"operation,omitempty"`
	pluginCatalogPage
}
type pluginInvokeInput struct {
	PluginKey string         `json:"pluginKey"`
	Operation string         `json:"operation"`
	Input     map[string]any `json:"input"`
}

func (s *Service) authorizedPlugin(ctx context.Context, key string) (Plugin, error) {
	if key != PlatformKey && !contract.PluginKey(key) {
		return Plugin{}, invalid
	}
	configuration, err := s.settings(ctx)
	if err != nil {
		return Plugin{}, err
	}
	if !configuration.Enabled {
		return Plugin{}, storage.ErrForbidden
	}
	for _, plugin := range s.snapshot(ctx, configuration).Plugins {
		if plugin.Key == key && plugin.Grant != NoGrant {
			return plugin, nil
		}
	}
	return Plugin{}, storage.ErrForbidden
}

func (s *Service) catalogTools(current *run, secret string, references []EntityReference) ([]tool.BaseTool, error) {
	list, err := toolutils.InferTool("plugin_catalog_list", "List authorized plugins and platform operations by provider key. Use the returned offset for more results.", func(ctx context.Context, input pluginCatalogPage) (string, error) {
		settings, err := s.ReadSettings(ctx)
		if err != nil {
			return "", err
		}
		if !settings.Enabled {
			return "", storage.ErrForbidden
		}
		visible := make([]map[string]any, 0, len(settings.Plugins))
		for _, plugin := range settings.Plugins {
			if plugin.Grant != NoGrant {
				visible = append(visible, map[string]any{"pluginKey": plugin.Key, "name": plugin.Name, "description": plugin.Description, "grant": plugin.Grant})
			}
		}
		return catalogPage(visible, input.Offset, 12)
	})
	if err != nil {
		return nil, err
	}
	describe, err := toolutils.InferTool("plugin_catalog_describe", "List authorized operation names, effects and safety for a provider. Use nextOffset for more names. Set operation to one exact name to read its parameters and description. Staging prepares or checks a transfer and requires write permission.", func(ctx context.Context, input pluginDescribeInput) (string, error) {
		plugin, err := s.authorizedPlugin(ctx, input.PluginKey)
		if err != nil {
			return "", err
		}
		operations := CatalogOperations(s.domain.Operations(ctx, plugin.Key, plugin.InstallationID))
		if plugin.Grant != WriteGrant {
			operations = slices.DeleteFunc(operations, func(operation CatalogOperation) bool { return operation.Effect == "write" })
		}
		if input.Operation != "" {
			if input.Offset != 0 {
				return "", invalid
			}
			for _, entry := range operations {
				if entry.Key == input.Operation {
					return catalogPage([]CatalogOperation{entry}, 0, 1)
				}
			}
			return readFailure(storage.ErrForbidden)
		}
		for index := range operations {
			entry := &operations[index]
			entry.Description, entry.InputSchema, entry.Allocate = "", nil, nil
		}
		return catalogPage(operations, input.Offset, 32)
	})
	if err != nil {
		return nil, err
	}
	invoke, err := toolutils.InferTool("plugin_catalog_invoke", "Call a described operation with its JSON input. When you need parameters, look up that operation with plugin_catalog_describe. Reeflat returns approval and execution receipts. File transfers require actual bytes and the original upload state. Use journal_attach to add a file from the current message to a journal entry. If a search reports indexing, repeat the same input to continue.", func(ctx context.Context, input pluginInvokeInput) (string, error) {
		plugin, err := s.authorizedPlugin(ctx, input.PluginKey)
		if err != nil {
			return "", err
		}
		operations := CatalogOperations(s.domain.Operations(ctx, plugin.Key, plugin.InstallationID))
		position := slices.IndexFunc(operations, func(operation CatalogOperation) bool { return operation.Key == input.Operation })
		if position < 0 {
			return "", storage.ErrForbidden
		}
		operation := operations[position]
		s.traceCatalogOperation(current, plugin.Key+"/"+operation.Key)
		encoded, err := json.Marshal(input.Input)
		var parameters map[string]any
		if err != nil || len(encoded) > 12000 || contract.Decode(encoded, &parameters) != nil || parameters == nil {
			return operation.inputFailure("input", nil)
		}
		if !operation.accepts(parameters) {
			return operation.inputFailure("input", parameters)
		}
		if plugin.Key == "notes" && operation.Effect == "write" {
			matches, err := s.noteMutationMatchesReferences(ctx, plugin, operation.Key, parameters, references)
			if err != nil {
				return readFailure(err)
			}
			if !matches {
				return marshalTool(map[string]string{"error": "agent_note_reference_target_mismatch", "detail": "Choose a note from the current explicit references before changing it."})
			}
		}
		if operation.Effect == "read" || operation.Staging {
			var result any
			if operation.Effect == "read" {
				var preparing bool
				result, preparing, err = s.readSearchOperation(ctx, plugin, operation.Key, parameters)
				if preparing {
					return marshalTool(map[string]string{"status": "indexing"})
				}
			} else {
				result, err = s.invoke(ctx, plugin.Key, plugin.InstallationID, operation.Key, parameters, true)
			}
			if err != nil {
				return readFailure(err)
			}
			if operation.Key == "input-frame" {
				var nextOffset int
				if !decodeResult(result, &nextOffset) || nextOffset < 1 {
					return "", modelUnavailable
				}
				result = map[string]any{"status": "staged", "nextOffset": nextOffset}
			}
			content, err := json.Marshal(result)
			if err != nil {
				return "", modelUnavailable
			}
			if count, counted := catalogItemCount(content); counted {
				s.toolFinished(ctx, current, "plugin_catalog_invoke", count, nil)
			}
			if len(content) > 10000 {
				return marshalTool(map[string]any{"excerpt": clip(string(content), 9500), "truncated": true})
			}
			return string(content), nil
		}
		if plugin.Grant != WriteGrant {
			return "", storage.ErrForbidden
		}
		action, err := catalogAction(plugin, operation, parameters, secret, 12000)
		if errors.Is(err, invalid) {
			return operation.inputFailure("prepare", nil)
		}
		if err != nil {
			return "", err
		}
		if plugin.Key == "notes" && operation.Key == "delete" {
			id, _ := parameters["fileId"].(string)
			page, readErr := s.readNoteBodyPage(ctx, plugin, noteReadInput{DocID: id})
			if readErr == nil && page.Title != "" && !contract.IsID(page.Title) {
				redactor := replyRedactor{secret: secret}
				action.Title = redactor.feed(page.Title, true)
			}
		}
		return s.submitActions(ctx, current, []Action{action}, "plugin_catalog_invoke")
	})
	if err != nil {
		return nil, err
	}
	return []tool.BaseTool{list, describe, invoke}, nil
}

func catalogItemCount(content json.RawMessage) (int, bool) {
	items := content
	if len(content) > 0 && content[0] == '{' {
		var page struct {
			Items json.RawMessage `json:"items"`
		}
		if json.Unmarshal(content, &page) != nil {
			return 0, false
		}
		items = page.Items
	}
	if len(items) == 0 || items[0] != '[' {
		return 0, false
	}
	var entries []json.RawMessage
	if json.Unmarshal(items, &entries) != nil {
		return 0, false
	}
	return len(entries), true
}

func catalogAction(plugin Plugin, operation CatalogOperation, parameters map[string]any, secret string, limit int) (Action, error) {
	if plugin.Grant != WriteGrant {
		return Action{}, storage.ErrForbidden
	}
	if plugin.Key == PlatformKey && operation.Key == "platform.workspaces.change" {
		if err := prepareWorkspaceChange(parameters, &operation); err != nil {
			return Action{}, err
		}
	}
	if operation.Outcome != "" {
		if requestID, present := parameters["requestId"]; present {
			id, _ := requestID.(string)
			if !operation.PreserveRequestID || !contract.IsID(id) {
				return Action{}, invalid
			}
		}
	}
	arguments, err := writeArguments(parameters, secret, limit)
	if err != nil {
		return Action{}, err
	}
	var allocate []string
	for _, field := range operation.Allocate {
		if value, provided := parameters[field]; provided {
			id, _ := value.(string)
			if !contract.IsID(id) {
				return Action{}, invalid
			}
		} else {
			allocate = append(allocate, field)
		}
	}
	kind := "plugin"
	if operation.Outcome == "" {
		kind = "broker"
	}
	preview := make(map[string]any, len(parameters))
	for key, value := range parameters {
		if strings.HasSuffix(key, "Base64") {
			continue
		}
		preview[key] = value
	}
	display, _ := contract.CanonicalJSON(preview)
	return Action{
		ProposedTask: ProposedTask{Title: plugin.Key + " / " + operation.Key}, Kind: kind, Safety: operation.Safety,
		PluginKey: plugin.Key, InstallationID: plugin.InstallationID, PackageDigest: plugin.PackageDigest,
		Operation: operation.Key, Outcome: operation.Outcome, Arguments: arguments, Allocate: allocate,
		Preview: clip(string(display), 720), PluginName: plugin.Name,
	}, nil
}

func prepareWorkspaceChange(parameters map[string]any, operation *CatalogOperation) error {
	switch parameters["action"] {
	case "create":
		operation.Allocate = []string{"workspaceId"}
	case "createPanel":
		operation.Allocate = []string{"panelId"}
	case "rename", "reorder", "remove", "removePanel", "clearPanels":
	default:
		return storage.ErrForbidden
	}
	return nil
}

func catalogPage[T any](values []T, offset, limit int) (string, error) {
	if offset < 0 || offset > len(values) {
		return "", invalid
	}
	end := min(offset+limit, len(values))
	for end > offset+1 {
		source, err := json.Marshal(values[offset:end])
		if err != nil {
			return "", err
		}
		if len(source) <= 11000 {
			break
		}
		end--
	}
	var next *int
	if end < len(values) {
		next = &end
	}
	return marshalTool(map[string]any{"items": values[offset:end], "nextOffset": next})
}

func writeArguments(values map[string]any, secret string, limit int) (json.RawMessage, error) {
	arguments, err := contract.CanonicalJSON(values)
	if err != nil || len(arguments) > limit || secret != "" && strings.Contains(string(arguments), secret) {
		return nil, invalid
	}
	return arguments, nil
}
