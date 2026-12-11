package platform

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/http"
	"net/http/httptrace"
	"net/url"
	"regexp"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

const GitHubRelease = "https://github.com/Glaube-TY/Reeflat/releases"
const MirrorRelease = "https://dl.reeflat.cn"
const MaxUpdateSize = 256 << 20
const previewCheckBudget = 7 * time.Second

var ErrUpdateConnection = errors.New("update_connection_unavailable")

var previewSources = []struct {
	name string
	feed string
}{
	{"r2", MirrorRelease + "/updates/preview/latest.json"},
	{"github", GitHubRelease + "/download/preview/latest.json"},
}

var releaseVersion = regexp.MustCompile(`^(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})$`)
var releaseCommit = regexp.MustCompile(`^[0-9a-f]{40}$`)
var releaseDigest = regexp.MustCompile(`^[0-9a-f]{64}$`)

type NetworkDiagnostic struct {
	Purpose   string `json:"purpose"`
	Source    string `json:"source"`
	Route     string `json:"route"`
	Stage     string `json:"stage"`
	ElapsedMS int64  `json:"elapsedMs"`
}

type PreviewResult struct {
	Manifest   json.RawMessage   `json:"manifest,omitempty"`
	Diagnostic NetworkDiagnostic `json:"diagnostic"`
}

type previewArtifact struct {
	URL    string `json:"url"`
	Size   int64  `json:"size"`
	SHA256 string `json:"sha256"`
}

func validPreviewArtifact(value previewArtifact, expected string) bool {
	return value.URL == expected && value.Size > 0 && value.Size <= MaxUpdateSize && releaseDigest.MatchString(value.SHA256)
}

func CompareReleaseVersions(left, right string) (int, bool) {
	if !releaseVersion.MatchString(left) || !releaseVersion.MatchString(right) {
		return 0, false
	}
	leftParts := releaseVersion.FindStringSubmatch(left)[1:]
	rightParts := releaseVersion.FindStringSubmatch(right)[1:]
	for index, leftPart := range leftParts {
		first, _ := strconv.Atoi(leftPart)
		second, _ := strconv.Atoi(rightParts[index])
		if first < second {
			return -1, true
		}
		if first > second {
			return 1, true
		}
	}
	return 0, true
}

func PreviewAsset(source, version, platform string) string {
	if !releaseVersion.MatchString(version) {
		return ""
	}
	var name string
	switch platform {
	case "windows":
		name = "Reeflat_" + version + "_x64-setup.exe"
	case "android":
		name = "Reeflat_" + version + "_arm64-v8a.apk"
	default:
		return ""
	}
	switch source {
	case "r2":
		return MirrorRelease + "/releases/v" + version + "/" + name
	case "github":
		return GitHubRelease + "/download/v" + version + "/" + name
	}
	return ""
}

func approvedPreviewAsset(raw string) bool {
	address, err := url.Parse(raw)
	if err != nil || address.Scheme != "https" || address.Hostname() == "" || address.User != nil ||
		address.Port() != "" || address.RawQuery != "" || address.Fragment != "" {
		return false
	}
	for _, segment := range strings.Split(address.Path, "/") {
		version, versioned := strings.CutPrefix(segment, "v")
		if !versioned {
			continue
		}
		for _, source := range previewSources {
			for _, target := range []string{"windows", "android"} {
				if raw == PreviewAsset(source.name, version, target) {
					return true
				}
			}
		}
	}
	return false
}

func validatePreview(body []byte, current string) (string, error) {
	var preview struct {
		Version   string `json:"version"`
		Platforms map[string]struct {
			URL       string `json:"url"`
			Signature string `json:"signature"`
		} `json:"platforms"`
		Reeflat struct {
			Schema  int              `json:"schema"`
			Channel string           `json:"channel"`
			Commit  string           `json:"commit"`
			Windows *previewArtifact `json:"windowsSetup"`
			Android struct {
				previewArtifact
				PackageID   string `json:"packageId"`
				VersionCode int64  `json:"versionCode"`
				ABI         string `json:"abi"`
				MinSDK      int    `json:"minSdk"`
			} `json:"android"`
		} `json:"reeflat"`
	}
	if err := json.Unmarshal(body, &preview); err != nil {
		return "", ErrInvalid
	}
	comparison, valid := CompareReleaseVersions(preview.Version, current)
	if !valid || preview.Reeflat.Schema != 1 || preview.Reeflat.Channel != "preview" || !releaseCommit.MatchString(preview.Reeflat.Commit) {
		return "", ErrInvalid
	}
	windows := preview.Platforms["windows-x86_64"]
	android := preview.Reeflat.Android
	if windows.URL != PreviewAsset("github", preview.Version, "windows") || len(windows.Signature) == 0 ||
		!validPreviewArtifact(android.previewArtifact, PreviewAsset("github", preview.Version, "android")) ||
		android.PackageID != "app.reeflat.mobile" || android.VersionCode <= 0 || android.VersionCode > 2100000000 ||
		android.ABI != "arm64-v8a" || android.MinSDK < 24 {
		return "", ErrInvalid
	}
	if preview.Reeflat.Windows != nil {
		if !validPreviewArtifact(*preview.Reeflat.Windows, windows.URL) {
			return "", ErrInvalid
		}
	} else if comparison > 0 {
		return "", ErrInvalid
	}
	return preview.Version, nil
}

