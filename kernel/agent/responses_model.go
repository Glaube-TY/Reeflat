package agent

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"strings"

	"github.com/cloudwego/eino/components/model"
	"github.com/cloudwego/eino/schema"
)

const responseFrameLimit = 4 << 20
const responsesReplayKey = "reeflat.responses.output"

type responsesModel struct {
	client   *http.Client
	endpoint string
	key      string
	modelID  string
	effort   string
	tools    []*schema.ToolInfo
}

type responseFunction struct {
	Type        string          `json:"type"`
	Name        string          `json:"name"`
	Description string          `json:"description,omitempty"`
	Parameters  json.RawMessage `json:"parameters"`
	Strict      bool            `json:"strict"`
}

func (m *responsesModel) WithTools(tools []*schema.ToolInfo) (model.ToolCallingChatModel, error) {
	bound := *m
	bound.tools = tools
	return &bound, nil
}

func responseFunctions(tools []*schema.ToolInfo) ([]responseFunction, error) {
	functions := make([]responseFunction, 0, len(tools))
	for _, tool := range tools {
		parameters := json.RawMessage(`{"type":"object","properties":{}}`)
		specification, err := tool.ParamsOneOf.ToJSONSchema()
		if err != nil {
			return nil, err
		}
		if specification != nil {
			parameters, err = json.Marshal(specification)
			if err != nil {
				return nil, err
			}
		}
		functions = append(functions, responseFunction{Type: "function", Name: tool.Name, Description: tool.Desc, Parameters: parameters})
	}
	return functions, nil
}

func (m *responsesModel) inputs(messages []*schema.Message) []any {
	input := make([]any, 0, len(messages))
	for _, message := range messages {
		if message.Role == schema.Tool {
			input = append(input, map[string]string{"type": "function_call_output", "call_id": message.ToolCallID, "output": message.Content})
			continue
		}
		if encoded, ok := message.Extra[responsesReplayKey].(string); ok && len(message.ToolCalls) != 0 {
			var replay []json.RawMessage
			if json.Unmarshal([]byte(encoded), &replay) == nil && len(replay) != 0 {
				for _, item := range replay {
					input = append(input, item)
				}
				continue
			}
		}
		if len(message.UserInputMultiContent) != 0 {
			content := make([]map[string]string, 0, len(message.UserInputMultiContent))
			for _, item := range message.UserInputMultiContent {
				switch item.Type {
				case schema.ChatMessagePartTypeText:
					content = append(content, map[string]string{"type": "input_text", "text": item.Text})
				case schema.ChatMessagePartTypeImageURL:
					if item.Image == nil || item.Image.Base64Data == nil {
						continue
					}
					content = append(content, map[string]string{
						"type": "input_image", "detail": string(item.Image.Detail),
						"image_url": "data:" + item.Image.MIMEType + ";base64," + *item.Image.Base64Data,
					})
				}
			}
			input = append(input, map[string]any{"role": string(message.Role), "content": content})
		} else if message.Content != "" {
			input = append(input, map[string]string{"role": string(message.Role), "content": message.Content})
		}
		for _, call := range message.ToolCalls {
			input = append(input, map[string]string{"type": "function_call", "call_id": call.ID, "name": call.Function.Name, "arguments": call.Function.Arguments})
		}
	}
	return input
}

