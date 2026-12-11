package agent

import (
	"context"
	"errors"
	"net/http"
	"net/url"
	"strconv"

	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type providerNetwork struct {
	router    *platform.NetworkRouter
	directory string
}

func (s *Service) ConfigureOutbound(directory string, system platform.NetworkProxy) {
	previous := s.network.Swap(&providerNetwork{router: platform.NewNetworkRouter(system), directory: directory})
	if previous != nil {
		previous.router.Close()
	}
}

type providerTransport struct {
	network  *providerNetwork
	mode     string
	manual   *url.URL
	revision int64
}

func (transport providerTransport) RoundTrip(request *http.Request) (*http.Response, error) {
	router := transport.network.router
	mode := transport.mode
	if mode == "inherit" {
		var err error
		mode, err = storage.ReadInstallationNetworkProxy(request.Context(), transport.network.directory)
		if err != nil {
			return nil, err
		}
	}
	if !platform.ProxyDestination(request.URL) || mode == "direct" {
		return router.DirectTransport().RoundTrip(request)
	}
	if mode == "manual" {
		proxy, err := platform.ProxyForTarget(request.Context(), platform.NetworkProxy{
			Resolve: func(context.Context, *url.URL) (*url.URL, error) { return transport.manual, nil },
		}, request.URL)
		if err != nil {
			return nil, err
		}
		return router.Transport(platform.Route{Proxy: proxy}).RoundTrip(request)
	}
	ctx := request.Context()
	key := router.Key(request.URL, "ai:"+strconv.FormatInt(transport.revision, 10))
	route, known := router.Known(key)
	if !known && !router.DirectFailed(key) {
		if err := router.Probe(ctx, request.URL, key); err != nil {
			if !platform.ConnectionFailure(err) || ctx.Err() != nil {
				return nil, err
			}
			router.RememberFailure(key)
		} else {
			known = true
		}
	}
	if !known || route.Proxy != nil {
		var err error
		route, err = router.Proxy(ctx, request.URL)
		if err != nil {
			return nil, err
		}
		if route.Proxy == nil && router.DirectFailed(key) {
			return nil, errors.New("direct connection unavailable")
		}
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	response, err := router.Transport(route).RoundTrip(request)
	if err != nil {
		router.Forget(key)
	} else if response.StatusCode != http.StatusProxyAuthRequired {
		router.Remember(key, route)
	}
	return response, err
}

func effectiveProxyMode(model Model) string {
	if model.ProxyMode != "" {
		return model.ProxyMode
	}
	if model.ProxyURL != "" {
		return "manual"
	}
	return "inherit"
}
