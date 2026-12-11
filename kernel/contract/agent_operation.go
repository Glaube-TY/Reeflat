package contract

import "slices"

func decodeAgentOperationPolicy(value any, input *OperationSchema) (*AgentOperationPolicy, bool) {
	fields, valid := value.(map[string]any)
	if !valid || !objectFields(fields, []string{"safety"}, []string{"outcome", "allocate", "useResult", "staging", "preserveRequestId"}) {
		return nil, false
	}
	safety, _ := fields["safety"].(string)
	if safety != AgentRoutine && safety != AgentHighImpact {
		return nil, false
	}
	if value, present := fields["useResult"]; present {
		staging, present := fields["staging"]
		if value != true || present && (staging != true || safety != AgentRoutine) || len(fields) != 2 && (!present || len(fields) != 3) {
			return nil, false
		}
		return &AgentOperationPolicy{Safety: safety, UseResult: true, Staging: present}, true
	}
	outcome, _ := fields["outcome"].(string)
	if !PluginKey(outcome) {
		return nil, false
	}
	requestID := input.properties["requestId"]
	if requestID == nil || requestID.kind != "string" {
		return nil, false
	}
	previous, provided := fields["preserveRequestId"]
	if _, staging := fields["staging"]; staging || provided && (previous != true || !slices.Contains(input.required, "requestId")) {
		return nil, false
	}
	policy := &AgentOperationPolicy{Safety: safety, Outcome: outcome, PreserveRequestID: provided}
	if _, exists := fields["allocate"]; !exists {
		return policy, true
	}
	allocation, valid := pluginList(fields["allocate"], 4)
	if !valid {
		return nil, false
	}
	for _, value := range allocation {
		field, isString := value.(string)
		if !isString || field == "requestId" || slices.Contains(policy.Allocate, field) {
			return nil, false
		}
		parameter := input.properties[field]
		if parameter == nil || parameter.kind != "string" {
			return nil, false
		}
		policy.Allocate = append(policy.Allocate, field)
	}
	return policy, true
}

func matchesAgentReceipt(input, receipt *OperationSchema) bool {
	requestID, sourceID := receipt.properties["requestId"], input.properties["requestId"]
	if requestID == nil || sourceID == nil || requestID.kind != "string" || !requestID.includes(sourceID) {
		return false
	}
	for _, field := range receipt.required {
		if field == "requestId" {
			continue
		}
		parameter := input.properties[field]
		if parameter == nil || !receipt.properties[field].includes(parameter) || !slices.Contains(input.required, field) {
			return false
		}
	}
	return true
}
