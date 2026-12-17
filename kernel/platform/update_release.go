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
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const GitHubRelease = "https://github.com/Glaube-TY/Reeflat/releases"
const MirrorRelease = "https://dl.reeflat.cn"
const MaxUpdateSize = 256 << 20
const releaseCheckBudget = 7 * time.Second
const githubStableFeed = GitHubRelease + "/latest/download/latest.json"
const githubPreviewList = "https://api.github.com/repos/Glaube-TY/Reeflat/releases"

var ErrUpdateConnection = errors.New("update_connection_unavailable")

var releaseFeeds = map[string][2]string{
	"stable":  {MirrorRelease + "/updates/v1/stable/latest.json", githubStableFeed},
	"preview": {MirrorRelease + "/updates/v1/preview/latest.json", githubPreviewList},
}

var releaseSources = [2]string{"r2", "github"}
var releaseCommit = regexp.MustCompile(`^[0-9a-f]{40}$`)
var releaseDigest = regexp.MustCompile(`^[0-9a-f]{64}$`)

type NetworkDiagnostic struct {
	Purpose   string `json:"purpose"`
	Channel   string `json:"channel,omitempty"`
	Source    string `json:"source"`
	Route     string `json:"route"`
	Stage     string `json:"stage"`
	ElapsedMS int64  `json:"elapsedMs"`
}

type ReleaseResult struct {
	Manifest   string            `json:"manifest,omitempty"`
	Diagnostic NetworkDiagnostic `json:"diagnostic"`
}

func releaseObject(value any) map[string]any {
	object, _ := value.(map[string]any)
	return object
}

func releaseString(value any) string {
	text, _ := value.(string)
	return text
}

func releaseInteger(value any) int64 {
	number, ok := value.(json.Number)
	if !ok {
		return 0
	}
	integer, err := number.Int64()
	if err != nil {
		return 0
	}
	return integer
}

func validReleaseArtifact(value any, expected string) bool {
	asset := releaseObject(value)
	size := releaseInteger(asset["size"])
	return expected != "" && asset["url"] == expected && size > 0 && size <= MaxUpdateSize && releaseDigest.MatchString(releaseString(asset["sha256"]))
}

func releaseChannel(version string) string {
	return contract.ReleaseChannel(version)
}

func CompareReleaseVersions(left, right string) (int, bool) {
	return contract.CompareReleaseVersions(left, right)
}

