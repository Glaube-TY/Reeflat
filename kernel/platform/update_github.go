package platform

import (
	"context"
	"encoding/json"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"
)

type previewDiscovery struct {
	version string
	stage   string
	until   time.Time
}

func (router *NetworkRouter) discoverPreview(ctx context.Context, address string, route Route) (string, releaseAttempt) {
	router.mu.Lock()
	cached := router.preview
	router.mu.Unlock()
	if time.Now().Before(cached.until) {
		return cached.version, releaseAttempt{source: "github", route: route, stage: cached.stage}
	}
	var newest string
	for page := 1; page <= 3; page++ {
		request := address + "?per_page=10&page=" + strconv.Itoa(page)
		reply := router.releaseRequest(ctx, "github", request, route, 512*1024)
		if reply.status == http.StatusTooManyRequests || reply.status == http.StatusForbidden {
			reply.stage, reply.terminal = "rate-limit", false
			router.mu.Lock()
			router.preview = previewDiscovery{stage: reply.stage, until: time.Now().Add(time.Minute)}
			router.mu.Unlock()
			return "", reply
		}
		if reply.body == nil {
			return "", reply
		}
		var releases []struct {
			Tag         string `json:"tag_name"`
			Draft       bool   `json:"draft"`
			Prerelease  bool   `json:"prerelease"`
			PublishedAt string `json:"published_at"`
		}
		if json.Unmarshal(reply.body, &releases) != nil || releases == nil {
			return "", releaseAttempt{source: "github", route: route, stage: "manifest", terminal: true}
		}
		for _, release := range releases {
			version, prefixed := strings.CutPrefix(release.Tag, "v")
			if !prefixed || release.Draft || !release.Prerelease || release.PublishedAt == "" || releaseChannel(version) != "preview" {
				continue
			}
			order, _ := CompareReleaseVersions(version, newest)
			if newest == "" || order > 0 {
				newest = version
			}
		}
		if !reply.morePages {
			stage := ""
			if newest == "" {
				stage = "empty"
			}
			router.mu.Lock()
			router.preview = previewDiscovery{version: newest, stage: stage, until: time.Now().Add(time.Minute)}
			router.mu.Unlock()
			return newest, releaseAttempt{source: "github", route: route, stage: stage}
		}
	}
	return "", releaseAttempt{source: "github", route: route, stage: "page-limit"}
}

func (router *NetworkRouter) githubPreview(ctx context.Context, mode, discovery string, route Route) releaseAttempt {
	version, reply := router.discoverPreview(ctx, discovery, route)
	if version == "" {
		return reply
	}
	address := GitHubRelease + "/download/v" + version + "/latest.json"
	target, _ := url.Parse(address)
	key := router.Key(target, "update")
	if mode != "auto" || !router.DirectFailed(key) {
		reply = router.releaseRequest(ctx, "github", address, Route{}, 64*1024)
		if mode != "auto" || !reply.connect {
			if reply.body != nil {
				router.Remember(key, Route{})
			}
			return matchPreviewVersion(reply, version)
		}
		router.RememberFailure(key)
	}
	proxy, err := router.Proxy(ctx, target)
	if err != nil || proxy.Proxy == nil {
		return releaseAttempt{source: "github", stage: "connect"}
	}
	reply = router.releaseRequest(ctx, "github", address, proxy, 64*1024)
	if reply.body != nil {
		router.Remember(key, proxy)
	}
	return matchPreviewVersion(reply, version)
}

func matchPreviewVersion(reply releaseAttempt, version string) releaseAttempt {
	if reply.body != nil {
		actual, err := validateRelease(reply.body, "preview")
		if err != nil || actual != version {
			reply.body, reply.stage, reply.terminal = nil, "manifest", true
		}
	}
	return reply
}