func (m *responsesModel) request(ctx context.Context, messages []*schema.Message, streaming bool, options []model.Option) (*http.Response, error) {
	payload := map[string]any{"model": m.modelID, "input": m.inputs(messages), "store": false, "stream": streaming}
	modelOptions := model.GetCommonOptions(&model.Options{Tools: m.tools}, options...)
	if modelOptions.MaxTokens != nil {
		payload["max_output_tokens"] = *modelOptions.MaxTokens
	}
	if len(modelOptions.Tools) != 0 {
		tools, err := responseFunctions(modelOptions.Tools)
		if err != nil {
			return nil, modelUnavailable
		}
		payload["tools"] = tools
	}
	if m.effort != "" {
		reasoning := map[string]string{"effort": m.effort}
		if _, traced := ctx.Value(reasoningTraceKey{}).(reasoningTraceSource); traced && m.effort != "none" {
			reasoning["summary"] = "auto"
		}
		payload["reasoning"] = reasoning
	}
	encoded, err := json.Marshal(payload)
	if err != nil {
		return nil, modelUnavailable
	}
	request, err := http.NewRequestWithContext(ctx, http.MethodPost, m.endpoint, bytes.NewReader(encoded))
	if err != nil {
		return nil, modelUnavailable
	}
	request.Header.Set("Content-Type", "application/json")
	if streaming {
		request.Header.Set("Accept", "text/event-stream")
	}
	if m.key != "" {
		request.Header.Set("Authorization", "Bearer "+m.key)
	}
	response, err := m.client.Do(request)
	if err != nil {
		if isStreamingUnsupported(err) {
			return nil, modelStreamingUnsupported
		}
		return nil, normalizeModelError(err)
	}
	if response.StatusCode != http.StatusOK {
		defer response.Body.Close()
		if response.StatusCode == http.StatusBadRequest || response.StatusCode == http.StatusRequestEntityTooLarge || response.StatusCode == http.StatusUnprocessableEntity {
			var failure struct {
				Error responseFailure `json:"error"`
			}
			if body, err := io.ReadAll(io.LimitReader(response.Body, 64<<10)); err == nil && json.Unmarshal(body, &failure) == nil {
				if isContextLimitCode(failure.Error.Code) {
					return nil, contextWindowExceeded
				}
				if streaming && streamingUnsupported(failure.Error.Code, failure.Error.Param) {
					return nil, modelStreamingUnsupported
				}
			}
		}
		return nil, modelStatusError(response.StatusCode)
	}
	return response, nil
}

type responseFailure struct {
	Code  string `json:"code"`
	Param string `json:"param"`
}

type responseOutput struct {
	Status            string            `json:"status"`
	Output            []json.RawMessage `json:"output"`
	Error             responseFailure   `json:"error"`
	IncompleteDetails struct {
		Reason string `json:"reason"`
	} `json:"incomplete_details"`
	Usage struct {
		InputTokens  int `json:"input_tokens"`
		OutputTokens int `json:"output_tokens"`
		TotalTokens  int `json:"total_tokens"`
	} `json:"usage"`
}

func (output responseOutput) failure() error {
	if isContextLimitCode(output.Error.Code) || isContextLimitCode(output.IncompleteDetails.Reason) {
		return contextWindowExceeded
	}
	if output.Status == "incomplete" {
		return modelOutputIncomplete
	}
	return modelProviderFailed
}

func (m *responsesModel) message(output responseOutput, observeSummary func(string, int, string)) (*schema.Message, error) {
	if output.Status != "completed" || output.Output == nil {
		return nil, output.failure()
	}
	var text strings.Builder
	var calls []schema.ToolCall
	replay := make([]json.RawMessage, 0, len(output.Output))
	callIDs := make(map[string]bool)
	for _, source := range output.Output {
		var item struct {
			ID      string `json:"id"`
			Type    string `json:"type"`
			CallID  string `json:"call_id"`
			Summary []struct {
				Type string `json:"type"`
				Text string `json:"text"`
			} `json:"summary"`
			Name      string `json:"name"`
			Arguments string `json:"arguments"`
			Content   []struct {
				Type    string `json:"type"`
				Text    string `json:"text"`
				Refusal string `json:"refusal"`
			} `json:"content"`
		}
		if json.Unmarshal(source, &item) != nil {
			return nil, modelUnavailable
		}
		switch item.Type {
		case "message":
			for _, part := range item.Content {
				if part.Type == "output_text" {
					text.WriteString(part.Text)
				}
				if part.Type == "refusal" {
					text.WriteString(part.Refusal)
				}
			}
		case "reasoning":
			if observeSummary != nil {
				for index, summary := range item.Summary {
					if summary.Type == "summary_text" {
						observeSummary(item.ID, index, summary.Text)
					}
				}
			}
		case "function_call":
			if item.CallID == "" || item.Name == "" || callIDs[item.CallID] || !json.Valid([]byte(item.Arguments)) {
				return nil, modelUnavailable
			}
			callIDs[item.CallID] = true
			index := len(calls)
			calls = append(calls, schema.ToolCall{Index: &index, ID: item.CallID, Type: "function", Function: schema.FunctionCall{Name: item.Name, Arguments: item.Arguments}})
		default:
			continue
		}
		replay = append(replay, source)
	}
	message := schema.AssistantMessage(text.String(), calls)
	if len(calls) != 0 {
		encoded, err := json.Marshal(replay)
		if err != nil {
			return nil, modelInvalidResponse
		}
		message.Extra = map[string]any{responsesReplayKey: string(encoded)}
	}
	if output.Usage.InputTokens > 0 {
		message.ResponseMeta = &schema.ResponseMeta{Usage: &schema.TokenUsage{PromptTokens: output.Usage.InputTokens, CompletionTokens: output.Usage.OutputTokens, TotalTokens: output.Usage.TotalTokens}}
	}
	return message, nil
}

