package contract

import (
	"bytes"
	"encoding/xml"
	"path"
	"regexp"
	"slices"
	"strings"
	"unicode"
	"unicode/utf8"
)

var repositoryURL = regexp.MustCompile(`^https://github\.com/([A-Za-z0-9](?:[A-Za-z0-9-]{0,37}[A-Za-z0-9])?)/([A-Za-z0-9_.-]{1,100})$`)

func (p *PluginDeclaration) displayFiles() map[string]int64 {
	limits := make(map[string]int64)
	for _, name := range p.Readme {
		limits[name] = 64 << 10
	}
	if p.AppIcon != "" {
		limits[p.AppIcon] = 256 << 10
	}
	if p.Preview != "" {
		limits[p.Preview] = 768 << 10
	}
	return limits
}

func (p *PluginDeclaration) decodeDisplay(raw, files map[string]any) bool {
	if value, exists := raw["url"]; exists {
		p.URL, _ = value.(string)
		match := repositoryURL.FindStringSubmatch(p.URL)
		if match == nil || strings.Contains(match[1], "--") || match[2] == "." || match[2] == ".." {
			return false
		}
	}
	if value, exists := raw["author"]; exists {
		author, _ := value.(string)
		p.Author = strings.TrimSpace(author)
		if p.Author == "" || utf8.RuneCountInString(p.Author) > 80 || strings.ContainsFunc(author, func(r rune) bool {
			return unicode.IsControl(r) || unicode.Is(unicode.Bidi_Control, r) || r == '\u2028' || r == '\u2029'
		}) {
			return false
		}
	}
	if value, exists := raw["readme"]; exists {
		names, ok := value.(map[string]any)
		if !ok || !objectFields(names, []string{"default"}, []string{"en", "zh"}) || names["default"] != "README.md" {
			return false
		}
		p.Readme = map[string]string{}
		for language, entry := range names {
			name, ok := entry.(string)
			if !ok || path.Ext(name) != ".md" {
				return false
			}
			p.Readme[language] = name
		}
	}
	if value, exists := raw["appIcon"]; exists {
		p.AppIcon, _ = value.(string)
		if !slices.Contains([]string{".webp", ".png", ".svg"}, path.Ext(p.AppIcon)) {
			return false
		}
	}
	if value, exists := raw["preview"]; exists {
		p.Preview, _ = value.(string)
		if !slices.Contains([]string{".webp", ".png", ".jpg", ".jpeg"}, path.Ext(p.Preview)) {
			return false
		}
	}
	display := p.displayFiles()
	expected := len(p.Readme)
	if p.AppIcon != "" {
		expected++
	}
	if p.Preview != "" {
		expected++
	}
	if len(display) != expected {
		return false
	}
	var total int64
	for name, limit := range display {
		metadata, ok := files[name].(map[string]any)
		size, valid := pluginInteger(metadata["size"])
		if !ok || !valid || size < 1 || size > limit || name == p.Entry {
			return false
		}
		for _, view := range p.Views {
			if name == view.Entry {
				return false
			}
		}
		total += size
	}
	return total <= 1<<20
}

func (p *PluginDeclaration) marketplaceReady() bool {
	if p.URL == "" || p.Author == "" || p.Readme["default"] == "" || p.AppIcon == "" || path.Ext(p.AppIcon) == ".svg" || p.Version == "0.0.0" || ReleaseChannel(p.MinAppVersion) == "" {
		return false
	}
	for _, language := range []string{"zh", "en"} {
		if strings.TrimSpace(p.Name[language]) == "" || p.Description[language] == "" || len(p.Description[language]) > 512 {
			return false
		}
	}
	return true
}

func (p *PluginDeclaration) validDisplayAssets(files map[string][]byte) bool {
	for _, name := range p.Readme {
		if !utf8.Valid(files[name]) {
			return false
		}
	}
	if p.Preview != "" && !validDisplayImage(files[p.Preview], path.Ext(p.Preview), false) {
		return false
	}
	if p.AppIcon == "" {
		return true
	}
	body := files[p.AppIcon]
	if path.Ext(p.AppIcon) != ".svg" {
		return validDisplayImage(body, path.Ext(p.AppIcon), true)
	}
	decoder := xml.NewDecoder(bytes.NewReader(body))
	for {
		token, err := decoder.Token()
		if err != nil {
			return false
		}
		if start, ok := token.(xml.StartElement); ok {
			return start.Name.Local == "svg" && decoder.Skip() == nil
		}
	}
}
