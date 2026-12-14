package main

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func applicationNotificationDefinitions(settings *storage.ApplicationSettings) []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "platform.application.notifications.read", DomainOperationKey: "read", InputSchema: json.RawMessage(`{"type":"object","additionalProperties":false}`)},
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				var empty struct{}
				if contract.Decode(input, &empty) != nil {
					return nil, errors.New("invalid_argument")
				}
				return settings.ReadNotificationPolicy(ctx)
			}},
		{Descriptor: broker.Descriptor{OperationID: "platform.application.notifications.configure", DomainOperationKey: "write", InputSchema: json.RawMessage(`{"type":"object","properties":{"state":{"type":"string"},"enabled":{"type":"boolean"},"showPreview":{"type":"boolean"}},"required":["state","enabled","showPreview"],"additionalProperties":false}`)},
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				return settings.ConfigureNotifications(ctx, input)
			}},
	}
}

func serveNotificationInstallation(directory string) error {
	settings, err := storage.OpenApplicationSettings(directory)
	if err != nil {
		return err
	}
	defer settings.Close()
	directoryAPI := broker.NewDirectory()
	if _, err := directoryAPI.Register(applicationNotificationDefinitions(settings), nil); err != nil {
		return err
	}
	api := directoryAPI.Bind(nil, func(op broker.Descriptor) bool {
		return strings.HasPrefix(op.OperationID, "platform.application.notifications.")
	})
	return serve(context.Background(), os.Stdin, os.Stdout, api.Handle)
}

func applicationNetworkDefinitions(settings *storage.ApplicationSettings, router *platform.NetworkRouter) []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "platform.application.network-proxy.read", DomainOperationKey: "read"},
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				if string(input) != "{}" {
					return nil, platform.ErrInvalid
				}
				return settings.ReadNetworkProxyMode(ctx)
			}},
		{Descriptor: broker.Descriptor{OperationID: "platform.application.network-proxy.configure", DomainOperationKey: "write"},
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				var request struct {
					Mode string `json:"mode"`
				}
				if len(input) > 80 || contract.Decode(input, &request) != nil {
					return nil, platform.ErrInvalid
				}
				return settings.SetNetworkProxyMode(ctx, request.Mode)
			}},
		{Descriptor: broker.Descriptor{OperationID: "platform.application.network-proxy.update", DomainOperationKey: "read"},
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				var request struct {
					Version string `json:"version"`
					Channel string `json:"channel"`
				}
				if len(input) > 100 || contract.Decode(input, &request) != nil {
					return nil, platform.ErrInvalid
				}
				mode, err := settings.ReadNetworkProxyMode(ctx)
				if err != nil {
					return nil, err
				}
				return router.CheckRelease(ctx, mode, request.Version, request.Channel), nil
			}},
		{Descriptor: broker.Descriptor{OperationID: "platform.application.network-proxy.download", DomainOperationKey: "read"},
			Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				var request struct {
					Asset       string `json:"asset"`
					PreferProxy bool   `json:"preferProxy"`
				}
				if len(input) > 500 || contract.Decode(input, &request) != nil {
					return nil, platform.ErrInvalid
				}
				mode, err := settings.ReadNetworkProxyMode(ctx)
				if err != nil {
					return nil, err
				}
				route, err := router.ReleaseDownloadProxy(ctx, mode, request.Asset, request.PreferProxy)
				if errors.Is(err, platform.ErrUpdateConnection) {
					return nil, errors.New("unavailable")
				}
				if err != nil {
					return nil, err
				}
				if route.Proxy == nil {
					return "", nil
				}
				return route.Proxy.String(), nil
			}},
	}
}

