package mobile

import (
	"context"
	"encoding/json"
	"net/url"

	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type NetworkProxy interface {
	ResolveProxy(target string) string
	NetworkGeneration() string
}

func mobileSystemProxy(network NetworkProxy) platform.NetworkProxy {
	if network == nil {
		return platform.SystemNetworkProxy()
	}
	return platform.NetworkProxy{
		Generation: network.NetworkGeneration,
		Resolve: func(ctx context.Context, target *url.URL) (*url.URL, error) {
			if err := ctx.Err(); err != nil {
				return nil, err
			}
			address := network.ResolveProxy(target.String())
			if address == "" {
				return nil, nil
			}
			proxy, err := url.Parse(address)
			if err != nil || proxy.Hostname() == "" || proxy.User != nil || proxy.Path != "" ||
				proxy.RawQuery != "" || proxy.Fragment != "" || (proxy.Scheme != "http" && proxy.Scheme != "socks5") {
				return nil, platform.ErrInvalid
			}
			return proxy, nil
		},
	}
}

type UpdateNetwork struct {
	router *platform.NetworkRouter
	life   context.Context
	cancel context.CancelFunc
}

func NewUpdateNetwork(network NetworkProxy) *UpdateNetwork {
	life, cancel := context.WithCancel(context.Background())
	return &UpdateNetwork{router: platform.NewNetworkRouter(mobileSystemProxy(network)), life: life, cancel: cancel}
}

func (network *UpdateNetwork) Close() {
	network.cancel()
	network.router.Close()
}

func (network *UpdateNetwork) Check(directory, current, channel string) (string, error) {
	mode, err := storage.ReadInstallationNetworkProxy(network.life, directory)
	if err != nil {
		return "", err
	}
	body, err := json.Marshal(network.router.CheckRelease(network.life, mode, current, channel))
	return string(body), err
}

func (network *UpdateNetwork) DownloadProxy(directory, asset string, preferProxy bool) (string, error) {
	mode, err := storage.ReadInstallationNetworkProxy(network.life, directory)
	if err != nil {
		return "", err
	}
	route, err := network.router.ReleaseDownloadProxy(network.life, mode, asset, preferProxy)
	if err != nil {
		return "", err
	}
	if route.Proxy == nil {
		return "", nil
	}
	return route.Proxy.String(), nil
}

func ApplicationNetworkProxyMode(directory, mode string) (string, error) {
	settings, err := storage.OpenApplicationSettings(directory)
	if err != nil {
		return "", err
	}
	defer settings.Close()
	ctx := context.Background()
	if mode != "" {
		return settings.SetNetworkProxyMode(ctx, mode)
	}
	return settings.ReadNetworkProxyMode(ctx)
}