func ReleaseAsset(source, version, platform string) string {
	if releaseChannel(version) == "" {
		return ""
	}
	var name string
	switch platform {
	case "windows":
		name = "Reeflat_" + version + "_x64-setup.exe"
	case "android":
		name = "Reeflat_" + version + "_arm64-v8a.apk"
	case "portable":
		name = "Reeflat_" + version + "_x64-portable.zip"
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

func approvedReleaseAsset(raw string) bool {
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
		for _, source := range releaseSources {
			for _, target := range []string{"windows", "android"} {
				if raw == ReleaseAsset(source, version, target) {
					return true
				}
			}
		}
	}
	return false
}

var errReleaseFeatures = errors.New("update requires newer application")

func releaseFeatureGate(manifest, product, windows map[string]any) error {
	if _, misplaced := manifest["requiredFeatures"]; misplaced {
		return ErrInvalid
	}
	keyed := false
	if raw, present := product["requiredFeatures"]; present {
		list, ok := raw.([]any)
		if !ok || len(list) > 32 {
			return errReleaseFeatures
		}
		for _, item := range list {
			s, ok := item.(string)
			if !ok || s != "windows-key-id@1" || keyed {
				return errReleaseFeatures
			}
			keyed = true
		}
	}
	for k := range windows {
		switch strings.ToLower(k) {
		case "signature", "signatures", "keyid", "publickey", "algorithm", "purpose", "generation":
			if k != "signature" && k != "keyId" {
				return ErrInvalid
			}
		}
	}
	id, present := windows["keyId"]
	if present != keyed || present && !contract.ValidTrustID(releaseString(id)) {
		return ErrInvalid
	}
	return nil
}

func validateRelease(body []byte, channel string) (string, error) {
	var manifest map[string]any
	if len(body) > 64*1024 || contract.Decode(body, &manifest) != nil {
		return "", ErrInvalid
	}
	version := releaseString(manifest["version"])
	product := releaseObject(manifest["reeflat"])
	if channel == "" || releaseChannel(version) != channel || product["format"] != "reeflat-release" ||
		releaseInteger(product["schema"]) != 1 || product["channel"] != channel || !releaseCommit.MatchString(releaseString(product["commit"])) {
		return "", ErrInvalid
	}
	if notes, exists := manifest["notes"]; exists {
		if text, ok := notes.(string); !ok || len(text) > 16000 {
			return "", ErrInvalid
		}
	}
	if published, exists := manifest["pub_date"]; exists {
		if _, err := time.Parse(time.RFC3339, releaseString(published)); err != nil {
			return "", ErrInvalid
		}
	}
	windows := releaseObject(releaseObject(manifest["platforms"])["windows-x86_64"])
	if err := releaseFeatureGate(manifest, product, windows); err != nil {
		return "", err
	}
	setup := ReleaseAsset("github", version, "windows")
	android := releaseObject(product["android"])
	code := releaseInteger(android["versionCode"])
	sdk := releaseInteger(android["minSdk"])
	if windows["url"] != setup || strings.TrimSpace(releaseString(windows["signature"])) == "" ||
		!validReleaseArtifact(product["windowsSetup"], setup) ||
		!validReleaseArtifact(product["windowsPortable"], ReleaseAsset("github", version, "portable")) ||
		!validReleaseArtifact(android, ReleaseAsset("github", version, "android")) ||
		android["packageId"] != "app.reeflat.mobile" || code <= 0 || code > 2100000000 ||
		android["abi"] != "arm64-v8a" || sdk < 24 || sdk > 2147483647 {
		return "", ErrInvalid
	}
	if declared, exists := product["androidVersionCode"]; exists && releaseInteger(declared) != code {
		return "", ErrInvalid
	}
	if _, exists := product["sourceDirty"]; exists {
		if _, ok := product["sourceDirty"].(bool); !ok {
			return "", ErrInvalid
		}
	}
	return version, nil
}

func releaseRedirect(source, address string, target *url.URL, hops int) bool {
	if source != "github" || hops >= 4 || target.Scheme != "https" || target.User != nil || target.Fragment != "" ||
		strings.HasPrefix(address, githubPreviewList+"?") {
		return false
	}
	if target.Host == "release-assets.githubusercontent.com" {
		return true
	}
	const prefix = GitHubRelease + "/download/v"
	version, found := strings.CutPrefix(target.String(), prefix)
	version, exact := strings.CutSuffix(version, "/latest.json")
	return address == githubStableFeed && hops == 1 && found && exact && releaseChannel(version) == "stable"
}

func releaseHTTPTerminal(status int) bool {
	return status != http.StatusNotFound && status != http.StatusGone && status < http.StatusInternalServerError
}

type releaseAttempt struct {
	body       []byte
	route      Route
	source     string
	stage      string
	connect    bool
	unknownDNS bool
	terminal   bool
	status     int
	morePages  bool
}

func (router *NetworkRouter) releaseRequest(ctx context.Context, source, address string, route Route, limit int64) releaseAttempt {
	result := releaseAttempt{source: source, route: route}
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
		if !releaseRedirect(source, address, next.URL, len(visited)) {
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
			result.stage, result.terminal = "http", releaseHTTPTerminal(int(status))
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
	result.status = response.StatusCode
	if response.StatusCode != http.StatusOK {
		result.stage = "http"
		result.terminal = releaseHTTPTerminal(response.StatusCode)
		return result
	}
	result.morePages = strings.Contains(response.Header.Get("Link"), `rel="next"`)
	result.body, err = io.ReadAll(io.LimitReader(response.Body, limit+1))
	if err != nil {
		result.body, result.stage = nil, "response"
	} else if int64(len(result.body)) > limit || len(result.body) == 0 {
		result.body, result.stage, result.terminal = nil, "manifest", true
	}
	return result
}

func (router *NetworkRouter) CheckRelease(parent context.Context, mode, current, channel string) ReleaseResult {
	started := time.Now()
	ctx, cancel := context.WithTimeout(parent, releaseCheckBudget)
	defer cancel()
	if channel == "" {
		channel = "stable"
	}
	feeds, validChannel := releaseFeeds[channel]
	result := ReleaseResult{Diagnostic: NetworkDiagnostic{Purpose: "update"}}
	if !validChannel || releaseChannel(current) == "" {
		result.Diagnostic.Stage = "manifest"
		return result
	}
	result.Diagnostic.Channel = channel
	var selected releaseAttempt
	var version string
	var queued []int
	var empty [2]bool
	probe := func(ctx context.Context, index int, route Route) releaseAttempt {
		if index == 1 && channel == "preview" {
			return router.githubPreview(ctx, mode, feeds[index], route)
		}
		attempt := router.releaseRequest(ctx, releaseSources[index], feeds[index], route, 64*1024)
		if attempt.status == http.StatusNotFound || attempt.status == http.StatusGone {
			attempt.stage = "empty"
		}
		return attempt
	}
	accept := func(index int, attempt releaseAttempt) bool {
		result.Diagnostic = NetworkDiagnostic{
			Purpose: "update", Channel: channel, Source: attempt.source, Route: attempt.route.Name(),
			Stage: attempt.stage, ElapsedMS: time.Since(started).Milliseconds(),
		}
		if attempt.body == nil {
			empty[index] = attempt.stage == "empty"
			return !attempt.terminal || version != "" && attempt.stage == "http"
		}
		candidate, err := validateRelease(attempt.body, channel)
		if err != nil {
			result.Diagnostic.Stage = "manifest"
			if errors.Is(err, errReleaseFeatures) {
				result.Diagnostic.Stage = "upgrade_required"
			}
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
	for index, feed := range feeds {
		if index == 1 && channel == "preview" && version != "" {
			break
		}
		target, _ := url.Parse(feed)
		key := router.Key(target, "update")
		if mode == "auto" && router.DirectFailed(key) {
			queued = append(queued, index)
			continue
		}
		budget := releaseCheckBudget
		if index == 0 {
			budget /= 2
		}
		attemptContext, stop := context.WithTimeout(ctx, budget)
		attempt := probe(attemptContext, index, Route{})
		stop()
		if !accept(index, attempt) {
			return result
		}
		if attempt.body != nil && attempt.route.Proxy == nil {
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
			first, _ := url.Parse(feeds[queued[0]])
			if remembered, ok := router.Known(router.Key(first, "update")); !ok || remembered.Proxy == nil {
				second, _ := url.Parse(feeds[queued[1]])
				if remembered, ok := router.Known(router.Key(second, "update")); ok && remembered.Proxy != nil {
					queued[0], queued[1] = queued[1], queued[0]
				}
			}
		}
		for _, index := range queued {
			budget := releaseCheckBudget
			if index == 0 && len(queued) > 1 {
				budget = 3 * time.Second
			}
			attemptContext, stop := context.WithTimeout(ctx, budget)
			target, _ := url.Parse(feeds[index])
			key := router.Key(target, "update")
			route, err := router.Proxy(attemptContext, target)
			if err != nil || route.Proxy == nil {
				stop()
				continue
			}
			attempt := probe(attemptContext, index, route)
			stop()
			if !accept(index, attempt) {
				return result
			}
			if attempt.body != nil {
				router.Remember(key, route)
				if channel == "preview" {
					break
				}
			}
		}
	}
	if version != "" {
		comparison, _ := CompareReleaseVersions(version, current)
		stage := "ok"
		if comparison < 0 {
			stage = "stale"
		} else {
			result.Manifest = string(selected.body)
		}
		result.Diagnostic = NetworkDiagnostic{Purpose: "update", Channel: channel, Source: selected.source, Route: selected.route.Name(), Stage: stage, ElapsedMS: time.Since(started).Milliseconds()}
	} else if empty[0] && empty[1] {
		result.Diagnostic.Stage = "empty"
	} else if result.Diagnostic.Stage == "empty" {
		result.Diagnostic.Stage = "response"
	}
	if result.Diagnostic.Stage == "" {
		result.Diagnostic.Stage = "connect"
	}
	return result
}

func (router *NetworkRouter) ReleaseDownloadProxy(parent context.Context, mode, asset string, preferredProxy bool) (Route, error) {
	if !approvedReleaseAsset(asset) {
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
