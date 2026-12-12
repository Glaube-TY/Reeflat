package contract

import (
	"regexp"
	"strconv"

	"github.com/Glaube-TY/Reeflat/kernel/internal/buildinfo"
)

const developmentAppVersion = "0.0.4"

var releaseVersion = regexp.MustCompile(`^(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})(-rc\.([1-9][0-9]{0,8}))?$`)

func CurrentAppVersion() string {
	if buildinfo.Version == "dev" {
		return developmentAppVersion
	}
	return buildinfo.Version
}

func ReleaseChannel(version string) string {
	parts := releaseVersion.FindStringSubmatch(version)
	if parts == nil {
		return ""
	}
	if parts[4] != "" {
		return "preview"
	}
	return "stable"
}

func CompareReleaseVersions(left, right string) (int, bool) {
	leftMatch, rightMatch := releaseVersion.FindStringSubmatch(left), releaseVersion.FindStringSubmatch(right)
	if leftMatch == nil || rightMatch == nil {
		return 0, false
	}
	for _, index := range []int{1, 2, 3, 5} {
		first, _ := strconv.Atoi(leftMatch[index])
		second, _ := strconv.Atoi(rightMatch[index])
		if index == 5 {
			if first == 0 {
				first = 1000000000
			}
			if second == 0 {
				second = 1000000000
			}
		}
		if first < second {
			return -1, true
		}
		if first > second {
			return 1, true
		}
	}
	return 0, true
}

func CheckAppVersion(current, minimum string) string {
	if minimum == "" {
		return "min_app_version_missing"
	}
	if ReleaseChannel(minimum) == "" {
		return "invalid_min_app_version"
	}
	order, ok := CompareReleaseVersions(current, minimum)
	if !ok || order < 0 {
		return "app_version_too_low"
	}
	return ""
}

func (p *PluginDeclaration) decodeExtensionVersions(raw map[string]any) {
	format, valid := pluginInteger(raw["format"])
	if valid && format > 0 && format <= 2147483647 {
		p.Format = int(format)
	}
	if minimum, exists := raw["minAppVersion"]; exists {
		p.MinAppVersion, valid = minimum.(string)
		p.invalidMinimum = !valid || p.MinAppVersion == ""
	}
	schema, exists := raw["dataSchemaVersion"]
	if p.Runtime == "static" {
		p.invalidDataSchema = schema != nil
		return
	}
	p.DataSchemaVersion = 1
	if exists {
		p.DataSchemaVersion, valid = pluginInteger(schema)
		p.invalidDataSchema = !valid || p.DataSchemaVersion < 1 || p.DataSchemaVersion > 9007199254740991
	}
}

func (p *PluginDeclaration) CompatibilityIssue() string {
	if p == nil {
		return "invalid_manifest"
	}
	if p.invalidMinimum {
		return "invalid_min_app_version"
	}
	if issue := CheckAppVersion(CurrentAppVersion(), p.MinAppVersion); issue != "" {
		return issue
	}
	if p.Format != 3 || p.SDK != 2 {
		return "unsupported_format"
	}
	if p.invalidDataSchema {
		return "invalid_manifest"
	}
	return ""
}
