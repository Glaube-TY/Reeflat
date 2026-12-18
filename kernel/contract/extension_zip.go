package contract

import (
	"archive/zip"
	"bytes"
	"compress/flate"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"hash/crc32"
	"io"
	"path"
	"strings"
)

const manifestLimit = 128 * 1024
const maxExpansion = 100

func extensionDirectory(source []byte) (int, bool) {
	if len(source) < 22 || len(source) > MaxPluginPackageBytes {
		return 0, false
	}
	u16, u32 := binary.LittleEndian.Uint16, binary.LittleEndian.Uint32
	end := source[len(source)-22:]
	count := int(u16(end[10:]))
	if u32(end) != 0x06054b50 || u32(end[4:]) != 0 || int(u16(end[8:])) != count || count < 2 || count > MaxAppearanceResources+1 || u16(end[20:]) != 0 {
		return 0, false
	}
	start := int64(u32(end[16:]))
	if start+int64(u32(end[12:])) != int64(len(source)-22) {
		return 0, false
	}
	directory := source[start : len(source)-22]
	offset := 0
	for range count {
		if len(directory) < 46 || u32(directory) != 0x02014b50 || u16(directory[6:]) > 20 ||
			u16(directory[8:])&^uint16(0x808) != 0 || u32(directory[30:]) != 0 || u16(directory[34:]) != 0 {
			return 0, false
		}
		nameSize := int(u16(directory[28:]))
		if nameSize == 0 || nameSize > 240 || len(directory) < 46+nameSize || int64(u32(directory[42:])) != int64(offset) || offset+30+nameSize > int(start) {
			return 0, false
		}
		header := source[offset : offset+30+nameSize]
		if u32(header) != 0x04034b50 || !bytes.Equal(header[4:14], directory[6:16]) ||
			int(u16(header[26:])) != nameSize || u16(header[28:]) != 0 || !bytes.Equal(header[30:], directory[46:46+nameSize]) {
			return 0, false
		}
		compressed, expanded := int64(u32(directory[20:])), int64(u32(directory[24:]))
		if expanded > MaxPluginPackageBytes || expanded > compressed*maxExpansion || int64(offset+len(header))+compressed > start {
			return 0, false
		}
		offset += len(header) + int(compressed)
		if u16(header[6:])&8 != 0 {
			if offset+16 > int(start) || u32(source[offset:]) != 0x08074b50 ||
				!bytes.Equal(source[offset+4:offset+16], directory[16:28]) || !bytes.Equal(header[14:26], make([]byte, 12)) {
				return 0, false
			}
			offset += 16
		} else if !bytes.Equal(header[14:26], directory[16:28]) {
			return 0, false
		}
		mode := u32(directory[38:])
		if kind := mode >> 28; kind != 0 && kind != 8 || mode&0x58 != 0 {
			return 0, false
		}
		directory = directory[46+nameSize:]
	}
	return count, len(directory) == 0 && offset == int(start)
}

func readExtensionEntry(source []byte, file *zip.File, remaining int) ([]byte, error) {
	offset, err := file.DataOffset()
	if err != nil || offset < 0 || offset+int64(file.CompressedSize) > int64(len(source)) || file.UncompressedSize64 > uint64(remaining) {
		return nil, ErrPackageEnvelope
	}
	compressed := bytes.NewReader(source[offset : offset+int64(file.CompressedSize)])
	var reader io.Reader = compressed
	switch file.Method {
	case zip.Deflate:
		stream := flate.NewReader(compressed)
		defer stream.Close()
		reader = stream
	case zip.Store:
	default:
		return nil, ErrPackageEnvelope
	}
	remaining = min(remaining, int(file.UncompressedSize64))
	content, err := io.ReadAll(io.LimitReader(reader, int64(remaining)+1))
	if err != nil || len(content) > remaining || compressed.Len() != 0 || uint64(len(content)) != file.UncompressedSize64 || crc32.ChecksumIEEE(content) != file.CRC32 {
		return nil, ErrPackageEnvelope
	}
	return content, nil
}

func DecodeExtensionPackage(source []byte) (*PackageEnvelope, error) {
	count, ok := extensionDirectory(source)
	if !ok {
		return nil, ErrPackageEnvelope
	}
	archive, err := zip.NewReader(bytes.NewReader(source), int64(len(source)))
	if err != nil || len(archive.File) != count {
		return nil, ErrPackageEnvelope
	}
	entries := make(map[string]*zip.File, count)
	names := make(map[string]bool, count)
	for _, file := range archive.File {
		folded := strings.ToLower(file.Name)
		if !ResourcePath(file.Name) || names[folded] || !file.Mode().IsRegular() {
			return nil, ErrPackageEnvelope
		}
		names[folded] = true
		entries[file.Name] = file
	}
	manifest := entries["plugin.json"]
	if manifest == nil {
		return nil, ErrPackageEnvelope
	}
	delete(entries, "plugin.json")
	body, err := readExtensionEntry(source, manifest, manifestLimit)
	var raw map[string]any
	if err != nil || Decode(body, &raw) != nil {
		return nil, ErrPackageEnvelope
	}
	if _, exists := raw["requiredCapabilities"]; !exists {
		raw["requiredCapabilities"] = []any{}
	}
	declaration, err := CanonicalJSON(raw)
	if err != nil || len(declaration) > manifestLimit {
		return nil, ErrPackageEnvelope
	}
	plugin, err := DecodePluginDeclaration(declaration)
	if err != nil {
		return nil, err
	}
	files := raw["files"].(map[string]any)
	if len(files) != len(entries) {
		return nil, ErrPackageEnvelope
	}
	if _, declared := raw["appIcon"]; declared && plugin.AppIcon == "" {
		return nil, ErrPackageEnvelope
	}
	if appearance := plugin.Appearance; appearance != nil {
		_, search := raw["searchSources"]
		_, schema := raw["dataSchemaVersion"]
		if search || schema || appearance.Entry != "" && len(appearance.Icons) != 0 {
			return nil, ErrPackageEnvelope
		}
	}
	resources := make(map[string][]byte, len(entries))
	total := len(body)
	for name, file := range entries {
		metadata, ok := files[name].(map[string]any)
		if !ok {
			return nil, ErrPackageEnvelope
		}
		limit := MaxPluginPackageBytes - total
		if plugin.Appearance != nil {
			limit = min(limit, 1024*1024)
			if plugin.Appearance.Entry == "" && (path.Ext(name) == ".css" || path.Ext(name) == ".woff2") {
				return nil, ErrPackageEnvelope
			}
		}
		if name == plugin.AppIcon {
			limit = min(limit, 256*1024)
		}
		content, err := readExtensionEntry(source, file, limit)
		if err != nil || !pluginIntegerEqual(metadata["size"], int64(len(content))) {
			return nil, ErrPackageEnvelope
		}
		hash := sha256.Sum256(content)
		if metadata["sha256"] != hex.EncodeToString(hash[:]) {
			return nil, ErrPackageEnvelope
		}
		total += len(content)
		resources[name] = content
	}
	if total > len(source)*maxExpansion {
		return nil, ErrPackageEnvelope
	}
	hash := sha256.Sum256(source)
	return &PackageEnvelope{source: bytes.Clone(source), declaration: declaration, resources: resources, digest: hex.EncodeToString(hash[:])}, nil
}
