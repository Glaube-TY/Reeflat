//go:build !windows

package storage

import (
	"context"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
)

func InspectResourceDirectory(context.Context, string, []string) (platform.DirectoryGrant, error) {
	return platform.DirectoryGrant{}, platform.ErrUnavailable
}
func ListResourceDirectory(context.Context, platform.DirectoryGrant, string, []string) ([]platform.ResourceEntry, error) {
	return nil, platform.ErrUnavailable
}
func WithResourceEntry(context.Context, platform.DirectoryGrant, string, []string, func(string, bool) error) error {
	return platform.ErrUnavailable
}

func WithResourceMenuEntry(context.Context, platform.DirectoryGrant, string, []string, func(string, bool, func(context.Context) error) error) error {
	return platform.ErrUnavailable
}

func pinResourceDirectory(context.Context, platform.DirectoryGrant, string, []string) (*directoryPin, error) {
	return nil, platform.ErrUnavailable
}

func pinResourceDirectoryMode(context.Context, platform.DirectoryGrant, string, []string, bool) (*directoryPin, error) {
	return nil, platform.ErrUnavailable
}
