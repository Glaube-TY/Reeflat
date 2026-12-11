package platform

import (
	"context"
	"strings"
)

type DesktopItem struct {
	EntryKey    string `json:"entryKey"`
	DisplayName string `json:"displayName"`
	Kind        string `json:"kind"`
}
type DesktopSystem interface {
	DesktopItems(context.Context) ([]DesktopItem, error)
	DesktopIcon(context.Context, string, int) ([]byte, error)
	OpenDesktopItem(context.Context, string) error
}
type LocalProgram struct {
	Grant    DirectoryGrant `json:"grant"`
	EntryKey string         `json:"entryKey"`
}
type ProgramTarget struct {
	TargetID    string `json:"targetId"`
	DisplayName string `json:"displayName"`
}
type ProgramSelection struct {
	PluginKey string `json:"pluginKey"`
	NameEN    string `json:"nameEN"`
	NameZH    string `json:"nameZH"`
}
type ProgramSelector interface {
	SelectPrograms(context.Context, ProgramSelection) ([]LocalProgram, error)
}
type ShellContextMenu interface {
	ShowShellContextMenu(context.Context, string, string) (ResourceMenuResult, error)
}

func ProgramExtension(extension string) bool {
	switch strings.ToLower(extension) {
	case ".exe", ".com", ".lnk", ".appref-ms", ".bat", ".cmd":
		return true
	}
	return false
}
