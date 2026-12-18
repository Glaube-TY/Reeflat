package catalog

import (
	"context"
	"runtime"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
)

type Environment struct {
	Backend      string   `json:"backend"`
	Frontend     string   `json:"frontend"`
	OS           string   `json:"os"`
	Architecture string   `json:"architecture"`
	Capabilities []string `json:"capabilities"`
}

func (h *Host) environment(ctx context.Context) Environment {
	frontend := platform.Frontend(ctx)
	if surface, _ := ctx.Value(dialogSurfaceKey{}).(*DialogSurface); surface != nil {
		frontend = surface.frontend
	}
	if frontend == "" {
		frontend = "service"
		if h.system != nil {
			frontend = "desktop"
		}
	}
	caps := []string{"data.own.read", "data.own.write", "files.own.read", "files.own.write", "files.own.search", "system.links.icon"}
	if frontend != "service" {
		caps = append(caps, "ui.dialog", "ui.web-view")
		if frontend != "desktop" || h.system != nil {
			caps = append(caps, "system.links.open")
		}
	}
	if (frontend == "desktop" || frontend == "mobile") && h.system != nil {
		caps = append(caps, "system.applications.read", "system.applications.open")
		if _, ok := h.system.(platform.DesktopSystem); ok {
			caps = append(caps, "system.desktop.read", "system.desktop.open")
		}
		if _, ok := h.system.(platform.ResourceReader); ok {
			caps = append(caps, "system.resources.read")
		}
		if _, ok := h.system.(platform.ResourceOpener); ok {
			caps = append(caps, "system.resources.open")
		}
		if _, ok := h.system.(platform.ResourceSelector); ok {
			caps = append(caps, "system.resources.select")
		}
		if _, ok := h.system.(platform.ResourceContextMenu); ok {
			caps = append(caps, "system.resources.context-menu")
		}
		if _, ok := h.system.(platform.ProgramSelector); ok {
			caps = append(caps, "system.programs.select", "system.programs.read", "system.programs.open")
		}
		if _, ok := h.system.(platform.ShellContextMenu); ok {
			caps = append(caps, "system.desktop.context-menu", "system.programs.context-menu")
		}
		if _, ok := h.system.(platform.ManagedFileOpener); ok {
			caps = append(caps, "system.files.open")
		}
	}
	slices.Sort(caps)
	return Environment{h.backend, frontend, runtime.GOOS, runtime.GOARCH, caps}
}

func (h *Host) supports(ctx context.Context, supports ...*contract.EnvironmentSupport) bool {
	environment := h.environment(ctx)
	for _, support := range supports {
		if !support.Supports(environment.Backend, environment.Frontend, environment.Capabilities) {
			return false
		}
	}
	return true
}
