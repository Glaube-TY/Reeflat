package agent

import (
	"strings"
	"time"
)

var builtInContextWindows = map[string]int{
	"gpt-6.2-astra":                      1050000,
	"gpt-6.2-sol":                        1050000,
	"gpt-6.1-terra":                      1050000,
	"gpt-6.1-sol":                        1050000,
	"gpt-6-astra":                        1050000,
	"gpt-6-sol":                          1050000,
	"gpt-6-luna":                         1050000,
	"gpt-5.6-sol":                        1050000,
	"gpt-5.6-terra":                      1050000,
	"gpt-5.6-luna":                       1050000,
	"gpt-5.5":                            1050000,
	"gpt-5.5-pro":                        1050000,
	"gpt-5.4":                            1050000,
	"gpt-5.4-pro":                        1050000,
	"gpt-5.4-mini":                       400000,
	"gpt-5.4-nano":                       400000,
	"gpt-5.3-codex":                      400000,
	"gpt-5.2":                            400000,
	"gpt-5.2-codex":                      400000,
	"gpt-5.1":                            400000,
	"gpt-5.1-codex":                      400000,
	"gpt-5.1-codex-max":                  400000,
	"gpt-5.1-codex-mini":                 400000,
	"gpt-5-codex":                        400000,
	"gpt-5":                              400000,
	"gpt-5-mini":                         400000,
	"gpt-5-nano":                         400000,
	"o3":                                 200000,
	"gpt-4.1":                            1047576,
	"gpt-4.1-mini":                       1047576,
	"gpt-4o":                             128000,
	"gpt-4o-mini":                        128000,
	"claude-opus-4-8":                    1000000,
	"claude-opus-4-7":                    1000000,
	"claude-opus-4-6":                    200000,
	"claude-opus-4-5":                    200000,
	"claude-sonnet-4-6":                  200000,
	"claude-sonnet-4-5":                  200000,
	"claude-haiku-4-5":                   200000,
	"gemini-3.5-flash":                   1048576,
	"gemini-3.5-flash-lite":              1048576,
	"gemini-3.1-pro-preview-customtools": 1048576,
	"gemini-3.1-flash-lite":              1048576,
	"gemini-3-pro-preview":               1048576,
	"gemini-3-flash-preview":             1048576,
	"gemini-2.5-pro":                     1048576,
	"gemini-2.5-flash":                   1048576,
	"deepseek-flash":                     1000000,
	"deepseek-v4-flash":                  1000000,
	"deepseek-v4-pro":                    1000000,
}

func builtInContextWindow(id string) int {
	id = strings.ToLower(id[strings.LastIndexByte(id, '/')+1:])
	if window := builtInContextWindows[id]; window > 0 {
		return window
	}
	for _, layout := range []string{"2006-01-02", "20060102"} {
		if separator := len(id) - len(layout) - 1; separator > 0 && id[separator] == '-' {
			if _, err := time.Parse(layout, id[separator+1:]); err == nil {
				return builtInContextWindows[id[:separator]]
			}
		}
	}
	return 0
}
