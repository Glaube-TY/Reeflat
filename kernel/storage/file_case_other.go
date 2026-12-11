//go:build !windows

package storage

func normalizePresentationParents(root, location string, check func() error) error { return nil }
