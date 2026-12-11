package s3relay

import (
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/hkdf"
	"crypto/pbkdf2"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"strings"
)

const (
	KeyBytes         = 32
	objectVersion    = 1
	clearObjectLimit = 64 << 20
	frameBytes       = 256 << 10
)

var ErrUnlock = errors.New("relay_key_unlock_failed")

type kind string

const (
	blobKind       kind = "blob"
	batchKind      kind = "batch"
	checkpointKind kind = "checkpoint"
	memberKind     kind = "member"
	headKind       kind = "head"
)

type Keys struct {
	context []byte
	nameKey []byte
	ciphers map[kind]cipher.AEAD
}

func GenerateKey() []byte {
	master := make([]byte, KeyBytes)
	rand.Read(master)
	return master
}

func RecoveryKey(master []byte) string {
	return "RF1-" + base64.RawURLEncoding.EncodeToString(master)
}

func ReadRecoveryKey(recovery string) ([]byte, error) {
	encoded, ok := strings.CutPrefix(strings.TrimSpace(recovery), "RF1-")
	if !ok || len(encoded) != base64.RawURLEncoding.EncodedLen(KeyBytes) {
		return nil, ErrUnlock
	}
	master, err := base64.RawURLEncoding.Strict().DecodeString(encoded)
	if err != nil || len(master) != KeyBytes {
		return nil, ErrUnlock
	}
	return master, nil
}

func keyContext(space, epoch string) []byte {
	scope, _ := json.Marshal([]string{"reeflat-s3-e2ee-v1", space, epoch})
	return scope
}

func NewKeys(master []byte, space, epoch string) (*Keys, error) {
	if len(master) != KeyBytes || space == "" || epoch == "" || epoch == space {
		return nil, ErrUnlock
	}
	scope := keyContext(space, epoch)
	nameKey, err := hkdf.Key(sha256.New, master, scope, "object-names", KeyBytes)
	if err != nil {
		return nil, err
	}
	keys := &Keys{context: scope, nameKey: nameKey, ciphers: map[kind]cipher.AEAD{}}
	for _, purpose := range []kind{blobKind, batchKind, checkpointKind, memberKind, headKind} {
		key, err := hkdf.Key(sha256.New, master, scope, string(purpose), KeyBytes)
		if err != nil {
			return nil, err
		}
		aead, err := newCipher(key)
		clear(key)
		if err != nil {
			return nil, err
		}
		keys.ciphers[purpose] = aead
	}
	return keys, nil
}

func newCipher(key []byte) (cipher.AEAD, error) {
	block, err := aes.NewCipher(key)
	if err != nil {
		return nil, err
	}
	return cipher.NewGCMWithRandomNonce(block)
}

func (keys *Keys) opaqueDigest(label string, digest [sha256.Size]byte) string {
	message := digest[:]
	if label != "" {
		message = append([]byte(label+"\x00"), message...)
	}
	return hex.EncodeToString(hmac256(keys.nameKey, message))
}

func (keys *Keys) blobKey(digest string) string {
	var decoded [sha256.Size]byte
	hex.Decode(decoded[:], []byte(digest))
	return "blobs/" + keys.opaqueDigest("", decoded)
}

func WrapKey(master []byte, password, space, epoch string) ([]byte, error) {
	if len(password) < 8 || len(master) != KeyBytes {
		return nil, ErrUnlock
	}
	salt := make([]byte, 16)
	rand.Read(salt)
	aead, err := passwordCipher(password, salt)
	if err != nil {
		return nil, err
	}
	return aead.Seal(salt, nil, master, keyContext(space, epoch)), nil
}

func UnwrapKey(wrapped []byte, password, space, epoch string) ([]byte, error) {
	if len(wrapped) != 16+KeyBytes+12+16 || len(password) < 8 {
		return nil, ErrUnlock
	}
	aead, err := passwordCipher(password, wrapped[:16])
	if err != nil {
		return nil, err
	}
	master, err := aead.Open(nil, nil, wrapped[16:], keyContext(space, epoch))
	if err != nil {
		return nil, ErrUnlock
	}
	return master, nil
}

