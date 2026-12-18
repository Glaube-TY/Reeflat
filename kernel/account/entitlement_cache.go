package account

import (
	"bytes"
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"io/fs"
	"os"

	"github.com/Glaube-TY/Reeflat/kernel/platform"
)

type entitlementCacheFile struct {
	dir, name, scope string
	protector        platform.SecretProtector
}

func newEntitlementCacheFile(dir, issuer, installation string, p platform.SecretProtector) *entitlementCacheFile {
	hash := sha256.Sum256([]byte(issuer))
	name := "account-entitlement-" + hex.EncodeToString(hash[:16])
	scopeHash := sha256.Sum256([]byte(installation))
	return &entitlementCacheFile{dir, name, name + ":" + hex.EncodeToString(scopeHash[:16]), p}
}

const maxEntitlementCache = 512 * 1024

func (disk *entitlementCacheFile) read(ctx context.Context) (entitlementKeyCache, error) {
	root, err := os.OpenRoot(disk.dir)
	if err != nil {
		return entitlementKeyCache{}, err
	}
	defer root.Close()
	return disk.readRoot(ctx, root)
}

func (disk *entitlementCacheFile) readRoot(ctx context.Context, root *os.Root) (entitlementKeyCache, error) {
	var cache entitlementKeyCache
	info, err := root.Lstat(disk.name)
	if errors.Is(err, fs.ErrNotExist) {
		return cache, nil
	}
	if err != nil || !info.Mode().IsRegular() || info.Size() < 1 || info.Size() > maxEntitlementCache {
		return cache, ErrProtocol
	}
	f, err := root.Open(disk.name)
	if err != nil {
		return cache, err
	}
	defer f.Close()
	actual, err := f.Stat()
	if err != nil || !os.SameFile(info, actual) {
		return cache, ErrProtocol
	}
	sealed, err := io.ReadAll(io.LimitReader(f, maxEntitlementCache+1))
	if err != nil || int64(len(sealed)) != info.Size() {
		return cache, ErrProtocol
	}
	raw, err := disk.protector.Unprotect(ctx, sealed, disk.scope)
	defer clear(raw)
	if err != nil || len(raw) > maxEntitlementCache || json.Unmarshal(raw, &cache) != nil || len(cache.Seen) > maxSeenEntitlementKeys || !cache.Ring.valid() {
		return entitlementKeyCache{}, ErrProtocol
	}
	canonical, err := json.Marshal(cache)
	if err != nil || !bytes.Equal(raw, canonical) {
		return entitlementKeyCache{}, ErrProtocol
	}
	for _, key := range cache.Ring.Keys {
		if cache.Seen[key.KeyID] != key {
			return entitlementKeyCache{}, ErrProtocol
		}
	}
	return cache, nil
}

func (disk *entitlementCacheFile) merge(ctx context.Context, previous entitlementKeyCache, ring entitlementKeyset) (entitlementKeyCache, error) {
	root, err := os.OpenRoot(disk.dir)
	if err != nil {
		return previous, err
	}
	defer root.Close()
	lock, err := root.OpenFile(disk.name+".lock", os.O_CREATE|os.O_RDWR, 0600)
	if err != nil {
		return previous, err
	}
	defer lock.Close()
	info, err := lock.Stat()
	if err != nil || !info.Mode().IsRegular() {
		return previous, ErrProtocol
	}
	named, err := root.Lstat(disk.name + ".lock")
	if err != nil || !named.Mode().IsRegular() || !os.SameFile(info, named) {
		return previous, ErrProtocol
	}
	if err := lockEntitlementCache(lock); err != nil {
		return previous, err
	}
	saved, err := disk.readRoot(ctx, root)
	if err != nil {
		return previous, err
	}
	if previous.Ring.MinGeneration > saved.Ring.MinGeneration {
		return previous, ErrProtocol
	}
	for id, key := range previous.Seen {
		known, ok := saved.Seen[id]
		if !ok || known.PublicKey != key.PublicKey || known.Generation != key.Generation || key.Status == "revoked" && known.Status != "revoked" {
			return previous, ErrProtocol
		}
	}
	next, err := updateEntitlementCache(saved, ring)
	if err != nil {
		return previous, err
	}
	raw, err := json.Marshal(next)
	if err != nil || len(raw) > maxEntitlementCache {
		return previous, ErrProtocol
	}
	defer clear(raw)
	old, err := json.Marshal(saved)
	if err != nil {
		return previous, err
	}
	if bytes.Equal(raw, old) {
		return next, nil
	}
	sealed, err := disk.protector.Protect(ctx, raw, disk.scope)
	if err != nil || len(sealed) > maxEntitlementCache {
		return previous, ErrUnavailable
	}
	stage := "." + disk.name + "-" + rand.Text()
	f, err := root.OpenFile(stage, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600)
	if err != nil {
		return previous, err
	}
	defer root.Remove(stage)
	_, writeErr := f.Write(sealed)
	if err = errors.Join(writeErr, f.Sync(), f.Close()); err != nil {
		return previous, err
	}
	if err = root.Rename(stage, disk.name); err != nil {
		return previous, err
	}
	return next, nil
}
