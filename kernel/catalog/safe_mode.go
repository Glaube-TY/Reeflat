package catalog

import (
	"context"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"sync"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

const launchStability = 8 * time.Second
const heartbeatGap = 6 * time.Second
const launchTimeout = 45 * time.Second

type activationMark struct {
	Attempt string `json:"attempt"`
	Key     string `json:"key,omitempty"`
	Digest  string `json:"digest,omitempty"`
	Stage   string `json:"stage"`
}

type launchRecord struct {
	Instance   string          `json:"instance"`
	Startup    bool            `json:"startup"`
	Activation *activationMark `json:"activation,omitempty"`
	Suspect    *activationMark `json:"suspect,omitempty"`
	Failures   int             `json:"failures"`
	Manual     bool            `json:"manual,omitempty"`
	Automatic  bool            `json:"automatic,omitempty"`
	Background bool            `json:"background,omitempty"`
	Network    bool            `json:"network,omitempty"`
	TimedOut   bool            `json:"timedOut,omitempty"`
}

type launchSafety struct {
	mu          sync.Mutex
	transition  sync.Mutex
	path        string
	record      launchRecord
	stableSince time.Time
	lastPulse   time.Time
	deadline    time.Time
	watchdog    *time.Timer
	inFlight    int
	mounted     bool
	forced      bool
	closed      bool
	writeError  error
}

type launchContextKey struct{}

func launchSafetyFrom(ctx context.Context) *launchSafety {
	safety, _ := ctx.Value(launchContextKey{}).(*launchSafety)
	return safety
}

func WithLaunchSafety(ctx context.Context, directory string, root *storage.Root, forceSafeMode bool) context.Context {
	key := platform.Backend(ctx) + "\x00" + root.SpaceID() + "\x00" + root.DeviceID() + "\x00" + root.Path()
	path := filepath.Join(directory, fmt.Sprintf(".reeflat-startup-%x.json", sha256.Sum256([]byte(key))))
	safety := beginLaunch(path)
	marker := filepath.Join(directory, ".reeflat-safe-mode")
	_, markerErr := os.Lstat(marker)
	safety.mu.Lock()
	safety.forced = forceSafeMode && platform.Backend(ctx) == "docker"
	safety.record.Manual = forceSafeMode || !errors.Is(markerErr, os.ErrNotExist)
	if safety.record.Manual || safety.record.Automatic {
		if errors.Is(markerErr, os.ErrNotExist) {
			file, err := os.OpenFile(marker, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600)
			if err == nil {
				err = errors.Join(file.Sync(), file.Close())
			}
			if err != nil && !errors.Is(err, os.ErrExist) {
				safety.writeError = err
			}
		}
		if safety.writeError == nil {
			safety.save()
		}
	}
	safety.mu.Unlock()
	return context.WithValue(ctx, launchContextKey{}, safety)
}

func beginLaunch(path string) *launchSafety {
	s := &launchSafety{path: path}
	record := &s.record
	if err := s.read(); err != nil {
		*record = launchRecord{Automatic: true}
		s.writeError = err
	}
	record.Automatic = s.writeError != nil
	record.Manual = false
	if record.Background || record.Network {
		record.Failures = 0
	} else if record.Startup || record.Activation != nil {
		record.Failures = min(2, record.Failures+1)
		if mark := record.Activation; mark != nil && mark.Key != "" && !slices.Contains(builtinKeys, mark.Key) {
			record.Suspect = mark
		}
	}
	record.Automatic = record.Automatic || record.Failures >= 2
	instance, err := contract.NewID()
	if err != nil {
		s.writeError = err
		record.Automatic = true
		return s
	}
	record.Network = false
	record.Instance = instance
	record.Background = false
	record.Startup = true
	record.Activation = nil
	record.TimedOut = false
	if s.writeError == nil {
		s.save()
		if s.writeError != nil {
			record.Automatic = true
		}
	}
	s.watch()
	return s
}

func (s *launchSafety) read() error {
	info, err := os.Lstat(s.path)
	if errors.Is(err, os.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	if !info.Mode().IsRegular() || info.Size() > 8192 {
		return storage.ErrUnsafePath
	}
	file, err := os.Open(s.path)
	if err != nil {
		return err
	}
	source, err := io.ReadAll(io.LimitReader(file, 8193))
	if err = errors.Join(err, file.Close()); err != nil {
		return err
	}
	if len(source) > 8192 || contract.Decode(source, &s.record) != nil || !contract.IsID(s.record.Instance) || s.record.Failures < 0 || s.record.Failures > 2 {
		return storage.ErrIncompatible
	}
	return nil
}

func (s *launchSafety) save() {
	if s.closed {
		return
	}
	s.writeError = s.persist()
}

func (h *Host) activationWritable() bool {
	if h.safety == nil {
		return true
	}
	h.safety.mu.Lock()
	defer h.safety.mu.Unlock()
	return h.safety.writeError == nil && !h.safety.closed
}

func (s *launchSafety) persist() error {
	source, err := json.Marshal(s.record)
	if err != nil {
		return err
	}
	parent := filepath.Dir(s.path)
	entry, err := os.Lstat(parent)
	if err != nil || !entry.IsDir() || entry.Mode()&os.ModeSymlink != 0 {
		return errors.Join(storage.ErrUnsafePath, err)
	}
	dir, err := os.OpenRoot(parent)
	if err != nil {
		return err
	}
	defer dir.Close()
	name := filepath.Base(s.path)
	if info, err := dir.Lstat(name); err == nil {
		if !info.Mode().IsRegular() {
			return storage.ErrUnsafePath
		}
	} else if !errors.Is(err, os.ErrNotExist) {
		return err
	}
	stage := name + "." + s.record.Instance
	file, err := dir.OpenFile(stage, os.O_CREATE|os.O_WRONLY|os.O_EXCL, 0600)
	if err != nil {
		return err
	}
	defer dir.Remove(stage)
	_, err = file.Write(source)
	if err = errors.Join(err, file.Sync(), file.Close()); err != nil {
		return err
	}
	for retry := 0; ; retry++ {
		err = dir.Rename(stage, name)
		if err == nil {
			break
		}
		if runtime.GOOS != "windows" || retry >= 8 {
			return err
		}
		time.Sleep(time.Millisecond << retry)
	}
	if runtime.GOOS == "windows" {
		return nil
	}
	folder, err := dir.Open(".")
	if err != nil {
		return err
	}
	return errors.Join(folder.Sync(), folder.Close())
}

func (s *launchSafety) watch() {
	s.stableSince = time.Time{}
	s.lastPulse = time.Time{}
	if s.watchdog != nil {
		s.watchdog.Stop()
	}
	if s.closed || s.record.Network || s.record.Background || !s.record.Startup && s.record.Activation == nil {
		s.deadline = time.Time{}
		return
	}
	s.deadline = time.Now().Add(launchTimeout)
	s.watchdog = time.AfterFunc(launchTimeout, func() {
		s.mu.Lock()
		defer s.mu.Unlock()
		if !s.closed && !s.deadline.IsZero() && !time.Now().Before(s.deadline) {
			s.record.TimedOut = true
			s.save()
		}
	})
}

func (h *Host) SafeMode() bool {
	if h.safety == nil {
		return false
	}
	h.safety.mu.Lock()
	defer h.safety.mu.Unlock()
	return h.safety.record.Manual || h.safety.record.Automatic
}

func (h *Host) AutoActivationSuppressed(key, digest string) bool {
	s := h.safety
	if s == nil {
		return false
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	mark := s.record.Suspect
	return mark != nil && mark.Key == key && mark.Digest == digest
}

func (h *Host) TrackActivation(key, digest, stage string) func() {
	s := h.safety
	if s == nil {
		return func() {}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.closed || s.record.Manual || s.record.Automatic {
		return func() {}
	}
	attempt, err := contract.NewID()
	if err != nil {
		s.writeError = err
		return func() {}
	}
	s.inFlight++
	mark := &activationMark{Attempt: attempt, Key: key, Digest: digest, Stage: stage}
	s.record.Activation = mark
	s.save()
	s.watch()
	return func() {
		s.mu.Lock()
		defer s.mu.Unlock()
		s.inFlight--
		if !s.closed && s.record.Activation == mark {
			s.record.Activation = &activationMark{Attempt: mark.Attempt, Stage: "restore"}
			s.save()
			s.watch()
		}
	}
}

func (s *launchSafety) pulse(now time.Time) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.closed || !s.mounted || s.inFlight > 0 || s.record.Background || !s.record.Startup && s.record.Activation == nil {
		return
	}
	if s.lastPulse.IsZero() || now.Sub(s.lastPulse) > heartbeatGap {
		s.stableSince = now
	}
	s.lastPulse = now
	if now.Sub(s.stableSince) >= launchStability {
		s.clearRun()
	}
}

func (s *launchSafety) clearRun() {
	s.record.Startup = false
	s.record.Activation = nil
	s.record.Background = false
	s.record.TimedOut = false
	s.record.Failures = 0
	s.watch()
	s.save()
}

func (h *Host) SetLaunchBackground(background bool) {
	s := h.safety
	if s == nil {
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.closed || s.record.Background == background {
		return
	}
	s.record.Background = background
	s.watch()
	if s.record.Startup || s.record.Activation != nil {
		s.save()
	}
}

func (h *Host) FinishLaunch(clean bool) {
	s := h.safety
	if s == nil {
		return
	}
	h.startup.drain()
	s.transition.Lock()
	defer s.transition.Unlock()
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.closed {
		return
	}
	if clean && (s.record.Startup || s.record.Activation != nil) {
		s.clearRun()
	}
	s.closed = true
	s.watch()
}
