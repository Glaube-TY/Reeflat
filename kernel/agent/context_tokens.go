package agent

import (
	"encoding/base64"
	"encoding/json"
	"image"
	"strings"

	"github.com/cloudwego/eino/schema"
	"github.com/tiktoken-go/tokenizer"
)

func contextInputWindow(window int) int {
	if window <= 0 {
		window = defaultContextWindow
	}
	reserve := min(4096, max(1, window/8))
	return max(1, window-reserve)
}

func contextCodec(modelID string) tokenizer.Codec {
	modelID = strings.ToLower(strings.TrimSpace(modelID))
	if split := strings.LastIndexByte(modelID, '/'); split >= 0 {
		modelID = modelID[split+1:]
	}
	if codec, err := tokenizer.ForModel(tokenizer.Model(modelID)); err == nil {
		return codec
	}
	encoding := tokenizer.Cl100kBase
	if strings.HasPrefix(modelID, "gpt-5") || strings.HasPrefix(modelID, "gpt-6") {
		encoding = tokenizer.O200kBase
	}
	codec, _ := tokenizer.Get(encoding)
	return codec
}

func contextTextTokens(modelID, text string) int {
	return countContextText(contextCodec(modelID), text)
}

func countContextText(codec tokenizer.Codec, text string) int {
	if text == "" {
		return 0
	}
	if codec != nil {
		if count, err := codec.Count(text); err == nil {
			return count
		}
	}
	return len(text)
}

func contextImageTokens(part *schema.MessageInputImage) int {
	const estimate = 1024
	if part.Detail == schema.ImageURLDetailLow {
		return 85
	}
	if part.Base64Data == nil {
		return estimate
	}
	reader := base64.NewDecoder(base64.StdEncoding, strings.NewReader(*part.Base64Data))
	config, _, err := image.DecodeConfig(reader)
	if err != nil || config.Width <= 0 || config.Height <= 0 {
		return estimate
	}
	width, height := float64(config.Width), float64(config.Height)
	scale := min(1.0, 2048/max(width, height))
	width, height = width*scale, height*scale
	scale = min(1.0, 768/min(width, height))
	columns, rows := (int(width*scale)+511)/512, (int(height*scale)+511)/512
	return 85 + 170*max(1, columns*rows)
}

func contextMessageTokens(codec tokenizer.Codec, message *schema.Message) int {
	if message == nil {
		return 0
	}
	count := 3 + countContextText(codec, string(message.Role)) + countContextText(codec, message.Name) +
		countContextText(codec, message.ToolCallID) + countContextText(codec, message.ToolName)
	if len(message.UserInputMultiContent) == 0 {
		count += countContextText(codec, message.Content)
	}
	for _, part := range message.UserInputMultiContent {
		count += countContextText(codec, part.Text)
		switch {
		case part.Image != nil:
			count += contextImageTokens(part.Image)
		case part.Audio != nil || part.Video != nil || part.File != nil:
			count += 1024
		}
	}
	for _, call := range message.ToolCalls {
		count += 3 + countContextText(codec, call.ID) + countContextText(codec, call.Function.Name) + countContextText(codec, call.Function.Arguments)
	}
	if len(message.ToolCalls) != 0 {
		count += countContextText(codec, message.ReasoningContent)
	}
	return count
}

func contextToolsTokens(codec tokenizer.Codec, tools []*schema.ToolInfo) int {
	if len(tools) == 0 {
		return 0
	}
	functions, err := responseFunctions(tools)
	if err != nil {
		return 128 * len(tools)
	}
	encoded, err := json.Marshal(functions)
	if err != nil {
		return 128 * len(tools)
	}
	return countContextText(codec, string(encoded))
}

func contextTokens(modelID string, messages []*schema.Message, tools []*schema.ToolInfo) int {
	codec := contextCodec(modelID)
	count := 3 + contextToolsTokens(codec, tools)
	for _, message := range messages {
		count += contextMessageTokens(codec, message)
	}
	return count
}
