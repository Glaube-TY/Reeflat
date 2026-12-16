package storage

import (
	"encoding/json"
	"errors"
	"regexp"
	"strings"
	"unicode"
	"unicode/utf16"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

var bareHashPattern = regexp.MustCompile("^[0-9a-f]{64}$")
var fileExtensionPattern = regexp.MustCompile("^[a-z0-9]{1,16}$")
var errFileControl = errors.New("invalid_file_control")

// fileControl is the original platform request proof; it contains no second content authority.
type fileControl struct {
	ModuleKey, FileID, VersionID, ObjectID, RequestID string
	ContentHash, Extension, RelativePath              string
	ExpectedRevision, Size                            int64
	MIME, ExpectedState                               *string
	ContentDeleted                                    bool
}

func (c fileControl) validate() error {
	if !machineKey(c.ModuleKey) || !contract.IsID(c.FileID) || !contract.IsID(c.VersionID) ||
		!contract.IsID(c.ObjectID) || !contract.IsID(c.RequestID) || c.FileID == c.VersionID ||
		c.FileID == c.ObjectID || c.VersionID == c.ObjectID || c.ExpectedRevision < 0 ||
		c.ExpectedRevision >= maxSafeInteger || c.Size < 0 || c.Size > 256*1024*1024 ||
		!bareHashPattern.MatchString(c.ContentHash) || c.Extension != "" && !fileExtensionPattern.MatchString(c.Extension) {
		return errFileControl
	}
	if c.MIME != nil {
		mime := *c.MIME
		trimmed := strings.TrimFunc(mime, func(r rune) bool { return unicode.IsSpace(r) || r == '\uFEFF' })
		if !utf8.ValidString(mime) || mime == "" || mime != trimmed || len(utf16.Encode([]rune(mime))) > 255 ||
			strings.ContainsFunc(mime, func(r rune) bool { return r <= 31 || r == 127 }) {
			return errFileControl
		}
	}
	if c.RelativePath != "" && !validDataPath(c.RelativePath) {
		return errFileControl
	}
	return validateFileState(c.ExpectedState, c.ModuleKey)
}

func fileStateToken(moduleKey, fingerprint string) (string, error) {
	if !machineKey(moduleKey) || !bareHashPattern.MatchString(fingerprint) {
		return "", errFileControl
	}
	// This token uses the original insertion order, rather than canonical map-key order.
	value := struct {
		Module      string "json:\"module\""
		Fingerprint string "json:\"fingerprint\""
	}{moduleKey, fingerprint}
	encoded, err := json.Marshal(value)
	return string(encoded), err
}

func validateFileState(token *string, moduleKey string) error {
	if token == nil {
		return nil
	}
	if len(*token) > 1024 {
		return errFileControl
	}
	var value map[string]any
	if contract.Decode([]byte(*token), &value) != nil || len(value) != 2 || value["module"] != moduleKey {
		return errFileControl
	}
	fingerprint, ok := value["fingerprint"].(string)
	if !ok {
		return errFileControl
	}
	repeated, err := fileStateToken(moduleKey, fingerprint)
	if err != nil || repeated != *token {
		return errFileControl
	}
	return nil
}

func (c fileControl) value() contract.OrderedObject {
	var mime, expected any
	if c.MIME != nil {
		mime = *c.MIME
	}
	if c.ExpectedState != nil {
		expected = *c.ExpectedState
	}
	fields := contract.OrderedObject{
		{"contentDeleted", c.ContentDeleted}, {"contentHash", c.ContentHash},
		{"expectedRevision", c.ExpectedRevision}, {"expectedState", expected},
		{"fileExtension", c.Extension}, {"fileId", c.FileID}, {"mime", mime},
		{"moduleKey", c.ModuleKey}, {"objectId", c.ObjectID}, {"path", c.RelativePath},
		{"requestId", c.RequestID}, {"size", c.Size}, {"versionId", c.VersionID},
	}
	if c.RelativePath == "" {
		fields = append(fields[:9], fields[10:]...)
	}
	return fields
}

func (c fileControl) digest() (string, error) {
	if err := c.validate(); err != nil {
		return "", err
	}
	return canonicalHash(c.value())
}

func sameFileControl(a, b *fileControl) bool {
	if a == nil || b == nil {
		return a == nil && b == nil
	}
	first, err := a.digest()
	if err != nil {
		return false
	}
	second, err := b.digest()
	return err == nil && first == second
}