func (m *responsesModel) Generate(ctx context.Context, messages []*schema.Message, options ...model.Option) (*schema.Message, error) {
	response, err := m.request(ctx, messages, false, options)
	if err != nil {
		return nil, err
	}
	defer response.Body.Close()
	body, err := io.ReadAll(io.LimitReader(response.Body, responseFrameLimit+1))
	var output responseOutput
	if err != nil {
		return nil, normalizeModelError(err)
	}
	if len(body) > responseFrameLimit || json.Unmarshal(body, &output) != nil {
		return nil, modelInvalidResponse
	}
	var observeSummary func(string, int, string)
	if source, traced := ctx.Value(reasoningTraceKey{}).(reasoningTraceSource); traced {
		observeSummary = func(_ string, _ int, value string) {
			block := source.block()
			block.push(value)
			block.finish(true)
		}
	}
	return m.message(output, observeSummary)
}

func (m *responsesModel) Stream(ctx context.Context, messages []*schema.Message, options ...model.Option) (*schema.StreamReader[*schema.Message], error) {
	response, err := m.request(ctx, messages, true, options)
	if err != nil {
		return nil, err
	}
	reader, writer := schema.Pipe[*schema.Message](8)
	go func() {
		defer writer.Close()
		defer response.Body.Close()
		scanner := bufio.NewScanner(response.Body)
		scanner.Buffer(make([]byte, 32768), responseFrameLimit)
		streamedText := false
		reasoning, traced := ctx.Value(reasoningTraceKey{}).(reasoningTraceSource)
		type summaryKey struct {
			itemID string
			index  int
		}
		summaries := map[summaryKey]*reasoningTraceBlock{}
		observeSummary := func(itemID string, index int, value string, final bool) {
			if !traced || len(itemID) > 128 || index < 0 || index >= executionTraceLimit {
				return
			}
			key := summaryKey{itemID, index}
			block := summaries[key]
			if block == nil {
				if len(summaries) >= executionTraceLimit || value == "" {
					return
				}
				block = reasoning.block()
				summaries[key] = block
				block.push(value)
			} else if !final {
				block.push(value)
			}
			if final {
				block.finish(true)
			}
		}
		defer func() {
			for _, block := range summaries {
				block.finish(false)
			}
		}()
		for scanner.Scan() {
			source, found := bytes.CutPrefix(scanner.Bytes(), []byte("data:"))
			if !found {
				continue
			}
			var event struct {
				Type         string          `json:"type"`
				Delta        string          `json:"delta"`
				Text         string          `json:"text"`
				ItemID       string          `json:"item_id"`
				SummaryIndex int             `json:"summary_index"`
				Response     responseOutput  `json:"response"`
				Code         string          `json:"code"`
				Error        responseFailure `json:"error"`
			}
			if json.Unmarshal(source, &event) != nil {
				writer.Send(nil, modelInvalidResponse)
				return
			}
			switch event.Type {
			case "response.output_text.delta", "response.refusal.delta":
				if event.Delta != "" {
					streamedText = true
					if writer.Send(schema.AssistantMessage(event.Delta, nil), nil) {
						return
					}
				}
			case "response.reasoning_summary_text.delta":
				observeSummary(event.ItemID, event.SummaryIndex, event.Delta, false)
			case "response.reasoning_summary_text.done":
				observeSummary(event.ItemID, event.SummaryIndex, event.Text, true)
			case "response.completed":
				message, err := m.message(event.Response, func(itemID string, index int, value string) {
					observeSummary(itemID, index, value, true)
				})
				if err == nil {
					for _, block := range summaries {
						block.finish(true)
					}
				}
				if err == nil && streamedText {
					message.Content = ""
				}
				writer.Send(message, err)
				return
			case "error", "response.failed", "response.incomplete":
				err := event.Response.failure()
				if isContextLimitCode(event.Code) || isContextLimitCode(event.Error.Code) {
					err = contextWindowExceeded
				}
				if (streamedText || len(summaries) > 0) && err == contextWindowExceeded {
					err = modelOutputIncomplete
				}
				writer.Send(nil, err)
				return
			}
		}
		err := modelStreamInterrupted
		if scanErr := scanner.Err(); scanErr != nil {
			err = normalizeModelError(scanErr)
		}
		writer.Send(nil, err)
	}()
	return reader, nil
}