func passwordCipher(password string, salt []byte) (cipher.AEAD, error) {
	if len(password) > 1024 {
		return nil, ErrUnlock
	}
	key, err := pbkdf2.Key(sha256.New, password, salt, 600000, KeyBytes)
	if err != nil {
		return nil, ErrUnlock
	}
	defer clear(key)
	return newCipher(key)
}

func (keys *Keys) objectAAD(purpose kind, object string, header []byte) []byte {
	label, _ := json.Marshal([]string{string(purpose), object})
	aad := make([]byte, 0, len(keys.context)+len(label)+len(header)+8)
	aad = append(aad, keys.context...)
	aad = append(aad, label...)
	return append(aad, header...)
}

func objectHeader(size int64) []byte {
	return binary.BigEndian.AppendUint64([]byte{objectVersion}, uint64(size))
}

func (keys *Keys) seal(ctx context.Context, purpose kind, name string, plain io.Reader, output io.Writer, size int64, digest [sha256.Size]byte) error {
	if size < 0 || size > clearObjectLimit {
		return ErrIntegrity
	}
	header := objectHeader(size)
	aad := keys.objectAAD(purpose, name, header)
	aead := keys.ciphers[purpose]
	if _, err := output.Write(header); err != nil {
		return err
	}
	if _, err := output.Write(aead.Seal(nil, nil, digest[:], binary.BigEndian.AppendUint64(aad, 0))); err != nil {
		return err
	}
	clearFrame := make([]byte, min(frameBytes, size))
	buffer := make([]byte, 0, len(clearFrame)+aead.Overhead())
	hash := sha256.New()
	for index := uint64(1); size > 0; index++ {
		if err := ctx.Err(); err != nil {
			return err
		}
		frame := clearFrame[:min(int64(len(clearFrame)), size)]
		if _, err := io.ReadFull(plain, frame); err != nil {
			return errors.Join(ErrIntegrity, err)
		}
		hash.Write(frame)
		ciphertext := aead.Seal(buffer[:0], nil, frame, binary.BigEndian.AppendUint64(aad, index))
		if _, err := output.Write(ciphertext); err != nil {
			return err
		}
		size -= int64(len(frame))
	}
	if !eof(plain) || [sha256.Size]byte(hash.Sum(nil)) != digest {
		return ErrIntegrity
	}
	return ctx.Err()
}

func (keys *Keys) open(ctx context.Context, purpose kind, name string, sealed io.Reader, output io.Writer, limit int64) error {
	var header [9]byte
	if _, err := io.ReadFull(sealed, header[:]); err != nil || header[0] != objectVersion {
		return ErrIntegrity
	}
	size := binary.BigEndian.Uint64(header[1:])
	if size > uint64(limit) || size > clearObjectLimit {
		return ErrIntegrity
	}
	aead := keys.ciphers[purpose]
	aad := keys.objectAAD(purpose, name, header[:])
	buffer := make([]byte, max(sha256.Size, min(frameBytes, int(size)))+aead.Overhead())
	readFrame := func(length int, index uint64) ([]byte, error) {
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		frame := buffer[:length+aead.Overhead()]
		if _, err := io.ReadFull(sealed, frame); err != nil {
			return nil, errors.Join(ErrIntegrity, err)
		}
		opened, err := aead.Open(frame[:0], nil, frame, binary.BigEndian.AppendUint64(aad, index))
		if err != nil {
			return nil, ErrIntegrity
		}
		return opened, nil
	}
	digest, err := readFrame(sha256.Size, 0)
	if err != nil {
		return err
	}
	expected := [sha256.Size]byte(digest)
	hash := sha256.New()
	for index := uint64(1); size > 0; index++ {
		frame, err := readFrame(int(min(frameBytes, size)), index)
		if err != nil {
			return err
		}
		hash.Write(frame)
		if _, err := output.Write(frame); err != nil {
			return err
		}
		size -= uint64(len(frame))
	}
	if !eof(sealed) || [sha256.Size]byte(hash.Sum(nil)) != expected {
		return ErrIntegrity
	}
	return ctx.Err()
}

func eof(source io.Reader) bool {
	var extra [1]byte
	_, err := io.ReadFull(source, extra[:])
	return errors.Is(err, io.EOF)
}