func previewRedirect(source string, target *url.URL, hops int) bool {
	return source == "github" && hops < 4 && target.Scheme == "https" && target.Host == "release-assets.githubusercontent.com" &&
		target.User == nil && target.Fragment == ""
}

func previewHTTPTerminal(status int) bool {
	return status != http.StatusNotFound && status != http.StatusGone && status < http.StatusInternalServerError
}

type previewAttempt struct {
	body       []byte
	route      Route
	source     string
	stage      string
	connect    bool
	unknownDNS bool
	terminal   bool
}

func (router *NetworkRouter) previewAttempt(ctx context.Context, source, address string, route Route) previewAttempt {
	result := previewAttempt{source: source, route: route}
	var connected atomic.Bool
	var connection sync.Mutex
	var timer *time.Timer
	attempt, cancel := context.WithCancelCause(ctx)
	stopConnect := func() {
		connection.Lock()
		defer connection.Unlock()
		if timer != nil {
			timer.Stop()
			timer = nil
		}
	}
	defer cancel(nil)
	defer stopConnect()
	trace := &httptrace.ClientTrace{
		GetConn: func(string) {
			connection.Lock()
			defer connection.Unlock()
			connected.Store(false)
			if timer != nil {
				timer.Stop()
			}
			var deadline *time.Timer
			deadline = time.AfterFunc(ConnectBudget, func() {
				connection.Lock()
				defer connection.Unlock()
				if timer == deadline && !connected.Load() {
					cancel(context.DeadlineExceeded)
				}
			})
			timer = deadline
		},
		GotConn: func(httptrace.GotConnInfo) {
			connected.Store(true)
			stopConnect()
		},
	}
	request, err := http.NewRequestWithContext(httptrace.WithClientTrace(attempt, trace), http.MethodGet, address, nil)
	if err != nil {
		result.stage, result.terminal = "trust", true
		return result
	}
	request.Header.Set("Accept", "application/json")
	client := &http.Client{Transport: router.Transport(route), CheckRedirect: func(next *http.Request, visited []*http.Request) error {
		if !previewRedirect(source, next.URL, len(visited)) {
			return ErrInvalid
		}
		return nil
	}}
	response, err := client.Do(request)
	if err != nil {
		result.stage = "response"
		var dns *net.DNSError
		var status proxyHTTPStatus
		if errors.Is(err, ErrProxyAuthentication) {
			result.stage, result.terminal = "proxy-auth", true
		} else if errors.As(err, &status) {
			result.stage, result.terminal = "http", previewHTTPTerminal(int(status))
		} else if errors.Is(err, ErrInvalid) {
			result.stage, result.terminal = "trust", true
		} else if !connected.Load() && (ConnectionFailure(err) || errors.Is(context.Cause(attempt), context.DeadlineExceeded)) {
			result.stage, result.connect = "connect", true
			result.unknownDNS = errors.As(err, &dns) && dns.IsNotFound
		} else if !connected.Load() && !errors.Is(err, context.Canceled) {
			result.stage, result.terminal = "trust", true
		}
		return result
	}
	defer response.Body.Close()
	if response.StatusCode != http.StatusOK {
		result.stage = "http"
		result.terminal = previewHTTPTerminal(response.StatusCode)
		return result
	}
	result.body, err = io.ReadAll(io.LimitReader(response.Body, 64*1024+1))
	if err != nil {
		result.body, result.stage = nil, "response"
	} else if len(result.body) > 64*1024 || len(result.body) == 0 {
		result.body, result.stage, result.terminal = nil, "manifest", true
	}
	return result
}

