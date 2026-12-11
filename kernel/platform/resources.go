package platform

import (
	"context"
	"path/filepath"
	"regexp"
	"strings"
	"unicode/utf16"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const MaxResourceIconBytes = 8192

func ValidResourceIconSize(size int) bool {
	switch size {
	case 16, 24, 32, 48, 64, 96, 128, 192, 256:
		return true
	}
	return false
}

type DirectoryOptions struct {
	HideWindowsShortcutFiles bool   `json:"hideWindowsShortcutFiles"`
	Identity                 string `json:"identity"`
	LaunchableOnly           bool   `json:"launchableOnly,omitempty"`
}

// DirectoryGrant crosses only trusted native composition, never a plugin response.
type DirectoryGrant struct {
	AuthorizationID string           `json:"authorizationId,omitempty"`
	Backend         string           `json:"backend"`
	Path            string           `json:"path"`
	DisplayName     string           `json:"displayName"`
	Options         DirectoryOptions `json:"options"`
}
type ResourceEntry struct {
	EntryKey    string `json:"entryKey"`
	DisplayName string `json:"displayName"`
	Kind        string `json:"kind"`
	Size        *int64 `json:"size,omitempty"`
}

type ResourcePage struct {
	Items      []ResourceEntry `json:"items"`
	NextOffset *int            `json:"nextOffset"`
}

// ResourceReader receives only Host-retained grants through trusted native composition.
type ResourceReader interface {
	ListResourceDirectory(context.Context, DirectoryGrant, string, int, int) (ResourcePage, error)
	ResourceEntryIcon(context.Context, DirectoryGrant, string, int) ([]byte, error)
}

type ResourceOpener interface {
	OpenResourceEntry(context.Context, DirectoryGrant, string) error
}

type ResourceMenuResult struct {
	Cancelled       bool   `json:"cancelled"`
	WorkbenchAction string `json:"workbenchAction,omitempty"`
}
type ResourceMenuOwner struct {
	OwnerWindow    string `json:"ownerWindow"`
	OwnerProcessID uint32 `json:"ownerProcessId"`
	Language       string `json:"language,omitempty"`
}
type ResourceContextMenu interface {
	ShowResourceContextMenu(context.Context, DirectoryGrant, string) (ResourceMenuResult, error)
}

type DirectoryDialogRequest struct {
	OwnerWindow    string `json:"ownerWindow"`
	OwnerProcessID uint32 `json:"ownerProcessId"`
	Title          string `json:"title"`
}

type ResourceSelection struct {
	PluginKey   string `json:"pluginKey"`
	NameEN      string `json:"nameEN"`
	NameZH      string `json:"nameZH"`
	Open        bool   `json:"open"`
	ContextMenu bool   `json:"contextMenu"`
}

// ResourceSelector presents trusted consent; nil means cancellation, not an empty grant.
type ResourceSelector interface {
	SelectResourceDirectory(context.Context, ResourceSelection) (*DirectoryGrant, error)
}

var directoryIdentityPattern = regexp.MustCompile("^[0-9a-f]{16}:[0-9a-f]{32}:[0-9a-f]{16}$")

func ValidDirectoryGrant(grant DirectoryGrant) bool {
	return (grant.AuthorizationID == "" || contract.IsID(grant.AuthorizationID)) && grant.Backend == "filesystem" && filepath.IsAbs(grant.Path) && filepath.Clean(grant.Path) == grant.Path && ValidSystemText(grant.Path, 8192) && ValidSystemText(grant.DisplayName, 512) && directoryIdentityPattern.MatchString(grant.Options.Identity)
}
func ResourceEntryKey(key string) bool {
	if !ValidSystemText(key, 1024) || strings.ContainsAny(key, "\\:\x00<>\"|?*") || strings.HasPrefix(key, "/") {
		return false
	}
	for _, part := range strings.Split(key, "/") {
		if part == "" || part == "." || part == ".." || strings.TrimSpace(part) != part || strings.HasSuffix(part, ".") || len(utf16.Encode([]rune(part))) > 255 {
			return false
		}
		base := strings.ToUpper(strings.SplitN(part, ".", 2)[0])
		if base == "CON" || base == "PRN" || base == "AUX" || base == "NUL" || len(base) == 4 && (strings.HasPrefix(base, "COM") || strings.HasPrefix(base, "LPT")) && base[3] >= '0' && base[3] <= '9' {
			return false
		}
		for _, r := range part {
			if r < 32 || r == 127 {
				return false
			}
		}
	}
	return true
}
