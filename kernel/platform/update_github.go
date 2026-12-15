package platform

import (
	"context"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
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
		var document map[string]any
		envelope := append(append([]byte(`{"releases":`), reply.body...), '}')
		if contract.Decode(envelope, &document) != nil || len(document) != 1 {
			return "", releaseAttempt{source: "github", route: route, stage: "manifest", terminal: true}
		}
		releases, ok := document["releases"].([]any)
		if !ok {
			return "", releaseAttempt{source: "github", route: route, stage: "manifest", terminal: true}
		}
		for _, entry := range releases {
			release := releaseObject(entry)
			version, prefixed := strings.CutPrefix(releaseString(release["tag_name"]), "v")
			draft, present := release["draft"]
			if !prefixed || present && draft != false || release["prerelease"] != true || releaseString(release["published_at"]) == "" || releaseChannel(version) != "preview" {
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
