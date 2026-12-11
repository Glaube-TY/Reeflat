package s3relay

import (
	"bytes"
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"io"
	"os"
	"slices"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
)

const sealedHashHeader = "x-amz-meta-reeflat-sha256"

func CheckWritable(ctx context.Context, client *Client, space, epoch string) error {
	master := GenerateKey()
	defer clear(master)
	keys, err := NewKeys(master, space, epoch)
	if err != nil {
		return err
	}
	name := "checks/" + epoch + ".enc"
	probe := []byte("Reeflat")
	var sealed bytes.Buffer
	if err := keys.seal(ctx, checkpointKind, name, bytes.NewReader(probe), &sealed, int64(len(probe)), sha256.Sum256(probe)); err != nil {
		return err
	}
	source := sealed.Bytes()
	putErr := client.PutObject(ctx, name, bytes.NewReader(source), int64(len(source)), syncpeer.Digest(source))
	cleanup, cancel := context.WithTimeout(context.WithoutCancel(ctx), 5*time.Second)
	defer cancel()
	object, err := client.GetObject(cleanup, name)
	if err != nil {
		return errors.Join(putErr, err)
	}
	body, err := io.ReadAll(io.LimitReader(object, int64(len(source)+1)))
	closeErr := object.Close()
	if err != nil || closeErr != nil || !bytes.Equal(body, source) {
		return errors.Join(putErr, err, closeErr, ErrIntegrity)
	}
	return errors.Join(putErr, client.DeleteObject(cleanup, name, func(key string) bool { return key == name }))
}

type LANFetch func(context.Context, string) (io.ReadCloser, error)

func (relay *Relay) UseLAN(fetch LANFetch, onPublish func(string)) {
	relay.fetchLAN, relay.onPublish = fetch, onPublish
}

func cacheName(name string) string { return "published-" + syncpeer.Digest([]byte(name)) }

func cacheable(purpose kind) bool { return purpose == blobKind || purpose == batchKind }

func (relay *Relay) CachedCiphertext(name string) (io.ReadCloser, error) {
	if !safePath(name) || !(strings.HasPrefix(name, "blobs/") || strings.HasPrefix(name, "writers/") && strings.Contains(name, "/batches/")) {
		return nil, ErrMissing
	}
	return relay.spool.Open(cacheName(name))
}

func (relay *Relay) cacheCiphertext(name, source string) {
	if relay.fetchLAN == nil {
		return
	}
	target := cacheName(name)
	if err := relay.spool.Rename(source, target); err != nil {
		return
	}
	root, err := relay.spool.Open(".")
	if err != nil {
		return
	}
	defer root.Close()
	entries, err := root.ReadDir(-1)
	if err != nil {
		return
	}
	slices.SortFunc(entries, func(one, two os.DirEntry) int {
		a, aErr := one.Info()
		b, bErr := two.Info()
		if aErr != nil || bErr != nil {
			return strings.Compare(one.Name(), two.Name())
		}
		return b.ModTime().Compare(a.ModTime())
	})
	var count int
	var size int64
	for _, entry := range entries {
		if len(entry.Name()) != len("published-")+64 || !strings.HasPrefix(entry.Name(), "published-") {
			continue
		}
		info, err := entry.Info()
		if err != nil || !info.Mode().IsRegular() {
			continue
		}
		count++
		size += info.Size()
		if count > 128 || size > 128<<20 {
			_ = relay.spool.Remove(entry.Name())
		}
	}
}

func (relay *Relay) cachedRead(ctx context.Context, purpose kind, name string, output io.Writer, limit int64) (bool, error) {
	size, digest, err := relay.client.head(ctx, name)
	if err != nil || size <= 0 || size > MaxObjectBytes || len(digest) != 64 || !token(digest, 64, "0123456789abcdef") {
		return false, err
	}
	if body, err := relay.readLocalCiphertext(name, size, digest); err == nil {
		defer body.Close()
		return true, relay.keys.open(ctx, purpose, name, body, output, limit)
	}
	source, err := relay.fetchLAN(ctx, name)
	if err != nil {
		return false, nil
	}
	defer source.Close()
	stage := "fetch-" + rand.Text()
	file, err := relay.spool.OpenFile(stage, os.O_CREATE|os.O_EXCL|os.O_RDWR, 0600)
	if err != nil {
		return false, nil
	}
	defer relay.spool.Remove(stage)
	defer file.Close()
	hash := sha256.New()
	count, err := io.Copy(io.MultiWriter(file, hash), io.LimitReader(source, size+1))
	if err != nil || count != size || hex.EncodeToString(hash.Sum(nil)) != digest {
		return false, nil
	}
	if _, err := file.Seek(0, io.SeekStart); err != nil {
		return false, nil
	}
	if err := relay.keys.open(ctx, purpose, name, file, io.Discard, limit); err != nil {
		return false, nil
	}
	if _, err := file.Seek(0, io.SeekStart); err != nil {
		return false, nil
	}
	if err := relay.keys.open(ctx, purpose, name, file, output, limit); err != nil {
		return true, err
	}
	if err := file.Close(); err == nil {
		relay.cacheCiphertext(name, stage)
	}
	return true, nil
}

func (relay *Relay) readLocalCiphertext(name string, size int64, digest string) (*os.File, error) {
	file, err := relay.spool.Open(cacheName(name))
	if err != nil {
		return nil, err
	}
	hash := sha256.New()
	count, err := io.Copy(hash, io.LimitReader(file, size+1))
	if err != nil || count != size || hex.EncodeToString(hash.Sum(nil)) != digest {
		file.Close()
		return nil, ErrIntegrity
	}
	_, err = file.Seek(0, io.SeekStart)
	if err != nil {
		file.Close()
		return nil, err
	}
	return file, nil
}

func (relay *Relay) openAndCache(ctx context.Context, purpose kind, name string, body io.Reader, output io.Writer, limit int64) error {
	stage := "fetch-" + rand.Text()
	file, err := relay.spool.OpenFile(stage, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600)
	if err != nil {
		return relay.keys.open(ctx, purpose, name, body, output, limit)
	}
	defer relay.spool.Remove(stage)
	reader := io.TeeReader(body, file)
	err = relay.keys.open(ctx, purpose, name, reader, output, limit)
	closeErr := file.Close()
	if err == nil && closeErr == nil {
		relay.cacheCiphertext(name, stage)
	}
	return err
}
