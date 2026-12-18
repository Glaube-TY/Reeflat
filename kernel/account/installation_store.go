package account

import (
	"context"
	"crypto/rand"
	"encoding/base64"
	"errors"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"unicode"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
)

const installationKeyFile = "account-installation.key"
const installationKeyScope = "reeflat-account-installation"

var publishInstallationKey = (*os.Root).Link

func LoadInstallation(ctx context.Context, directory, displayName, platformName string, protector platform.SecretProtector) (Installation, error) {
	if !filepath.IsAbs(directory) || protector == nil {
		return Installation{}, ErrUnavailable
	}
	directoryInfo, err := os.Lstat(directory)
	if err != nil || !directoryInfo.IsDir() || directoryInfo.Mode()&os.ModeSymlink != 0 {
		return Installation{}, ErrUnavailable
	}
	root, err := os.OpenRoot(directory)
	if err != nil {
		return Installation{}, ErrUnavailable
	}
	defer root.Close()
	key, err := readInstallationKey(ctx, root, protector)
	if errors.Is(err, fs.ErrNotExist) {
		key, err = createInstallationKey(ctx, root, protector)
	}
	if err != nil {
		return Installation{}, ErrUnavailable
	}
	defer clear(key)
	displayName = strings.TrimSpace(displayName)
	if displayName == "" || len(displayName) > 128 || !utf8.ValidString(displayName) || strings.ContainsFunc(displayName, unicode.IsControl) {
		displayName = "Reeflat " + platformName
	}
	return Installation{
		directory:   directory,
		protector:   protector,
		Key:         base64.RawURLEncoding.EncodeToString(key),
		DisplayName: displayName,
		Platform:    platformName,
	}, nil
}

func (c *Client) BindHubWorkspace(accountID, deviceID string) error {
	directory := c.workspaceDirectory.Load()
	if directory == nil || !contract.IsID(accountID) || !contract.IsID(deviceID) {
		return ErrUnavailable
	}
	root, err := os.OpenRoot(*directory)
	if err != nil {
		return err
	}
	defer root.Close()
	name := "account-hub-workspace-" + accountID
	current, err := root.ReadFile(name)
	if errors.Is(err, fs.ErrNotExist) {
		stage := ".account-hub-workspace-" + rand.Text()
		file, openErr := root.OpenFile(stage, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600)
		if openErr != nil {
			return openErr
		}
		defer root.Remove(stage)
		_, writeErr := file.WriteString(deviceID)
		if err = errors.Join(writeErr, file.Sync(), file.Close()); err != nil {
			return err
		}
		if err = publishInstallationKey(root, stage, name); err != nil && !errors.Is(err, fs.ErrExist) {
			return err
		}
		current, err = root.ReadFile(name)
	}
	if err != nil {
		return err
	}
	if string(current) != deviceID {
		return ErrConflict
	}
	return nil
}

func readInstallationKey(ctx context.Context, root *os.Root, protector platform.SecretProtector) ([]byte, error) {
	entry, err := root.Lstat(installationKeyFile)
	if err != nil {
		return nil, err
	}
	if !entry.Mode().IsRegular() || entry.Size() < 1 || entry.Size() > 65536 ||
		(runtime.GOOS != "windows" && entry.Mode().Perm()&0077 != 0) {
		return nil, ErrUnavailable
	}
	file, err := root.Open(installationKeyFile)
	if err != nil {
		return nil, err
	}
	defer file.Close()
	actual, err := file.Stat()
	if err != nil || !os.SameFile(entry, actual) {
		return nil, ErrUnavailable
	}
	sealed, err := io.ReadAll(io.LimitReader(file, 65537))
	if err != nil || int64(len(sealed)) != entry.Size() {
		return nil, ErrUnavailable
	}
	key, err := protector.Unprotect(ctx, sealed, installationKeyScope)
	if err != nil || len(key) != 32 {
		clear(key)
		return nil, ErrUnavailable
	}
	return key, nil
}

func createInstallationKey(ctx context.Context, root *os.Root, protector platform.SecretProtector) ([]byte, error) {
	var key [32]byte
	defer clear(key[:])
	if _, err := rand.Read(key[:]); err != nil {
		return nil, err
	}
	sealed, err := protector.Protect(ctx, key[:], installationKeyScope)
	if err != nil {
		return nil, err
	}
	pendingName := ".account-installation-" + rand.Text()
	pending, err := root.OpenFile(pendingName, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600)
	if err != nil {
		return nil, err
	}
	defer root.Remove(pendingName)
	_, writeErr := pending.Write(sealed)
	if err := errors.Join(writeErr, pending.Sync(), pending.Close()); err != nil {
		return nil, err
	}
	if err := publishInstallationKey(root, pendingName, installationKeyFile); err != nil && !errors.Is(err, fs.ErrExist) {
		return nil, err
	}
	return readInstallationKey(ctx, root, protector)
}