func serveWorkspaceIndex(directory string) error {
	index, err := storage.OpenWorkspaceIndex(directory)
	if err != nil {
		return err
	}
	defer index.Close()
	d := broker.NewDirectory()
	definitions := []broker.Definition{}
	for _, action := range []string{"list", "expected", "remember", "saved", "forget"} {
		effect := "write"
		if action == "list" || action == "expected" {
			effect = "read"
		}
		definitions = append(definitions, broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.data-spaces." + action, DomainOperationKey: effect}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Path    string `json:"path"`
				SpaceID string `json:"spaceId"`
				SavedAt string `json:"savedAt"`
			}
			if len(input) > 16384 || contract.Decode(input, &args) != nil {
				return nil, errors.New("invalid_argument")
			}
			switch action {
			case "list":
				if string(input) != "{}" {
					return nil, errors.New("invalid_argument")
				}
				return index.List(ctx)
			case "expected":
				return index.ExpectedID(ctx, args.Path)
			case "remember":
				return nil, index.Remember(ctx, args.Path, args.SpaceID)
			case "saved":
				return nil, index.Saved(ctx, args.Path, args.SpaceID, args.SavedAt)
			case "forget":
				return nil, index.Forget(ctx, args.Path)
			}
			return nil, errors.New("invalid_argument")
		}})
	}
	definitions = append(definitions, applicationNotificationDefinitions(index.ApplicationSettings)...)
	for _, action := range []string{"read", "configure", "record"} {
		domain := "write"
		if action == "read" {
			domain = "read"
		}
		definitions = append(definitions, broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.application.update-preferences." + action, DomainOperationKey: domain}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			return storage.InstallationUpdatePreferences(ctx, directory, action, input)
		}})
	}
	router := platform.NewNetworkRouter(platform.SystemNetworkProxy())
	defer router.Close()
	definitions = append(definitions, applicationNetworkDefinitions(index.ApplicationSettings, router)...)
	definitions = append(definitions,
		broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.application.appearance-mode.read", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			if string(input) != "{}" {
				return nil, errors.New("invalid_argument")
			}
			return index.ReadAppearanceMode(ctx)
		}},
		broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.application.appearance-mode.configure", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Mode string `json:"mode"`
			}
			if len(input) > 64 || contract.Decode(input, &args) != nil {
				return nil, errors.New("invalid_argument")
			}
			return index.SetAppearanceMode(ctx, args.Mode)
		}},
		broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.application.ui-zoom.read", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			if string(input) != "{}" {
				return nil, errors.New("invalid_argument")
			}
			return index.ReadUIZoom(ctx)
		}},
		broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.application.ui-zoom.configure", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Value int    `json:"value"`
				State string `json:"state"`
			}
			if len(input) > 256 || contract.Decode(input, &args) != nil {
				return nil, errors.New("invalid_argument")
			}
			return index.SetUIZoom(ctx, args.State, args.Value)
		}},
		broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.application.window.read", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			if string(input) != "{}" {
				return nil, errors.New("invalid_argument")
			}
			return index.ReadWindowPreferences(ctx)
		}},
		broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.application.window.configure", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				State           string `json:"state"`
				MinimizeToTray  *bool  `json:"minimizeToTray"`
				StartupBehavior string `json:"startupBehavior"`
			}
			if len(input) > 512 || contract.Decode(input, &args) != nil || args.MinimizeToTray == nil {
				return nil, errors.New("invalid_argument")
			}
			return index.SetWindowPreferences(ctx, args.State, *args.MinimizeToTray, args.StartupBehavior)
		}},
		broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.application.window-geometry.read", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			if string(input) != "{}" {
				return nil, errors.New("invalid_argument")
			}
			return index.ReadWindowGeometry(ctx)
		}},
		broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.application.window-geometry.save", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var geometry storage.WindowGeometry
			if len(input) > 1024 || contract.Decode(input, &geometry) != nil {
				return nil, errors.New("invalid_argument")
			}
			return nil, index.SaveWindowGeometry(ctx, geometry)
		}},
		broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.application.language.read", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			if string(input) != "{}" {
				return nil, errors.New("invalid_argument")
			}
			return index.ReadLanguagePreference(ctx)
		}},
		broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.application.language.configure", DomainOperationKey: "write"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Language string `json:"language"`
			}
			if len(input) > 512 || contract.Decode(input, &args) != nil {
				return nil, errors.New("invalid_argument")
			}
			return index.SetLanguagePreference(ctx, args.Language)
		}},
	)
	if _, err := d.Register(definitions, nil); err != nil {
		return err
	}
	api := d.Bind(nil, func(op broker.Descriptor) bool {
		return strings.HasPrefix(op.OperationID, "platform.data-spaces.") || strings.HasPrefix(op.OperationID, "platform.application.window.") ||
			strings.HasPrefix(op.OperationID, "platform.application.language.") || strings.HasPrefix(op.OperationID, "platform.application.window-geometry.") ||
			strings.HasPrefix(op.OperationID, "platform.application.appearance-mode.") || strings.HasPrefix(op.OperationID, "platform.application.ui-zoom.") || strings.HasPrefix(op.OperationID, "platform.application.notifications.") ||
			strings.HasPrefix(op.OperationID, "platform.application.network-proxy.") || strings.HasPrefix(op.OperationID, "platform.application.update-preferences.")
	})
	return serve(context.Background(), os.Stdin, os.Stdout, api.Handle)
}