func (router *NetworkRouter) CheckPreview(parent context.Context, mode, current string) PreviewResult {
	started := time.Now()
	ctx, cancel := context.WithTimeout(parent, previewCheckBudget)
	defer cancel()
	result := PreviewResult{Diagnostic: NetworkDiagnostic{Purpose: "update"}}
	var selected previewAttempt
	var version string
	var queued []int
	accept := func(attempt previewAttempt) bool {
		result.Diagnostic = NetworkDiagnostic{
			Purpose: "update", Source: attempt.source, Route: attempt.route.Name(),
			Stage: attempt.stage, ElapsedMS: time.Since(started).Milliseconds(),
		}
		if attempt.body == nil {
			return !attempt.terminal || version != "" && attempt.stage == "http"
		}
		candidate, err := validatePreview(attempt.body, current)
		if err != nil {
			result.Diagnostic.Stage = "manifest"
			return false
		}
		if version == "" {
			selected, version = attempt, candidate
		} else {
			ordered, _ := CompareReleaseVersions(candidate, version)
			if ordered == 0 && !bytes.Equal(attempt.body, selected.body) {
				result.Diagnostic.Stage = "conflict"
				return false
			}
			if ordered > 0 {
				selected, version = attempt, candidate
			}
		}
		return true
	}
	for index, source := range previewSources {
		target, _ := url.Parse(source.feed)
		key := router.Key(target, "update")
		if mode == "auto" && router.DirectFailed(key) {
			queued = append(queued, index)
			continue
		}
		budget := previewCheckBudget
		if index == 0 {
			budget /= 2
		}
		attemptContext, stop := context.WithTimeout(ctx, budget)
		attempt := router.previewAttempt(attemptContext, source.name, source.feed, Route{})
		stop()
		if !accept(attempt) {
			return result
		}
		if attempt.body != nil {
			router.Remember(key, Route{})
		} else if mode == "auto" && attempt.connect {
			router.RememberFailure(key)
			if attempt.unknownDNS {
				queued = append(queued, index)
			} else {
				queued = append([]int{index}, queued...)
			}
		}
	}
	if version == "" && mode == "auto" {
		if len(queued) == 2 {
			first, _ := url.Parse(previewSources[queued[0]].feed)
			if remembered, ok := router.Known(router.Key(first, "update")); !ok || remembered.Proxy == nil {
				second, _ := url.Parse(previewSources[queued[1]].feed)
				if remembered, ok := router.Known(router.Key(second, "update")); ok && remembered.Proxy != nil {
					queued[0], queued[1] = queued[1], queued[0]
				}
			}
		}
		for _, index := range queued {
			source := previewSources[index]
			budget := previewCheckBudget
			if source.name == "r2" && len(queued) > 1 {
				budget = 3 * time.Second
			}
			attemptContext, stop := context.WithTimeout(ctx, budget)
			target, _ := url.Parse(source.feed)
			key := router.Key(target, "update")
			route, err := router.Proxy(attemptContext, target)
			if err != nil || route.Proxy == nil {
				stop()
				continue
			}
			attempt := router.previewAttempt(attemptContext, source.name, source.feed, route)
			stop()
			if !accept(attempt) {
				return result
			}
			if attempt.body != nil {
				router.Remember(key, route)
			}
		}
	}
	if version != "" {
		comparison, _ := CompareReleaseVersions(version, current)
		stage := "ok"
		if comparison < 0 {
			stage = "stale"
		} else {
			result.Manifest = selected.body
		}
		result.Diagnostic = NetworkDiagnostic{Purpose: "update", Source: selected.source, Route: selected.route.Name(), Stage: stage, ElapsedMS: time.Since(started).Milliseconds()}
	}
	if result.Diagnostic.Stage == "" {
		result.Diagnostic.Stage = "connect"
	}
	return result
}

func (router *NetworkRouter) PreviewDownloadProxy(parent context.Context, mode, asset string, preferredProxy bool) (Route, error) {
	if !approvedPreviewAsset(asset) {
		return Route{}, ErrInvalid
	}
	if mode != "auto" {
		preferredProxy = false
	}
	ctx, cancel := context.WithTimeout(parent, 4*time.Second)
	defer cancel()
	target, _ := url.Parse(asset)
	if !preferredProxy {
		if err := router.Probe(ctx, target, router.Key(target, "update-artifact")); err == nil {
			return Route{}, nil
		} else if !ConnectionFailure(err) {
			return Route{}, err
		} else if mode != "auto" {
			return Route{}, ErrUpdateConnection
		}
	}
	route, err := router.Proxy(ctx, target)
	if err == nil && route.Proxy == nil {
		if preferredProxy {
			if probe := router.Probe(ctx, target, router.Key(target, "update-artifact")); probe == nil {
				return Route{}, nil
			} else if !ConnectionFailure(probe) {
				return Route{}, probe
			}
		}
		return Route{}, ErrUpdateConnection
	}
	return route, err
}
