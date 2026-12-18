package contract

import (
	"bytes"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"regexp"
	"strings"
)

const MaxPluginPackageBytes = 4 * 1024 * 1024

var ErrPackageEnvelope = errors.New("invalid_plugin_package")
var pluginResourcePattern = regexp.MustCompile("^[A-Za-z0-9_/-]+(?:\\.[A-Za-z0-9_-]+)*$")
var pluginReservedPath = regexp.MustCompile("(?i)^(con|prn|aux|nul|com[0-9]|lpt[0-9])(?:\\.|$)")
var packageHashPattern = regexp.MustCompile("^[0-9a-f]{64}$")

// ResourcePath preserves the package's portable path contract; it never grants filesystem access.
func ResourcePath(value string) bool {
	if len(value) == 0 || len(value) > 240 || !pluginResourcePattern.MatchString(value) {
		return false
	}
	for _, part := range strings.Split(value, "/") {
		if part == "" || part == "." || part == ".." || pluginReservedPath.MatchString(part) {
			return false
		}
	}
	return true
}

// PackageEnvelope proves only distribution bytes. Catalog must admit declarations and bind identity before execution.
type PackageEnvelope struct {
	source, declaration []byte
	resources           map[string][]byte
	digest              string
}

func (p *PackageEnvelope) Bytes() []byte       { return bytes.Clone(p.source) }
func (p *PackageEnvelope) Declaration() []byte { return bytes.Clone(p.declaration) }
func (p *PackageEnvelope) Digest() string      { return p.digest }
func (p *PackageEnvelope) Resource(name string) ([]byte, bool) {
	content, exists := p.resources[name]
	return bytes.Clone(content), exists
}
func DecodeBuiltinPackageEnvelope(source []byte) (*PackageEnvelope, error) {
	var envelope map[string]any
	if err := decodeBoundedObject(source, &envelope, MaxPluginPackageBytes); err != nil {
		return nil, errors.Join(ErrPackageEnvelope, err)
	}
	if len(envelope) != 2 {
		return nil, ErrPackageEnvelope
	}
	manifest, ok := envelope["manifest"].(map[string]any)
	if !ok {
		return nil, ErrPackageEnvelope
	}
	metadata, ok := manifest["files"].(map[string]any)
	if !ok || len(metadata) == 0 || len(metadata) > pluginResourceLimit(manifest) {
		return nil, ErrPackageEnvelope
	}
	payload, ok := envelope["files"].(map[string]any)
	if !ok || len(payload) != len(metadata) {
		return nil, ErrPackageEnvelope
	}
	normalized, err := NormalizeJSON(source)
	if err != nil || !bytes.Equal(normalized, source) {
		return nil, ErrPackageEnvelope
	}
	declaration, err := CanonicalJSON(manifest)
	if err != nil || len(declaration) > 128*1024 {
		return nil, ErrPackageEnvelope
	}
	resources := make(map[string][]byte, len(metadata))
	names := make(map[string]bool, len(metadata))
	total := 0
	for name, value := range metadata {
		folded := strings.ToLower(name)
		if !ResourcePath(name) || names[folded] {
			return nil, ErrPackageEnvelope
		}
		names[folded] = true
		entry, ok := value.(map[string]any)
		if !ok || len(entry) != 2 {
			return nil, ErrPackageEnvelope
		}
		rawSize, sizeOK := entry["size"].(json.Number)
		expected, hashOK := entry["sha256"].(string)
		if !sizeOK || !hashOK || !packageHashPattern.MatchString(expected) {
			return nil, ErrPackageEnvelope
		}
		size, err := rawSize.Int64()
		if err != nil || size < 0 || size > MaxPluginPackageBytes {
			return nil, ErrPackageEnvelope
		}
		encoded, ok := payload[name].(string)
		if !ok {
			return nil, ErrPackageEnvelope
		}
		content, err := base64.StdEncoding.Strict().DecodeString(encoded)
		if err != nil || base64.StdEncoding.EncodeToString(content) != encoded || int64(len(content)) != size {
			return nil, ErrPackageEnvelope
		}
		total += len(content)
		if total > MaxPluginPackageBytes {
			return nil, ErrPackageEnvelope
		}
		hash := sha256.Sum256(content)
		if hex.EncodeToString(hash[:]) != expected {
			return nil, ErrPackageEnvelope
		}
		resources[name] = content
	}
	hash := sha256.Sum256(source)
	return &PackageEnvelope{source: bytes.Clone(source), declaration: declaration, resources: resources, digest: hex.EncodeToString(hash[:])}, nil
}

// NormalizeJSON preserves object order and uses the shared scalar codec; call Decode first.
func NormalizeJSON(source []byte) ([]byte, error) {
	decoder := json.NewDecoder(bytes.NewReader(source))
	decoder.UseNumber()
	var output []byte
	var visit func() error
	visit = func() error {
		token, err := decoder.Token()
		if err != nil {
			return err
		}
		switch token {
		case json.Delim('{'):
			output = append(output, '{')
			first := true
			for decoder.More() {
				if !first {
					output = append(output, ',')
				}
				first = false
				key, err := decoder.Token()
				if err != nil {
					return err
				}
				encoded, err := CanonicalJSON(key)
				if err != nil {
					return err
				}
				output = append(output, encoded...)
				output = append(output, ':')
				if err := visit(); err != nil {
					return err
				}
			}
			if _, err := decoder.Token(); err != nil {
				return err
			}
			output = append(output, '}')
		case json.Delim('['):
			output = append(output, '[')
			first := true
			for decoder.More() {
				if !first {
					output = append(output, ',')
				}
				first = false
				if err := visit(); err != nil {
					return err
				}
			}
			if _, err := decoder.Token(); err != nil {
				return err
			}
			output = append(output, ']')
		default:
			encoded, err := CanonicalJSON(token)
			if err != nil {
				return err
			}
			output = append(output, encoded...)
		}
		return nil
	}
	if err := visit(); err != nil {
		return nil, err
	}
	return output, nil
}
